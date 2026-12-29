//! Properties for one SST, or the union of the properties of all live SSTs.
//! Only the SPO index is needed for each graph scope. The graphs index also
//! includes empty graphs and may contain the same graph in many bulk loads.

use super::distinct::Distinct;
use super::{GraphStatistics, PredicateCounts, read_count};
use crate::model::vocab::rdf;
use crate::storage::binary_encoder::{TermReader, WRITTEN_NODE_SIZE, write_term};
use crate::storage::numeric_encoder::EncodedTerm;
use crate::storage::rocksdb_wrapper::TablePropertyCollector;
use rustc_hash::FxHashMap;
use std::ffi::CStr;

// Version of the SST property, independent of the store format.
const PROPERTY_VERSION: u8 = 1;

// Avoid unbounded properties for datasets with a different predicate or class
// for each triple. Omit the whole property rather than publishing partial counts.
const MAX_ENTRIES: usize = 16 * 1024;
const MAX_PROPERTY_BYTES: usize = 1 << 20;

#[derive(Default)]
struct Counts<P = PredicateStatistics> {
    subjects: Distinct,
    predicates: FxHashMap<EncodedTerm, P>,
    classes: FxHashMap<EncodedTerm, u64>,
}

#[derive(Default)]
struct PredicateStatistics {
    quads: u64,
    subject_count: u64,
    subject_sketch: Distinct,
    objects: Distinct,
}

// First and last encoded (subject, predicate) in one nonempty SPO table.
type KeyRange = (Vec<u8>, Vec<u8>);

pub(in crate::storage) type SpoCollector = TableCollector<false>;
pub(in crate::storage) type SpogCollector = TableCollector<true>;

pub(in crate::storage) struct TableCollector<const SPOG: bool> {
    rdf_type: EncodedTerm,
    counts: Option<Counts<usize>>,
    // Keep an index into the vector so repeated pairs require no map lookup.
    predicates: Vec<PredicateStatistics>,
    predicate_index: usize,
    is_type: bool,
    subject_len: usize,
    subject_hash: u64,
    range: Option<KeyRange>,
    bytes: Vec<u8>,
}

impl<const SPOG: bool> Default for TableCollector<SPOG> {
    fn default() -> Self {
        Self {
            rdf_type: EncodedTerm::from(&rdf::TYPE),
            counts: Some(Counts::default()),
            predicates: Vec::new(),
            predicate_index: 0,
            is_type: false,
            subject_len: 0,
            subject_hash: 0,
            range: None,
            bytes: Vec::new(),
        }
    }
}

impl<const SPOG: bool> TableCollector<SPOG> {
    fn add(&mut self, key: &[u8]) -> Option<()> {
        let stats = self.counts.as_mut()?;
        // SPO order groups each subject and each (subject, predicate) pair.
        let last = self.range.as_ref().map(|(_, last)| last.as_slice());
        let mut object = if let Some(input) = last.and_then(|pair| key.strip_prefix(pair)) {
            input
        } else {
            let mut input = key;
            if let Some(rest) = last.and_then(|pair| key.strip_prefix(&pair[..self.subject_len])) {
                input = rest;
            } else {
                input.read_term().ok()?;
                self.subject_len = key.len() - input.len();
                self.subject_hash = Distinct::hash(&key[..self.subject_len]);
                stats.subjects.insert(self.subject_hash);
                if input.is_empty() {
                    return Some(()); // The graphs index has one term per key.
                }
            }
            let predicate = input.read_term().ok()?;
            self.is_type = predicate == self.rdf_type;
            self.predicate_index = *stats.predicates.entry(predicate).or_insert_with(|| {
                self.predicates.push(PredicateStatistics::default());
                self.predicates.len() - 1
            });
            let counts = &mut self.predicates[self.predicate_index];
            counts.subject_count += 1;
            counts.subject_sketch.insert(self.subject_hash);
            let pair = &key[..key.len() - input.len()];
            let (_, last) = self
                .range
                .get_or_insert_with(|| (pair.to_vec(), Vec::new()));
            pair.clone_into(last);
            input
        };

        // Graph names have fixed width. Only rdf:type needs the decoded object.
        if SPOG {
            object = object.split_last_chunk::<WRITTEN_NODE_SIZE>()?.0;
        }
        if object.is_empty() {
            return None;
        }
        let counts = &mut self.predicates[self.predicate_index];
        counts.quads += 1;
        counts.objects.insert(Distinct::hash(object));
        if self.is_type {
            *stats.classes.entry(object.read_term().ok()?).or_default() += 1;
        }
        (stats.predicates.len() + stats.classes.len() <= MAX_ENTRIES).then_some(())
    }
}

impl<const SPOG: bool> TablePropertyCollector for TableCollector<SPOG> {
    const NAME: &'static CStr = c"oxigraph.statistics";

