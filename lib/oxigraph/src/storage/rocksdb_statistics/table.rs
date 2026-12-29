//! Properties for one SST, or the union of the properties of all live SSTs.
//! Only the SPO index is needed for each graph scope. The graphs index also
//! includes empty graphs and may contain the same graph in many bulk loads.

use super::distinct::Distinct;
use super::versions::Versions;
use super::{GraphStatistics, PredicateCounts, read_count, write_count};
use crate::model::vocab::rdf;
use crate::storage::binary_encoder::{TermReader, WRITTEN_NODE_SIZE, write_term};
use crate::storage::numeric_encoder::EncodedTerm;
use crate::storage::rocksdb_wrapper::TablePropertyCollector;
use rustc_hash::FxHashMap;
use std::ffi::CStr;

// Version of the SST property, independent of the store format.
const PROPERTY_VERSION: u8 = 1;

// Bound each vocabulary independently and keep the whole SST property within 1 MiB.
const MAX_ENTRIES: usize = 16 * 1024;
const MAX_PROPERTY_BYTES: usize = 1 << 20;

struct Counts<P = PredicateStatistics> {
    quads: u64,
    subjects: Distinct,
    versions: Option<Versions>,
    // None means at least one table omitted the section. An empty map means zero.
    predicates: Option<FxHashMap<EncodedTerm, P>>,
    classes: Option<FxHashMap<EncodedTerm, u64>>,
}

impl<P> Default for Counts<P> {
    fn default() -> Self {
        Self {
            quads: 0,
            subjects: Distinct::default(),
            versions: Some(Versions::default()),
            predicates: Some(FxHashMap::default()),
            classes: Some(FxHashMap::default()),
        }
    }
}

#[derive(Default)]
struct PredicateStatistics {
    quads: u64,
    subject_count: u64,
    subject_sketch: Distinct,
    objects: Distinct,
}

impl PredicateStatistics {
    fn subjects(&self, disjoint: bool) -> u64 {
        if disjoint {
            return self.subject_count;
        }
        let estimate = self.subject_sketch.count().min(self.subject_count);
        // If every table has one row per subject, a small sketch undercount
        // would double the estimated lookup cost. Allow roughly two standard
        // errors (1.04 / sqrt(512) each), but respect exact small sets.
        if self.subject_count == self.quads
            && matches!(self.subject_sketch, Distinct::HyperLogLog(_))
            && self.quads - estimate <= self.quads / 10
        {
            self.quads
        } else {
            estimate
        }
    }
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
    pair_hash: u64,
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
            pair_hash: 0,
            range: None,
            bytes: Vec::new(),
        }
    }
}

