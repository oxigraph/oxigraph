//! Properties for one SST, or the union of the properties of all live SSTs.
//! Only the SPO index is needed for each graph scope. The graphs index also
//! includes empty graphs and may contain the same graph in many bulk loads.

use super::distinct::Distinct;
use super::{GraphStatistics, PredicateCounts, read_count};
use crate::model::vocab::rdf;
use crate::storage::binary_encoder::{TermReader, write_term};
use crate::storage::numeric_encoder::EncodedTerm;
use crate::storage::rocksdb_wrapper::TablePropertyCollector;
use rustc_hash::FxHashMap;
use std::ffi::CStr;

// Version of the SST property, independent of the store and summary formats.
const PROPERTY_VERSION: u8 = 1;

// Avoid unbounded properties for datasets with a different predicate or class
// for each triple. Omit the whole property rather than publishing partial counts.
const MAX_ENTRIES: usize = 16 * 1024;
const MAX_PROPERTY_BYTES: usize = 1 << 20;

#[derive(Default)]
struct Counts {
    subjects: Distinct,
    predicates: FxHashMap<EncodedTerm, PredicateStatistics>,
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

pub(in crate::storage) struct TableCollector {
    rdf_type: EncodedTerm,
    counts: Option<Counts>,
    range: Option<KeyRange>,
    bytes: Vec<u8>,
}

impl Default for TableCollector {
    fn default() -> Self {
        Self {
            rdf_type: EncodedTerm::from(&rdf::TYPE),
            counts: Some(Counts::default()),
            range: None,
            bytes: Vec::new(),
        }
    }
}

impl TableCollector {
    fn add(&mut self, key: &[u8]) -> Option<()> {
        let stats = self.counts.as_mut()?;
        let mut input = key;
        input.read_term().ok()?;
        let subject = Distinct::hash(&key[..key.len() - input.len()]);
        stats.subjects.insert(subject);
        if input.is_empty() {
            return Some(()); // The graphs index has one term per key.
        }
        let predicate = input.read_term().ok()?;
        let pair = &key[..key.len() - input.len()];
        let object_bytes = input;
        let object = input.read_term().ok()?;
        let object_hash = Distinct::hash(&object_bytes[..object_bytes.len() - input.len()]);
        if predicate == self.rdf_type {
            *stats.classes.entry(object).or_default() += 1;
        }
        let counts = stats.predicates.entry(predicate).or_default();
        counts.quads += 1;
        counts.objects.insert(object_hash);
        // SPO order makes all objects for a subject and predicate consecutive.
        let (_, last) = self
            .range
            .get_or_insert_with(|| (pair.to_vec(), Vec::new()));
        if last != pair {
            pair.clone_into(last);
            counts.subject_count += 1;
            counts.subject_sketch.insert(subject);
        }
        (stats.predicates.len() + stats.classes.len() <= MAX_ENTRIES).then_some(())
    }
}

impl TablePropertyCollector for TableCollector {
    const NAME: &'static CStr = c"oxigraph.statistics";

    fn add_user_key(&mut self, key: &[u8], is_put: bool) {
        if is_put && self.add(key).is_none() {
            self.counts = None;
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
        for (predicate, counts) in &stats.predicates {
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
    use crate::storage::binary_encoder::encode_term_triple;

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
            let mut collector = TableCollector::default();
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
            let mut collector = TableCollector::default();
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
        let mut collector = TableCollector::default();
        collector.add_user_key(&encode_term_triple(&term, &term, &term), true);
        let mut bytes = collector.finish().unwrap().to_vec();
        assert_eq!(bytes[0], PROPERTY_VERSION);
        bytes[0] = PROPERTY_VERSION + 1;
        let mut merged = TableStatistics::default();
        assert!(merged.merge(&bytes).is_none());
        assert_eq!(merged.distinct_subjects(), 0);
    }

    #[test]
    fn version_one_graph_property() {
        // Version 1 of the graphs index stores a small set of graph hashes,
        // followed by the predicate and class counts as big-endian u64s.
        let mut property = vec![1, 1];
        property.extend(42_u64.to_be_bytes());
        property.extend(0_u64.to_be_bytes());
        property.extend(0_u64.to_be_bytes());

        let mut merged = TableStatistics::default();
        if merged.merge(&property).is_some() {
            assert_eq!(merged.distinct_subjects(), 1);
        } else {
            assert_ne!(
                PROPERTY_VERSION, 1,
                "incompatible SST properties need a new version"
            );
            assert_eq!(merged.distinct_subjects(), 0);
        }
    }

    #[test]
    fn incomplete_properties_are_not_used() {
        let term = EncodedTerm::from(&rdf::TYPE);
        let key = encode_term_triple(&term, &term, &term);
        let mut collector = TableCollector::default();
        collector.add_user_key(&key, true);
        let bytes = collector.finish().unwrap();
        for size in 0..bytes.len() {
            assert!(TableStatistics::default().merge(&bytes[..size]).is_none());
        }
        let mut invalid = TableCollector::default();
        invalid.add_user_key(&key, true);
        invalid.add_user_key(&[], true);
        assert!(invalid.finish().is_none());
    }

    #[test]
    fn too_many_predicates_omit_the_property() {
        let term = EncodedTerm::from(&rdf::TYPE);
        let mut collector = TableCollector::default();
        for i in 0..=MAX_ENTRIES {
            let predicate = EncodedTerm::from(&NamedNode::new_unchecked(format!("urn:p{i}")));
            collector.add_user_key(&encode_term_triple(&term, &predicate, &term), true);
        }
        assert!(collector.finish().is_none());
    }
}