    fn add_user_key(&mut self, key: &[u8], is_put: bool) {
        if is_put && self.add(key).is_none() {
            self.counts = None;
            self.predicates = Vec::new();
        }
    }

    fn finish(&mut self) -> Option<&[u8]> {
        let stats = self.counts.take()?;
        let bytes = &mut self.bytes;
        bytes.push(PROPERTY_VERSION);
        stats.subjects.encode(bytes);
        bytes.extend((stats.predicates.len() as u64).to_be_bytes());
        if let Some((first, last)) = &self.range {
            bytes.extend_from_slice(first);
            bytes.extend_from_slice(last);
        }
        for (predicate, &index) in &stats.predicates {
            let counts = &self.predicates[index];
            write_term(bytes, predicate);
            bytes.extend(counts.quads.to_be_bytes());
            bytes.extend(counts.subject_count.to_be_bytes());
            counts.subject_sketch.encode(bytes);
            counts.objects.encode(bytes);
            if bytes.len() > MAX_PROPERTY_BYTES {
                return None;
            }
        }
        bytes.extend((stats.classes.len() as u64).to_be_bytes());
        for (class, count) in &stats.classes {
            write_term(bytes, class);
            bytes.extend(count.to_be_bytes());
        }
        (bytes.len() <= MAX_PROPERTY_BYTES).then_some(bytes)
    }
}

#[derive(Default)]
pub(in crate::storage) struct TableStatistics {
    counts: Counts,
    ranges: Vec<KeyRange>,
}

impl TableStatistics {
    pub(in crate::storage) fn merge(&mut self, mut input: &[u8]) -> Option<()> {
        if input.len() > MAX_PROPERTY_BYTES || *input.split_off_first()? != PROPERTY_VERSION {
            return None;
        }
        self.counts.subjects.merge(&mut input)?;
        let predicates = read_count(&mut input)?;
        if predicates != 0 {
            let mut read_pair = || {
                let start = input;
                input.read_term().ok()?;
                input.read_term().ok()?;
                Some(start[..start.len() - input.len()].to_vec())
            };
            let first = read_pair()?;
            let last = read_pair()?;
            if first > last {
                return None;
            }
            self.ranges.push((first, last));
        }
        for _ in 0..predicates {
            let predicate = input.read_term().ok()?;
            let counts = self.counts.predicates.entry(predicate).or_default();
            let quads = read_count(&mut input)?;
            let subjects = read_count(&mut input)?;
            if subjects == 0 || subjects > quads {
                return None;
            }
            counts.quads = counts.quads.checked_add(quads)?;
            counts.subject_count = counts.subject_count.checked_add(subjects)?;
            counts.subject_sketch.merge(&mut input)?;
            counts.objects.merge(&mut input)?;
        }
        for _ in 0..read_count(&mut input)? {
            let class = input.read_term().ok()?;
            let count = self.counts.classes.entry(class).or_default();
            *count = count.checked_add(read_count(&mut input)?)?;
        }
        input.is_empty().then_some(())
    }

    pub(in crate::storage) fn distinct_subjects(&self) -> u64 {
        self.counts.subjects.count()
    }

    // Summing the per-table counts avoids rounding a single lookup up to two
    // rows when a sketch slightly underestimates the number of subjects.
    fn merge_subject_counts(&mut self) -> Option<()> {
        self.ranges.sort_unstable();
        for [(_, last), (first, _)] in self.ranges.array_windows() {
            if last > first {
                return None; // Overlapping tables require the merged sketches.
            }
            if last == first {
                // A compaction can split the objects of one pair across files.
                let mut pair = first.as_slice();
                pair.read_term().ok()?;
                let counts = self.counts.predicates.get_mut(&pair.read_term().ok()?)?;
                counts.subject_count = counts.subject_count.checked_sub(1)?;
            }
        }
        Some(())
    }

