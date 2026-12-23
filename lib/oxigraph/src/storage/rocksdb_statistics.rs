//! Estimates from live RocksDB tables and legacy store summaries.

mod distinct;
mod table;

pub(super) use table::{TableCollector, TableStatistics};

use crate::model::vocab::rdf;
use crate::model::{GraphName, NamedNode, Term};
use crate::storage::binary_encoder::{TermReader, write_term};
use crate::storage::numeric_encoder::{EncodedQuad, EncodedTerm, StrHash};
use crate::storage::rocksdb::RocksDbStorageReader;
use crate::storage::{Statistic, StorageError};
use rustc_hash::FxHashMap;
use spareval::Precision;

pub(super) struct RocksDbStatistics {
    pub default_graph: GraphStatistics,
    /// Counts quads across all named graphs, including repeated triples in different graphs.
    pub named_graphs: GraphStatistics,
    pub named_graph_count: u64,
}

#[derive(Default)]
pub(super) struct GraphStatistics {
    quads: u64,
    distinct_subjects: u64,
    predicates: FxHashMap<EncodedTerm, PredicateCounts>,
    classes: FxHashMap<EncodedTerm, u64>,
}

#[derive(Default, Clone, Copy)]
struct PredicateCounts {
    quads: u64,
    subjects: u64,
    objects: u64,
}

impl GraphStatistics {
    pub fn collect(
        by_subject_predicate: impl Iterator<Item = Result<EncodedQuad, StorageError>>,
        by_predicate_object: impl Iterator<Item = Result<EncodedQuad, StorageError>>,
    ) -> Result<Self, StorageError> {
        let mut stats = Self::default();
        let mut previous = None;
        for quad in by_subject_predicate {
            let quad = quad?;
            stats.quads += 1;
            let counts = stats.predicates.entry(quad.predicate.clone()).or_default();
            counts.quads += 1;
            let pair = (quad.subject, quad.predicate);
            if previous.as_ref() != Some(&pair) {
                counts.subjects += 1;
                if previous.as_ref().is_none_or(|(s, _)| *s != pair.0) {
                    stats.distinct_subjects += 1;
                }
                previous = Some(pair);
            }
        }

        let rdf_type = EncodedTerm::from(&rdf::TYPE);
        let mut previous = None;
        for quad in by_predicate_object {
            let quad = quad?;
            if quad.predicate == rdf_type {
                *stats.classes.entry(quad.object.clone()).or_default() += 1;
            }
            let pair = (quad.predicate, quad.object);
            if previous.as_ref() != Some(&pair) {
                stats.predicates.entry(pair.0.clone()).or_default().objects += 1;
                previous = Some(pair);
            }
        }
        Ok(stats)
    }

    fn counts(&self, predicate: &NamedNode) -> PredicateCounts {
        self.predicates
            .get(&EncodedTerm::from(predicate))
            .copied()
            .unwrap_or_default()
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
        let counts = self.counts(predicate);
        Some(match (subject, object) {
            (None, None) => counts.quads,
            (Some(_), None) => counts.quads.div_ceil(counts.subjects.max(1)),
            (None, Some(class)) if *predicate == rdf::TYPE => self
                .classes
                .get(&EncodedTerm::from(class))
                .copied()
                .unwrap_or(0),
            (None, Some(_)) => counts.quads.div_ceil(counts.objects.max(1)),
            // The same triple can occur in multiple named graphs.
            (Some(_), Some(_)) => counts
                .quads
                .div_ceil(counts.subjects.max(1))
                .div_ceil(counts.objects.max(1)),
        })
    }

    fn encode(&self, sink: &mut Vec<u8>) {
        sink.extend(self.quads.to_be_bytes());
        sink.extend(self.distinct_subjects.to_be_bytes());
        sink.extend((self.predicates.len() as u64).to_be_bytes());
        for (predicate, counts) in &self.predicates {
            write_term(sink, predicate);
            sink.extend(counts.quads.to_be_bytes());
            sink.extend(counts.subjects.to_be_bytes());
            sink.extend(counts.objects.to_be_bytes());
        }
        sink.extend((self.classes.len() as u64).to_be_bytes());
        for (class, count) in &self.classes {
            write_term(sink, class);
            sink.extend(count.to_be_bytes());
        }
    }

    fn decode(input: &mut &[u8]) -> Option<Self> {
        let mut graph = Self {
            quads: read_count(input)?,
            distinct_subjects: read_count(input)?,
            ..Self::default()
        };
        for _ in 0..read_count(input)? {
            let predicate = input.read_term().ok()?;
            graph.predicates.insert(
                predicate,
                PredicateCounts {
                    quads: read_count(input)?,
                    subjects: read_count(input)?,
                    objects: read_count(input)?,
                },
            );
        }
        for _ in 0..read_count(input)? {
            let class = input.read_term().ok()?;
            graph.classes.insert(class, read_count(input)?);
        }
        Some(graph)
    }
}

impl RocksDbStatistics {
    pub fn is_empty(&self) -> bool {
        self.named_graph_count == 0 && self.default_graph.quads == 0 && self.named_graphs.quads == 0
    }

    fn graph(&self, name: Option<&GraphName>) -> Option<&GraphStatistics> {
        match name {
            Some(GraphName::DefaultGraph) => Some(&self.default_graph),
            None => Some(&self.named_graphs),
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
            Statistic::DistinctSubjects(predicate, graph) => self.graph(graph.as_ref()).map(|g| {
                predicate
                    .as_ref()
                    .map_or(g.distinct_subjects, |p| g.counts(p).subjects)
            }),
            Statistic::DistinctObjects(predicate, graph) => self
                .graph(graph.as_ref())
                .and_then(|g| predicate.as_ref().map(|p| g.counts(p).objects)),
            Statistic::DistinctPredicates(graph) => self
                .graph(graph.as_ref())
                .map(|g| g.predicates.len() as u64),
            Statistic::NamedGraphs => Some(self.named_graph_count),
        };
        count.map_or(Precision::Absent, Precision::Inexact)
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut bytes = vec![1]; // Summary format version, independent of the storage version.
        bytes.extend(self.named_graph_count.to_be_bytes());
        self.default_graph.encode(&mut bytes);
        self.named_graphs.encode(&mut bytes);
        bytes
    }

    pub fn decode(mut bytes: &[u8]) -> Option<Self> {
        if bytes.split_off_first()? != &1 {
            return None;
        }
        let summary = Self {
            named_graph_count: read_count(&mut bytes)?,
            default_graph: GraphStatistics::decode(&mut bytes)?,
            named_graphs: GraphStatistics::decode(&mut bytes)?,
        };
        bytes.is_empty().then_some(summary)
    }
}

fn read_count(input: &mut &[u8]) -> Option<u64> {
    Some(u64::from_be_bytes(input.split_off(..8)?.try_into().ok()?))
}
