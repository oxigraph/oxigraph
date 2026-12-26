//! Properties for one SST, or the union of the properties of all live SSTs.
//! Only the SPO index is needed for each graph scope. The graphs index also
//! includes empty graphs and may contain the same graph in many bulk loads.

use super::distinct::Distinct;
use super::{GraphStatistics, PredicateCounts, read_count};
use crate::model::vocab::rdf;
use crate::storage::binary_encoder::{TermReader, write_term};
use crate::storage::numeric_encoder::EncodedTerm;
use rustc_hash::FxHashMap;

// Avoid unbounded properties for datasets with a different predicate or class
// for each triple. Omit the whole property rather than publishing partial counts.
const MAX_ENTRIES: usize = 16 * 1024;
const MAX_PROPERTY_BYTES: usize = 1 << 20;

#[derive(Default)]
pub(in crate::storage) struct TableStatistics {
    subjects: Distinct,
    predicates: FxHashMap<EncodedTerm, PredicateStatistics>,
    classes: FxHashMap<EncodedTerm, u64>,
    // First and last encoded (subject, predicate) in each nonempty SPO table.
    ranges: Vec<(Vec<u8>, Vec<u8>)>,
}

#[derive(Default)]
struct PredicateStatistics {
    quads: u64,
    subject_count: u64,
    subject_sketch: Distinct,
    objects: Distinct,
}

impl TableStatistics {
    fn add(&mut self, key: &[u8], rdf_type: &EncodedTerm) -> Option<()> {
        let mut input = key;
        input.read_term().ok()?;
        let subject = Distinct::hash(&key[..key.len() - input.len()]);
        self.subjects.insert(subject);
        if input.is_empty() {
            return Some(()); // The graphs index has one term per key.
        }
        let predicate = input.read_term().ok()?;
        let pair = &key[..key.len() - input.len()];
        let object_bytes = input;
        let object = input.read_term().ok()?;
        let object_hash = Distinct::hash(&object_bytes[..object_bytes.len() - input.len()]);
        if predicate == *rdf_type {
            *self.classes.entry(object).or_default() += 1;
        }
        let counts = self.predicates.entry(predicate).or_default();
        counts.quads += 1;
        counts.objects.insert(object_hash);
        // SPO order makes all objects for a subject and predicate consecutive.
        let (_, last) = if let Some(range) = self.ranges.last_mut() {
            range
        } else {
            self.ranges.push_mut((pair.to_vec(), Vec::new()))
        };
        if last != pair {
            pair.clone_into(last);
            counts.subject_count += 1;
            counts.subject_sketch.insert(subject);
        }
        (self.predicates.len() + self.classes.len() <= MAX_ENTRIES).then_some(())
    }

    fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        self.subjects.encode(&mut bytes);
        bytes.extend((self.predicates.len() as u64).to_be_bytes());
        if let Some((first, last)) = self.ranges.first() {
            bytes.extend_from_slice(first);
            bytes.extend_from_slice(last);
        }
        for (predicate, counts) in &self.predicates {
            write_term(&mut bytes, predicate);
            bytes.extend(counts.quads.to_be_bytes());
            bytes.extend(counts.subject_count.to_be_bytes());
            counts.subject_sketch.encode(&mut bytes);
            counts.objects.encode(&mut bytes);
            if bytes.len() > MAX_PROPERTY_BYTES {
                return Vec::new();
            }
        }
        bytes.extend((self.classes.len() as u64).to_be_bytes());
        for (class, count) in &self.classes {
            write_term(&mut bytes, class);
            bytes.extend(count.to_be_bytes());
        }
        if bytes.len() > MAX_PROPERTY_BYTES {
            return Vec::new();
        }
        bytes
    }

    pub(in crate::storage) fn merge(&mut self, mut input: &[u8]) -> Option<()> {
        if input.len() > MAX_PROPERTY_BYTES {
            return None;
        }
        self.subjects.merge(&mut input)?;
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
            let counts = self.predicates.entry(predicate).or_default();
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
            let count = self.classes.entry(class).or_default();
            *count = count.checked_add(read_count(&mut input)?)?;
        }
        input.is_empty().then_some(())
    }

    pub(in crate::storage) fn distinct_subjects(&self) -> u64 {
        self.subjects.count()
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
                let counts = self.predicates.get_mut(&pair.read_term().ok()?)?;
                counts.subject_count = counts.subject_count.checked_sub(1)?;
            }
        }
        Some(())
    }

    pub(in crate::storage) fn into_graph(mut self) -> GraphStatistics {
        let disjoint = self.merge_subject_counts().is_some();
        let quads = self
            .predicates
            .values()
            .fold(0_u64, |sum, p| sum.saturating_add(p.quads));
        GraphStatistics {
            quads,
            distinct_subjects: self.subjects.count().min(quads),
            predicates: self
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
            classes: self.classes,
        }
    }
}

// The collector owns the output until RocksDB has copied the property.
pub(in crate::storage) struct TableCollector {
    rdf_type: EncodedTerm,
    statistics: Option<TableStatistics>,
    bytes: Vec<u8>,
}

impl TableCollector {
    pub(in crate::storage) fn new() -> Self {
        Self {
            rdf_type: EncodedTerm::from(&rdf::TYPE),
            statistics: Some(TableStatistics::default()),
            bytes: Vec::new(),
        }
    }

    pub(in crate::storage) fn add(&mut self, key: &[u8]) {
        if let Some(stats) = &mut self.statistics
            && stats.add(key, &self.rdf_type).is_none()
        {
            self.statistics = None;
        }
    }

    pub(in crate::storage) fn finish(&mut self) -> &[u8] {
        if let Some(stats) = self.statistics.take() {
            self.bytes = stats.encode();
        }
        &self.bytes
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
            let mut collector = TableCollector::new();
            for key in part {
                collector.add(key);
            }
            merged.merge(collector.finish()).unwrap();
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
            let mut collector = TableCollector::new();
            for i in range {
                let subject = EncodedTerm::NumericalBlankNode {
                    id: i.to_be_bytes(),
                };
                collector.add(&encode_term_triple(&subject, &p, object));
            }
            merged.merge(collector.finish()).unwrap();
        }
        let counts = merged.into_graph().counts(&predicate);
        assert_eq!(counts.quads, 20);
        assert_eq!(counts.subjects, 15);
    }

    #[test]
    fn incomplete_properties_are_not_used() {
        let term = EncodedTerm::from(&rdf::TYPE);
        let key = encode_term_triple(&term, &term, &term);
        let mut collector = TableCollector::new();
        collector.add(&key);
        let bytes = collector.finish();
        assert!(!bytes.is_empty());
        for size in 0..bytes.len() {
            assert!(TableStatistics::default().merge(&bytes[..size]).is_none());
        }
        let mut invalid = TableCollector::new();
        invalid.add(&key);
        invalid.add(&[]);
        assert!(invalid.finish().is_empty());
    }

    #[test]
    fn too_many_predicates_omit_the_property() {
        let term = EncodedTerm::from(&rdf::TYPE);
        let mut collector = TableCollector::new();
        for i in 0..=MAX_ENTRIES {
            let predicate = EncodedTerm::from(&NamedNode::new_unchecked(format!("urn:p{i}")));
            collector.add(&encode_term_triple(&term, &predicate, &term));
        }
        assert!(collector.finish().is_empty());
    }
}