    pub(in crate::storage) fn into_graph(mut self) -> GraphStatistics {
        let disjoint = self.merge_subject_counts().is_some();
        let quads = self
            .counts
            .predicates
            .values()
            .fold(0_u64, |sum, p| sum.saturating_add(p.quads));
        GraphStatistics {
            quads,
            distinct_subjects: self.counts.subjects.count().min(quads),
            predicates: self
                .counts
                .predicates
                .into_iter()
                .map(|(predicate, p)| {
                    (
                        predicate,
                        PredicateCounts {
                            quads: p.quads,
                            subjects: if disjoint {
                                p.subject_count
                            } else {
                                p.subject_sketch.count().min(p.quads)
                            },
                            objects: p.objects.count().min(p.quads),
                        },
                    )
                })
                .collect(),
            classes: self.counts.classes,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::NamedNode;
    use crate::storage::binary_encoder::{encode_term_quad, encode_term_triple};

    #[test]
    fn named_graphs_share_subjects_and_objects() {
        let p = NamedNode::new_unchecked("urn:p");
        let p_term = EncodedTerm::from(&p);
        let rdf_type = EncodedTerm::from(&rdf::TYPE);
        let mut keys = Vec::new();
        for graph in [&p_term, &rdf_type] {
            for predicate in [&p_term, &rdf_type] {
                for object in [&EncodedTerm::BooleanLiteral(true.into()), &p_term] {
                    keys.push(encode_term_quad(&p_term, predicate, object, graph));
                }
            }
        }
        keys.sort_unstable();
        let mut collector = SpogCollector::default();
        for key in keys {
            collector.add_user_key(&key, true);
        }
        let mut merged = TableStatistics::default();
        merged.merge(collector.finish().unwrap()).unwrap();
        let graph = merged.into_graph();
        assert_eq!(graph.distinct_subjects, 1);
        assert_eq!(graph.counts(&p).subjects, 1);
        assert_eq!(graph.counts(&p).objects, 2);
        assert_eq!(graph.counts(&p).quads, 4);
        assert_eq!(graph.classes[&p_term], 2);
    }

    #[test]
    fn subject_counts_across_table_boundaries() {
        let predicate = NamedNode::new_unchecked("urn:p");
        let p = EncodedTerm::from(&predicate);
        let mut keys = Vec::new();
        for i in 0_u128..100 {
            let subject = EncodedTerm::NumericalBlankNode {
                id: i.to_be_bytes(),
            };
            keys.push(encode_term_triple(&subject, &p, &p));
            keys.push(encode_term_triple(&subject, &p, &subject));
        }
        // A compaction splits one subject's objects. RocksDB can return the
        // resulting tables in any order.
        let mut merged = TableStatistics::default();
        for part in [&keys[150..], &keys[..51], &keys[51..150]] {
            let mut collector = SpoCollector::default();
            for key in part {
                collector.add_user_key(key, true);
            }
            merged.merge(collector.finish().unwrap()).unwrap();
        }
        let graph = merged.into_graph();
        // A slight undercount would round the average up to three rows per lookup.
        assert_eq!(graph.counts(&predicate).subjects, 100);
        assert_eq!(
            graph.quad_count(Some(&predicate.clone().into()), Some(&predicate), None),
            Some(2)
        );
    }

    #[test]
    fn overlapping_subject_ranges_use_the_union() {
        let predicate = NamedNode::new_unchecked("urn:p");
        let p = EncodedTerm::from(&predicate);
        let mut merged = TableStatistics::default();
        for (range, object) in [(0_u128..10, &p), (5..15, &EncodedTerm::from(&rdf::TYPE))] {
            let mut collector = SpoCollector::default();
            for i in range {
                let subject = EncodedTerm::NumericalBlankNode {
                    id: i.to_be_bytes(),
                };
                collector.add_user_key(&encode_term_triple(&subject, &p, object), true);
            }
            merged.merge(collector.finish().unwrap()).unwrap();
        }
        let counts = merged.into_graph().counts(&predicate);
        assert_eq!(counts.quads, 20);
        assert_eq!(counts.subjects, 15);
    }

    #[test]
    fn unknown_property_version_is_rejected_before_merging() {
        let term = EncodedTerm::from(&rdf::TYPE);
        let mut collector = SpoCollector::default();
        collector.add_user_key(&encode_term_triple(&term, &term, &term), true);
        let mut bytes = collector.finish().unwrap().to_vec();
        assert_eq!(bytes[0], PROPERTY_VERSION);
        bytes[0] = PROPERTY_VERSION + 1;
        let mut merged = TableStatistics::default();
        assert!(merged.merge(&bytes).is_none());
        assert_eq!(merged.distinct_subjects(), 0);
    }

    #[test]
    fn incomplete_properties_are_not_used() {
        let term = EncodedTerm::from(&rdf::TYPE);
        let key = encode_term_triple(&term, &term, &term);
        let mut collector = SpoCollector::default();
        collector.add_user_key(&key, true);
        let bytes = collector.finish().unwrap();
        for size in 0..bytes.len() {
            assert!(TableStatistics::default().merge(&bytes[..size]).is_none());
        }
        let mut invalid = SpoCollector::default();
        invalid.add_user_key(&key, true);
        invalid.add_user_key(&[], true);
        assert!(invalid.finish().is_none());
    }

    #[test]
    fn too_many_predicates_omit_the_property() {
        let term = EncodedTerm::from(&rdf::TYPE);
        let mut collector = SpoCollector::default();
        for i in 0..=MAX_ENTRIES {
            let predicate = EncodedTerm::from(&NamedNode::new_unchecked(format!("urn:p{i}")));
            collector.add_user_key(&encode_term_triple(&term, &predicate, &term), true);
        }
        assert!(collector.finish().is_none());
    }
}