// Mix the existing term hashes in index order. Multiplication and rotation
// keep repeated terms (e.g. a self-loop) from cancelling each other out.
fn combine(prefix: u64, term: u64) -> u64 {
    (prefix.rotate_left(27) ^ term).wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

impl<const SPOG: bool> TableCollector<SPOG> {
    fn record_pair(&mut self, pair: &[u8], mut predicate: &[u8], pair_hash: u64) -> Option<()> {
        let stats = self.counts.as_mut()?;
        self.pair_hash = pair_hash;
        let predicate = predicate.read_term().ok()?;
        self.is_type = predicate == self.rdf_type;
        if let Some(predicates) = &mut stats.predicates {
            self.predicate_index = *predicates.entry(predicate).or_insert_with(|| {
                self.predicates.push(PredicateStatistics::default());
                self.predicates.len() - 1
            });
            if predicates.len() > MAX_ENTRIES {
                stats.predicates = None;
                self.predicates = Vec::new();
            } else {
                let counts = &mut self.predicates[self.predicate_index];
                counts.subject_count += 1;
                counts.subject_sketch.insert(self.subject_hash);
            }
        }

        let (_, last) = self
            .range
            .get_or_insert_with(|| (pair.to_vec(), Vec::new()));
        pair.clone_into(last);
        Some(())
    }

    fn add(&mut self, key: &[u8], is_put: bool, sequence: u64) -> Option<()> {
        let stats = self.counts.as_mut()?;
        // SPO order groups each subject and each (subject, predicate) pair.
        let last = self.range.as_ref().map(|(_, last)| last.as_slice());

        let (pair_hash, tail, mut object) =
            if let Some(input) = last.and_then(|pair| key.strip_prefix(pair)) {
                (self.pair_hash, &key[self.subject_len..], input)
            } else {
                // Deletes participate only in sampling. Only a put updates the cached
                // subject and predicate, so the first put still counts the pair.
                let (subject, tail) = if let Some(rest) =
                    last.and_then(|pair| key.strip_prefix(&pair[..self.subject_len]))
                {
                    (self.subject_hash, rest)
                } else {
                    let mut tail = key;
                    tail.read_term().ok()?;
                    let len = key.len() - tail.len();
                    let hash = Distinct::hash(&key[..len]);
                    if is_put {
                        stats.subjects.insert(hash);
                        self.subject_len = len;
                        self.subject_hash = hash;
                    }
                    if tail.is_empty() {
                        return stats.versions.as_mut()?.add(
                            hash,
                            0,
                            is_put,
                            sequence,
                            tail,
                            &self.rdf_type,
                        );
                    }
                    (hash, tail)
                };
                let (predicate, object) = tail.split_first_chunk::<WRITTEN_NODE_SIZE>()?;
                let pair_hash = combine(subject, Distinct::hash(predicate));
                if is_put {
                    self.record_pair(&key[..key.len() - object.len()], predicate, pair_hash)?;
                }
                (pair_hash, tail, object)
            };

        // Graph names have fixed width. Only rdf:type needs the decoded object.
        let graph = if SPOG {
            let (value, graph) = object.split_last_chunk::<WRITTEN_NODE_SIZE>()?;
            object = value;
            Some(graph)
        } else {
            None
        };
        if object.is_empty() {
            return None;
        }
        let object_hash = Distinct::hash(object);
        let mut hash = combine(pair_hash, object_hash);
        if let Some(graph) = graph {
            hash = combine(hash, Distinct::hash(graph));
        }
        let stats = self.counts.as_mut()?;
        stats
            .versions
            .as_mut()?
            .add(hash, object_hash, is_put, sequence, tail, &self.rdf_type)?;
        if !is_put {
            return Some(());
        }
        stats.quads += 1;
        if stats.predicates.is_some() {
            let counts = &mut self.predicates[self.predicate_index];
            counts.quads += 1;
            counts.objects.insert(object_hash);
        }
        if self.is_type
            && let Some(classes) = &mut stats.classes
        {
            *classes.entry(object.read_term().ok()?).or_default() += 1;
            if classes.len() > MAX_ENTRIES {
                stats.classes = None;
            }
        }
        Some(())
    }
}

impl<const SPOG: bool> TablePropertyCollector for TableCollector<SPOG> {
    const NAME: &'static CStr = c"oxigraph.statistics";

    fn add_user_key(&mut self, key: &[u8], is_put: bool, sequence: u64) {
        if self.add(key, is_put, sequence).is_none() {
            self.counts = None;
            self.predicates = Vec::new();
        }
    }

    fn finish(&mut self) -> Option<&[u8]> {
        let stats = self.counts.take()?;
        let bytes = &mut self.bytes;
        bytes.push(PROPERTY_VERSION);
        write_count(bytes, stats.quads);
        stats.subjects.encode(bytes);
        // Reserve all lengths so each section can use the remaining space.
        let header = bytes.len();
        bytes.extend([0xff; 12]);
        if let Some(predicates) = stats.predicates {
            write_section(bytes, header, |bytes| {
                if let Some((first, last)) = &self.range {
                    bytes.extend_from_slice(first);
                    bytes.extend_from_slice(last);
                }
                for (predicate, index) in predicates {
                    let counts = &self.predicates[index];
                    write_term(bytes, &predicate);
                    write_count(bytes, counts.quads);
                    write_count(bytes, counts.subject_count);
                    counts.subject_sketch.encode(bytes);
                    counts.objects.encode(bytes);
                    if bytes.len() > MAX_PROPERTY_BYTES {
                        break;
                    }
                }
            });
        }
        if let Some(classes) = stats.classes {
            write_section(bytes, header + 4, |bytes| {
                for (class, count) in classes {
                    write_term(bytes, &class);
                    write_count(bytes, count);
                    if bytes.len() > MAX_PROPERTY_BYTES {
                        break;
                    }
                }
            });
        }
        if let Some(versions) = stats.versions {
            write_section(bytes, header + 8, |bytes| versions.encode(bytes));
        }
        Some(bytes)
    }
}

// A length of u32::MAX marks an omitted section. Lengths let readers skip
// subsequent copies of a section once any live table has omitted it.
fn write_section(bytes: &mut Vec<u8>, offset: usize, write: impl FnOnce(&mut Vec<u8>)) {
    let start = bytes.len();
    write(bytes);
    if bytes.len() > MAX_PROPERTY_BYTES {
        bytes.truncate(start);
    } else {
        let len = u32::try_from(bytes.len() - start).unwrap();
        bytes[offset..offset + 4].copy_from_slice(&len.to_be_bytes());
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
        self.counts.quads = self.counts.quads.checked_add(read_count(&mut input)?)?;
        self.counts.subjects.merge(&mut input)?;
        let mut lengths = input.split_off(..12)?;
        let mut section = || {
            let len = u32::from_be_bytes(lengths.split_off(..4)?.try_into().ok()?);
            if len == u32::MAX {
                Some(None)
            } else {
                Some(Some(input.split_off(..len as usize)?))
            }
        };
        if let (Some(data), Some(predicates)) = (section()?, &mut self.counts.predicates) {
            Self::merge_predicates(data, predicates, &mut self.ranges)?;
        } else {
            self.counts.predicates = None;
            self.ranges.clear();
        }
        if let (Some(mut data), Some(classes)) = (section()?, &mut self.counts.classes) {
            while !data.is_empty() {
                let class = data.read_term().ok()?;
                let count = classes.entry(class).or_default();
                *count = count.checked_add(read_count(&mut data)?)?;
            }
        } else {
            self.counts.classes = None;
        }
        if let (Some(data), Some(versions)) = (section()?, &mut self.counts.versions) {
            versions.merge(data)?;
        } else {
            self.counts.versions = None;
        }
        input.is_empty().then_some(())
    }

    fn merge_predicates(
        mut input: &[u8],
        predicates: &mut FxHashMap<EncodedTerm, PredicateStatistics>,
        ranges: &mut Vec<KeyRange>,
    ) -> Option<()> {
        if !input.is_empty() {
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
            ranges.push((first, last));
        }
        while !input.is_empty() {
            let predicate = input.read_term().ok()?;
            let counts = predicates.entry(predicate).or_default();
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
        Some(())
    }

    pub(in crate::storage) fn distinct_subjects(&self) -> u64 {
        let count = self.counts.subjects.count();
        self.counts
            .versions
            .as_ref()
            .map_or(count, |v| v.corrections().total.adjust(count))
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
                let counts = self
                    .counts
                    .predicates
                    .as_mut()?
                    .get_mut(&pair.read_term().ok()?)?;
                counts.subject_count = counts.subject_count.checked_sub(1)?;
            }
        }
        Some(())
    }

    pub(in crate::storage) fn into_graph(mut self) -> GraphStatistics {
        let disjoint = self.merge_subject_counts().is_some();
        let corrections = self
            .counts
            .versions
            .as_ref()
            .map_or_default(Versions::corrections);
        let quads = corrections.total.adjust(self.counts.quads);
        if let Some(classes) = &mut self.counts.classes {
            for (class, ratio) in corrections.classes {
                if let Some(count) = classes.get_mut(&class) {
                    *count = ratio.adjust(*count).min(quads);
                }
            }
        }
        let predicates = self.counts.predicates.map(|predicates| {
            predicates
                .into_iter()
                .map(|(predicate, p)| {
                    let quads = corrections
                        .predicates
                        .get(&predicate)
                        .map_or(p.quads, |ratio| ratio.adjust(p.quads))
                        .min(quads);
                    (
                        predicate,
                        PredicateCounts {
                            quads,
                            subjects: p.subjects(disjoint).min(quads),
                            objects: p.objects.count().min(quads),
                        },
                    )
                })
                .filter(|(_, counts)| counts.quads > 0)
                .collect()
        });
        let object_frequencies =
            if let (Some(versions), Some(predicates)) = (&self.counts.versions, &predicates) {
                versions.frequent_objects(predicates)
            } else {
                FxHashMap::default()
            };
        GraphStatistics {
            quads,
            distinct_subjects: self.counts.subjects.count().min(quads),
            predicates,
            object_frequencies,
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
            collector.add_user_key(&key, true, 0);
        }
        let mut merged = TableStatistics::default();
        merged.merge(collector.finish().unwrap()).unwrap();
        let graph = merged.into_graph();
        assert_eq!(graph.distinct_subjects, 1);
        assert_eq!(graph.counts(&p).unwrap().subjects, 1);
        assert_eq!(graph.counts(&p).unwrap().objects, 2);
        assert_eq!(graph.counts(&p).unwrap().quads, 4);
        assert_eq!(graph.classes.unwrap()[&p_term], 2);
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
                collector.add_user_key(key, true, 0);
            }
            merged.merge(collector.finish().unwrap()).unwrap();
        }
        let graph = merged.into_graph();
        // A slight undercount would round the average up to three rows per lookup.
        assert_eq!(graph.counts(&predicate).unwrap().subjects, 100);
        assert_eq!(
            graph.quad_count(Some(&predicate.clone().into()), Some(&predicate), None),
            Some(2)
        );
    }

    #[test]
    fn functional_predicate_in_interleaved_tables() {
        let predicate = NamedNode::new_unchecked("urn:p");
        let p = EncodedTerm::from(&predicate);
        for extra_object in [false, true] {
            let mut merged = TableStatistics::default();
            for start in 0..2 {
                let mut collector = SpoCollector::default();
                for i in (start..100_u128).step_by(2) {
                    let subject = EncodedTerm::NumericalBlankNode {
                        id: i.to_be_bytes(),
                    };
                    collector.add_user_key(&encode_term_triple(&subject, &p, &p), true, 0);
                    if extra_object && i == 0 {
                        collector.add_user_key(
                            &encode_term_triple(&subject, &p, &subject),
                            true,
                            0,
                        );
                    }
                }
                merged.merge(collector.finish().unwrap()).unwrap();
            }
            let graph = merged.into_graph();
            assert_eq!(
                graph.quad_count(Some(&predicate.clone().into()), Some(&predicate), None),
                Some(if extra_object { 2 } else { 1 })
            );
        }
    }

    #[test]
    fn overlapping_subject_ranges_use_the_union() {
        let predicate = NamedNode::new_unchecked("urn:p");
        let p = EncodedTerm::from(&predicate);
        let mut merged = TableStatistics::default();
        for (range, object) in [(0_u128..10, &p), (8..18, &EncodedTerm::from(&rdf::TYPE))] {
            let mut collector = SpoCollector::default();
            for i in range {
                let subject = EncodedTerm::NumericalBlankNode {
                    id: i.to_be_bytes(),
                };
                collector.add_user_key(&encode_term_triple(&subject, &p, object), true, 0);
            }
            merged.merge(collector.finish().unwrap()).unwrap();
        }
        let counts = merged.into_graph().counts(&predicate).unwrap();
        assert_eq!(counts.quads, 20);
        assert_eq!(counts.subjects, 18);
    }

    #[test]
    fn sampled_deletes_distinguish_named_graphs() {
        let p = EncodedTerm::from(&rdf::TYPE);
        let class = EncodedTerm::from(&NamedNode::new_unchecked("urn:class"));
        let first = encode_term_quad(&p, &p, &class, &p);
        let second = encode_term_quad(&p, &p, &class, &class);
        let mut puts = SpogCollector::default();
        puts.add_user_key(&first, true, 0);
        puts.add_user_key(&second, true, 0);
        let mut deletes = SpogCollector::default();
        deletes.add_user_key(&first, false, 1);
        let mut merged = TableStatistics::default();
        merged.merge(deletes.finish().unwrap()).unwrap();
        merged.merge(puts.finish().unwrap()).unwrap();
        let graph = merged.into_graph();
        assert_eq!(graph.quads, 1);
        assert_eq!(graph.classes.unwrap()[&class], 1);
    }

    #[test]
    fn frequent_objects_follow_live_sampled_keys() {
        let predicate = NamedNode::new_unchecked("urn:p");
        let p = EncodedTerm::from(&predicate);
        let object = |i| NamedNode::new_unchecked(format!("urn:o{i}"));
        let mut puts = SpoCollector::default();
        let mut deletes = SpoCollector::default();
        for i in 0_u128..2048 {
            let subject = EncodedTerm::NumericalBlankNode {
                id: i.to_be_bytes(),
            };
            let value = if i < 1024 {
                0
            } else if i < 1536 {
                1
            } else {
                i
            };
            let key = encode_term_triple(&subject, &p, &EncodedTerm::from(&object(value)));
            puts.add_user_key(&key, true, 0);
            if value == 0 {
                deletes.add_user_key(&key, false, 1);
            }
        }
        let puts = puts.finish().unwrap();
        let deletes = deletes.finish().unwrap();
        for deleted in [false, true] {
            let mut merged = TableStatistics::default();
            if deleted {
                merged.merge(deletes).unwrap();
            }
            // Loading the same data twice must not double the frequencies.
            merged.merge(puts).unwrap();
            merged.merge(puts).unwrap();
            let graph = merged.into_graph();
            let estimate = |value| {
                graph
                    .quad_count(None, Some(&predicate), Some(&object(value).into()))
                    .unwrap()
            };
            if deleted {
                assert!(estimate(0) <= 2);
            } else {
                assert!((700..=1350).contains(&estimate(0)));
            }
            assert!((300..=750).contains(&estimate(1)));
            assert!(estimate(2000) <= 2);
        }
    }

    #[test]
    fn deletes_do_not_count_as_subjects_or_pairs() {
        let predicate = NamedNode::new_unchecked("urn:p");
        let p = EncodedTerm::from(&predicate);
        let mut collector = SpoCollector::default();
        for (i, is_put) in [(0_u128, false), (1, true), (2, false), (3, true)] {
            let object = EncodedTerm::NumericalBlankNode {
                id: i.to_be_bytes(),
            };
            collector.add_user_key(&encode_term_triple(&p, &p, &object), is_put, 128);
        }
        let mut merged = TableStatistics::default();
        merged.merge(collector.finish().unwrap()).unwrap();
        let graph = merged.into_graph();
        let counts = graph.counts(&predicate).unwrap();
        assert_eq!(counts.subjects, 1);
        assert_eq!(counts.quads, 2);
        assert_eq!(counts.objects, 2);
    }

    #[test]
    fn sampled_versions_merge_in_any_order() {
        let predicate = NamedNode::new_unchecked("urn:p");
        let p = EncodedTerm::from(&predicate);
        let mut puts = SpoCollector::default();
        let mut deletes = SpoCollector::default();
        let mut reinserts = SpoCollector::default();
        for i in 0_u128..2048 {
            let subject = EncodedTerm::NumericalBlankNode {
                id: i.to_be_bytes(),
            };
            let key = encode_term_triple(&subject, &p, &p);
            puts.add_user_key(&key, true, 0);
            deletes.add_user_key(&key, false, 3);
            reinserts.add_user_key(&key, true, 4);
        }
        let puts = puts.finish().unwrap();
        let deletes = deletes.finish().unwrap();
        let reinserts = reinserts.finish().unwrap();
        for tables in [[puts, deletes, reinserts], [reinserts, puts, deletes]] {
            let mut merged = TableStatistics::default();
            for table in tables {
                merged.merge(table).unwrap();
            }
            let graph = merged.into_graph();
            assert_eq!(graph.quads, 2048);
            assert_eq!(graph.counts(&predicate).unwrap().quads, 2048);
        }
    }

    #[test]
    fn unknown_property_version_is_rejected_before_merging() {
        let term = EncodedTerm::from(&rdf::TYPE);
        let mut collector = SpoCollector::default();
        collector.add_user_key(&encode_term_triple(&term, &term, &term), true, 0);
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
        collector.add_user_key(&key, true, 0);
        let bytes = collector.finish().unwrap();
        for size in 0..bytes.len() {
            assert!(TableStatistics::default().merge(&bytes[..size]).is_none());
        }
        let mut invalid = SpoCollector::default();
        invalid.add_user_key(&key, true, 0);
        invalid.add_user_key(&[], true, 0);
        assert!(invalid.finish().is_none());
    }

    #[test]
    fn predicate_overflow_keeps_totals_and_classes() {
        let term = EncodedTerm::from(&rdf::TYPE);
        let class = NamedNode::new_unchecked("urn:class");
        let key = encode_term_triple(&term, &term, &EncodedTerm::from(&class));
        let mut small = SpoCollector::default();
        small.add_user_key(
            &encode_term_triple(
                &EncodedTerm::from(&class),
                &term,
                &EncodedTerm::from(&class),
            ),
            true,
            0,
        );
        let small = small.finish().unwrap();
        for objects in [1, 5] {
            // One object hits the entry limit when rdf:type is added. Five
            // objects per predicate exceed the byte limit before the entry limit.
            let mut large = SpoCollector::default();
            let size = if objects == 1 {
                MAX_ENTRIES
            } else {
                MAX_ENTRIES - 1
            };
            for i in 0..size {
                let predicate = EncodedTerm::from(&NamedNode::new_unchecked(format!("urn:p{i}")));
                for j in 0..objects {
                    let object = EncodedTerm::NumericalBlankNode {
                        id: (j as u128).to_be_bytes(),
                    };
                    large.add_user_key(&encode_term_triple(&term, &predicate, &object), true, 0);
                }
            }
            large.add_user_key(&key, true, 0);
            let large = large.finish().unwrap();
            assert!(large.len() <= MAX_PROPERTY_BYTES);
            for tables in [[small, large], [large, small]] {
                let mut merged = TableStatistics::default();
                for table in tables {
                    merged.merge(table).unwrap();
                }
                let graph = merged.into_graph();
                assert_eq!(graph.quads, (size * objects) as u64 + 2);
                assert_eq!(graph.distinct_subjects, 2);
                assert!(graph.predicates.is_none());
                let predicate = rdf::TYPE;
                assert_eq!(graph.quad_count(None, Some(&predicate), None), None);
                assert_eq!(
                    graph.quad_count(None, Some(&predicate), Some(&class.clone().into())),
                    Some(2)
                );
            }
        }
    }

    #[test]
    fn class_overflow_uses_predicate_average() {
        let predicate = rdf::TYPE;
        let term = EncodedTerm::from(&predicate);
        let mut collector = SpoCollector::default();
        for i in 0..=MAX_ENTRIES {
            let class = EncodedTerm::from(&NamedNode::new_unchecked(format!("urn:c{i}")));
            collector.add_user_key(&encode_term_triple(&term, &term, &class), true, 0);
        }
        let mut merged = TableStatistics::default();
        merged.merge(collector.finish().unwrap()).unwrap();
        let graph = merged.into_graph();
        assert!(graph.classes.is_none());
        let counts = graph.counts(&predicate).unwrap();
        assert_eq!(counts.quads, MAX_ENTRIES as u64 + 1);
        assert_eq!(
            graph.quad_count(None, Some(&predicate), Some(&predicate.clone().into())),
            Some(counts.quads.div_ceil(counts.objects))
        );
    }
}
