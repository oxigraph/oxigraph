//! Estimates from live RocksDB tables.

mod distinct;
mod table;
mod versions;

pub(super) use table::{SpoCollector, SpogCollector, TableStatistics};

use crate::model::vocab::rdf;
use crate::model::{GraphName, NamedNode, Term};
use crate::storage::Statistic;
use crate::storage::binary_encoder::{TYPE_NAMED_NODE_ID, encode_term};
use crate::storage::numeric_encoder::{EncodedTerm, StrHash, StrHashHasher};
use crate::storage::rocksdb::RocksDbStorageReader;
use distinct::Distinct;
use rustc_hash::FxHashMap;
use spareval::Precision;
use std::collections::HashMap;
use std::hash::BuildHasherDefault;
use std::sync::{Arc, LazyLock};

type PredicateMap<T> = HashMap<StrHash, T, BuildHasherDefault<StrHashHasher>>;
static RDF_TYPE: LazyLock<StrHash> = LazyLock::new(|| StrHash::new(rdf::TYPE.as_str()));

fn read_predicate(input: &mut &[u8]) -> Option<StrHash> {
    if *input.split_off_first()? != TYPE_NAMED_NODE_ID {
        return None;
    }
    Some(StrHash::from_be_bytes(
        input.split_off(..16)?.try_into().ok()?,
    ))
}

#[derive(Clone)]
pub(super) struct RocksDbStatistics {
    pub default_graph: Option<Arc<GraphStatistics>>,
    /// Counts quads across all named graphs, including repeated triples in different graphs.
    pub named_graphs: Option<Arc<GraphStatistics>>,
    pub named_graph_count: Option<u64>,
}

#[derive(Default)]
pub(super) struct GraphStatistics {
    quads: u64,
    distinct_subjects: u64,
    predicates: Option<PredicateMap<PredicateCounts>>,
    classes: Option<FxHashMap<EncodedTerm, u64>>,
}

struct ObjectFrequencies {
    frequent: FxHashMap<u64, u64>,
    other: u64,
}

struct PredicateCounts {
    quads: u64,
    subjects: u64,
    objects: u64,
    frequencies: Option<Box<ObjectFrequencies>>,
}

impl GraphStatistics {
    fn counts(&self, predicate: &NamedNode) -> Option<&PredicateCounts> {
        // An absent predicate in a complete map has zero rows.
        static EMPTY: PredicateCounts = PredicateCounts {
            quads: 0,
            subjects: 0,
            objects: 0,
            frequencies: None,
        };
        Some(
            self.predicates
                .as_ref()?
                .get(&StrHash::new(predicate.as_str()))
                .unwrap_or(&EMPTY),
        )
    }

    fn quad_count(
        &self,
        subject: Option<&Term>,
        predicate: Option<&NamedNode>,
        object: Option<&Term>,
    ) -> Option<u64> {
        let Some(predicate) = predicate else {
            return match (subject, object) {
                (None, None) => Some(self.quads),
                (Some(_), None) => Some(self.quads.div_ceil(self.distinct_subjects.max(1))),
                _ => None,
            };
        };
        if *predicate == rdf::TYPE
            && subject.is_none()
            && let Some(class) = object
            && let Some(classes) = &self.classes
        {
            return Some(classes.get(&EncodedTerm::from(class)).copied().unwrap_or(0));
        }
        let counts = self.counts(predicate)?;
        if let (None, Some(object), Some(frequencies)) = (subject, object, &counts.frequencies) {
            let hash = Distinct::hash(&encode_term(&EncodedTerm::from(object)));
            return Some(
                frequencies
                    .frequent
                    .get(&hash)
                    .copied()
                    .unwrap_or(frequencies.other),
            );
        }
        Some(match (subject, object) {
            (None, None) => counts.quads,
            (Some(_), None) => counts.quads.div_ceil(counts.subjects.max(1)),
            (None, Some(_)) => counts.quads.div_ceil(counts.objects.max(1)),
            // The same triple can occur in multiple named graphs.
            (Some(_), Some(_)) => counts
                .quads
                .div_ceil(counts.subjects.max(1))
                .div_ceil(counts.objects.max(1)),
        })
    }
}

impl RocksDbStatistics {
    pub fn is_empty(&self) -> bool {
        self.named_graph_count.unwrap_or_default() == 0
            && self.default_graph.as_ref().is_none_or(|g| g.quads == 0)
            && self.named_graphs.as_ref().is_none_or(|g| g.quads == 0)
    }

    fn graph(&self, name: Option<&GraphName>) -> Option<&GraphStatistics> {
        match name {
            Some(GraphName::DefaultGraph) => self.default_graph.as_deref(),
            None => self.named_graphs.as_deref(),
            Some(_) => None,
        }
    }

    pub fn estimate(
        &self,
        statistic: &Statistic,
        reader: &RocksDbStorageReader<'_>,
    ) -> Precision<u64> {
        let count = match statistic {
            Statistic::Quads(subject, predicate, object, graph) => {
                // A missing dictionary IRI rules out matches even if the summary is stale.
                for term in [subject, object].into_iter().flatten() {
                    if let Term::NamedNode(iri) = term
                        && matches!(reader.contains_str(&StrHash::new(iri.as_str())), Ok(false))
                    {
                        return Precision::Exact(0);
                    }
                }
                self.graph(graph.as_ref()).and_then(|g| {
                    g.quad_count(subject.as_ref(), predicate.as_ref(), object.as_ref())
                })
            }
            Statistic::DistinctSubjects(predicate, graph) => {
                self.graph(graph.as_ref()).and_then(|g| {
                    Some(if let Some(p) = predicate {
                        g.counts(p)?.subjects
                    } else {
                        g.distinct_subjects
                    })
                })
            }
            Statistic::DistinctObjects(predicate, graph) => self
                .graph(graph.as_ref())
                .and_then(|g| Some(g.counts(predicate.as_ref()?)?.objects)),
            Statistic::DistinctPredicates(graph) => self
                .graph(graph.as_ref())
                .and_then(|g| Some(g.predicates.as_ref()?.len() as u64)),
            Statistic::NamedGraphs => self.named_graph_count,
        };
        count.map_or(Precision::Absent, Precision::Inexact)
    }
}

// Counts and sequence numbers are usually small, especially in bulk SSTs.
fn write_count(bytes: &mut Vec<u8>, mut value: u64) {
    while value >= 128 {
        bytes.push(value.to_le_bytes()[0] | 0x80);
        value >>= 7;
    }
    bytes.push(value.to_le_bytes()[0]);
}

fn read_count(input: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..63).step_by(7) {
        let byte = *input.split_off_first()?;
        value |= u64::from(byte & 0x7f) << shift;
        if byte < 128 {
            return Some(value);
        }
    }
    let high = *input.split_off_first()?;
    (high <= 1).then_some(value | (u64::from(high) << 63))
}

fn read_hash(input: &mut &[u8]) -> Option<u64> {
    Some(u64::from_be_bytes(input.split_off(..8)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variable_length_counts() {
        let values = [0, 1, 127, 128, (1 << 14) - 1, 1 << 14, 1 << 63, u64::MAX];
        let mut bytes = Vec::new();
        for value in values {
            write_count(&mut bytes, value);
        }
        let mut input = bytes.as_slice();
        for value in values {
            assert_eq!(read_count(&mut input), Some(value));
        }
        assert!(input.is_empty());
        assert_eq!(read_count(&mut &[0x80][..]), None);
        assert_eq!(read_count(&mut &[0xff; 10][..]), None);
    }
}
