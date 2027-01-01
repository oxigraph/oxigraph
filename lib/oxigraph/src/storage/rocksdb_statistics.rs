//! Estimates from live RocksDB tables.

mod distinct;
mod frequent;
mod table;
mod versions;

pub(super) use table::{SpoCollector, SpogCollector, TableStatistics};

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
use std::sync::Arc;

type PredicateMap<T> = HashMap<StrHash, T, BuildHasherDefault<StrHashHasher>>;

fn read_named_node(input: &mut &[u8]) -> Option<StrHash> {
    if *input.split_off_first()? != TYPE_NAMED_NODE_ID {
        return None;
    }
    Some(StrHash::from_be_bytes(read_bytes(input)?))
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
    predicates: PredicateMap<PredicateCounts>,
    complete: bool,
}

struct ObjectFrequencies {
    frequent: FxHashMap<u64, u64>,
    other: u64,
}

struct PredicateCounts {
    quads: u64,
    subjects: Option<u64>,
    objects: Option<u64>,
    frequencies: Option<Box<ObjectFrequencies>>,
}

impl PredicateCounts {
    const EMPTY: Self = Self {
        quads: 0,
        subjects: Some(0),
        objects: Some(0),
        frequencies: None,
    };
}

impl GraphStatistics {
    fn counts(&self, predicate: &NamedNode) -> Option<&PredicateCounts> {
        // Only a complete predicate directory can rule out an unseen IRI.
        static EMPTY: PredicateCounts = PredicateCounts::EMPTY;
        self.predicates
            .get(&StrHash::new(predicate.as_str()))
            .or(self.complete.then_some(&EMPTY))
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
        let counts = self.counts(predicate)?;
        if let (None, Some(object), Some(frequencies)) = (subject, object, &counts.frequencies) {
            let hash = if let Term::NamedNode(iri) = object {
                Distinct::iri_hash(StrHash::new(iri.as_str()))
            } else {
                Distinct::hash(&encode_term(&EncodedTerm::from(object)))
            };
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
            (Some(_), None) => counts.quads.div_ceil(counts.subjects?.max(1)),
            (None, Some(_)) => counts.quads.div_ceil(counts.objects?.max(1)),
            // The same triple can occur in multiple named graphs.
            (Some(_), Some(_)) => counts
                .quads
                .div_ceil(counts.subjects?.max(1))
                .div_ceil(counts.objects?.max(1)),
        })
    }
}

impl RocksDbStatistics {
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
                    if let Some(p) = predicate {
                        g.counts(p)?.subjects
                    } else {
                        Some(g.distinct_subjects)
                    }
                })
            }
            Statistic::DistinctObjects(predicate, graph) => self
                .graph(graph.as_ref())
                .and_then(|g| g.counts(predicate.as_ref()?)?.objects),
            Statistic::DistinctPredicates(graph) => self
                .graph(graph.as_ref())
                .and_then(|g| g.complete.then_some(g.predicates.len() as u64)),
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

fn read_bytes<const N: usize>(input: &mut &[u8]) -> Option<[u8; N]> {
    input.split_off(..N)?.try_into().ok()
}

fn read_hash(input: &mut &[u8]) -> Option<u64> {
    Some(u64::from_be_bytes(read_bytes(input)?))
}

// Round sampled estimates to the nearest row so a small sampling error
// does not turn a single-row lookup into two.
fn scale(count: u64, numerator: u64, denominator: u64) -> u64 {
    let scaled = u128::from(count) * u128::from(numerator) + u128::from(denominator / 2);
    u64::try_from(scaled / u128::from(denominator)).unwrap()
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
