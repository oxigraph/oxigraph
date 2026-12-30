//! Properties for one SST, or the union of the properties of all live SSTs.
//! Only the SPO index is needed for each graph scope. The graphs index also
//! includes empty graphs and may contain the same graph in many bulk loads.

use super::distinct::Distinct;
use super::frequent::ObjectStatistics;
use super::versions::Versions;
use super::{
    GraphStatistics, PredicateCounts, PredicateMap, read_bytes, read_count, read_named_node,
    write_count,
};

use crate::storage::binary_encoder::{TermReader, WRITTEN_NODE_SIZE};
use crate::storage::numeric_encoder::StrHash;
use crate::storage::rocksdb_wrapper::TablePropertyCollector;
use rustc_hash::FxHashSet;
use std::ffi::CStr;

// Version of the SST property, independent of the store format.
const PROPERTY_VERSION: u8 = 1;

// Bound the predicate vocabulary and keep the whole SST property within 1 MiB.
const MAX_ENTRIES: usize = 16 * 1024;
const MAX_PROPERTY_BYTES: usize = 1 << 20;

struct Counts<P = PredicateStatistics> {
    quads: u64,
    subjects: Distinct,
    versions: Versions,
    predicates: PredicateMap<P>,
    complete: bool,
}

impl<P> Default for Counts<P> {
    fn default() -> Self {
        Self {
            quads: 0,
            subjects: Distinct::default(),
            versions: Versions::default(),
            predicates: PredicateMap::default(),
            complete: true,
        }
    }
}

struct PredicateStatistics {
    quads: u64,
    subject_count: u64,
    sketches: Option<Sketches>,
}

impl Default for PredicateStatistics {
    fn default() -> Self {
        Self {
            quads: 0,
            subject_count: 0,
            sketches: Some(Sketches::default()),
        }
    }
}

#[derive(Default)]
struct Sketches {
    subjects: Distinct,
    objects: ObjectStatistics,
}

impl PredicateStatistics {
    fn subjects(&self, disjoint: bool) -> Option<u64> {
        if disjoint {
            return Some(self.subject_count);
        }
        let sketch = &self.sketches.as_ref()?.subjects;
        let estimate = sketch.count().min(self.subject_count);
        // If every table has one row per subject, a small sketch undercount
        // would double the estimated lookup cost. Allow roughly two standard
        // errors (1.04 / sqrt(512) each), but respect exact small sets.
        if self.subject_count == self.quads
            && matches!(sketch, Distinct::HyperLogLog(_))
            && self.quads - estimate <= self.quads / 10
        {
            Some(self.quads)
        } else {
            Some(estimate)
        }
    }
}

// First and last encoded (subject, predicate) in one nonempty SPO table.
type KeyRange = (Vec<u8>, Vec<u8>);

pub(in crate::storage) type SpoCollector = TableCollector<false>;
pub(in crate::storage) type SpogCollector = TableCollector<true>;

pub(in crate::storage) struct TableCollector<const SPOG: bool> {
    counts: Option<Counts<usize>>,
    // Keep an index into the vector so repeated pairs require no map lookup.
    predicates: Vec<PredicateStatistics>,
    subject_hash: u64,
    pair: Option<CachedPair>,
    bytes: Vec<u8>,
}

struct CachedPair {
    first: Vec<u8>,
    last: Vec<u8>,
    hash: u64,
    predicate: StrHash,
    index: Option<usize>,
}

impl<const SPOG: bool> Default for TableCollector<SPOG> {
    fn default() -> Self {
        Self {
            counts: Some(Counts::default()),
            predicates: Vec::new(),
            subject_hash: 0,
            pair: None,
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
    fn index(&mut self, predicate: StrHash) -> Option<usize> {
        let stats = self.counts.as_mut()?;
        let next = self.predicates.len();
        if next == MAX_ENTRIES {
            let index = stats.predicates.get(&predicate).copied();
            if index.is_none() {
                stats.complete = false;
            }
            return index;
        }
        Some(*stats.predicates.entry(predicate).or_insert_with(|| {
            self.predicates.push(PredicateStatistics::default());
            next
        }))
    }

    fn add(&mut self, key: &[u8], is_put: bool, sequence: u64) -> Option<()> {
        let stats = self.counts.as_mut()?;
        // SPO order groups each subject and each (subject, predicate) pair.
        let last = self.pair.as_ref();
        let (pair_hash, index, predicate, mut object) = if let Some(pair) = last
            && let Some(input) = key.strip_prefix(pair.last.as_slice())
        {
            (pair.hash, pair.index, pair.predicate, input)
        } else {
            // Only a put updates the cached pair and its subject count.
            let (subject, tail) = if let Some(rest) = last.and_then(|pair| {
                key.strip_prefix(&pair.last[..pair.last.len() - WRITTEN_NODE_SIZE])
            }) {
                (self.subject_hash, rest)
            } else {
                let mut tail = key;
                tail.read_term().ok()?;
                let len = key.len() - tail.len();
                let hash = Distinct::hash(&key[..len]);
                if is_put {
                    stats.subjects.insert(hash);
                    self.subject_hash = hash;
                }
                if tail.is_empty() {
                    return stats.versions.add(hash, is_put, sequence, None);
                }
                (hash, tail)
            };
            let mut object = tail;
            let predicate = read_named_node(&mut object)?;
            let pair_hash = combine(subject, Distinct::iri_hash(predicate));
            let index = self.index(predicate);
            if is_put {
                if let Some(i) = index {
                    let counts = &mut self.predicates[i];
                    counts.subject_count += 1;
                    counts.sketches.as_mut()?.subjects.insert(self.subject_hash);
                }
                let pair = &key[..key.len() - object.len()];
                if let Some(cached) = &mut self.pair {
                    pair.clone_into(&mut cached.last);
                    cached.hash = pair_hash;
                    cached.predicate = predicate;
                    cached.index = index;
                } else {
                    self.pair = Some(CachedPair {
                        first: pair.to_vec(),
                        last: pair.to_vec(),
                        hash: pair_hash,
                        predicate,
                        index,
                    });
                }
            }
            (pair_hash, index, predicate, object)
        };

        // Graph names have fixed width.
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
            .add(hash, is_put, sequence, Some(predicate))?;
        if is_put {
            stats.quads += 1;
        }
        if let Some(index) = index {
            let counts = &mut self.predicates[index];
            counts.sketches.as_mut()?.objects.add(object_hash, is_put);
            counts.quads += u64::from(is_put);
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
        if let Some(pair) = &self.pair {
            bytes.extend_from_slice(&pair.first);
            bytes.extend_from_slice(&pair.last);
        }

        // Even at MAX_ENTRIES the directory fits: 16 bytes for the IRI
        // hash and at most two ten-byte counts per predicate. Details cover
        // a prefix of this directory, prioritizing the busiest predicates.
        let mut directory = stats.predicates;
        let mut entries: Vec<_> = directory
            .iter()
            .map(|(&id, &index)| (id, &self.predicates[index]))
            .collect();
        entries.sort_unstable_by_key(|(id, counts)| {
            (std::cmp::Reverse(counts.quads), id.to_be_bytes())
        });
        bytes.push(u8::from(stats.complete));
        bytes.extend(u16::try_from(entries.len()).unwrap().to_be_bytes());
        let details = bytes.len();
        bytes.extend([0; 2]);
        for (position, &(predicate, counts)) in entries.iter().enumerate() {
            // Reuse the collector's index for references in the version sample.
            *directory.get_mut(&predicate)? = position;
            bytes.extend(predicate.to_be_bytes());
            write_count(bytes, counts.quads);
            write_count(bytes, counts.subject_count);
        }
        stats.versions.encode(bytes, &directory);
        let mut written = 0_u16;
        for (_, counts) in entries {
            let start = bytes.len();
            let sketches = counts.sketches.as_ref()?;
            sketches.subjects.encode(bytes);
            sketches.objects.encode(bytes, counts.quads);
            if bytes.len() > MAX_PROPERTY_BYTES {
                bytes.truncate(start);
                break;
            }
            written += 1;
        }
        bytes[details..details + 2].copy_from_slice(&written.to_be_bytes());
        Some(bytes)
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
        let quads = read_count(&mut input)?;
        self.counts.quads = self.counts.quads.checked_add(quads)?;
        self.counts.subjects.merge(&mut input)?;
        if quads != 0 {
            let mut read_pair = || {
                let start = input;
                input.read_term().ok()?;
                read_named_node(&mut input)?;
                Some(start[..start.len() - input.len()].to_vec())
            };
            let first = read_pair()?;
            let last = read_pair()?;
            if first > last {
                return None;
            }
            self.ranges.push((first, last));
        }
        let complete = match *input.split_off_first()? {
            0 => false,
            1 => true,
            _ => return None,
        };
        let len = usize::from(u16::from_be_bytes(read_bytes(&mut input)?));
        let details = usize::from(u16::from_be_bytes(read_bytes(&mut input)?));
        if len > MAX_ENTRIES || details > len {
            return None;
        }
        let mut directory = Vec::with_capacity(len);
        let mut remaining = quads;
        for _ in 0..len {
            let predicate = StrHash::from_be_bytes(read_bytes(&mut input)?);
            let rows = read_count(&mut input)?;
            let subjects = read_count(&mut input)?;
            if (subjects == 0) != (rows == 0) || subjects > rows {
                return None;
            }
            remaining = remaining.checked_sub(rows)?;
            directory.push((predicate, rows, subjects));
        }
        if complete && remaining != 0 {
            return None;
        }

        self.counts
            .versions
            .merge(&mut input, |i| directory.get(i).map(|row| row.0))?;

        // A predicate is known only if every incomplete directory lists it.
        let predicates = &mut self.counts.predicates;
        if predicates.is_empty() && self.counts.complete {
            predicates.reserve(len);
        } else if !complete && !predicates.is_empty() {
            let known: FxHashSet<_> = directory.iter().map(|(p, _, _)| *p).collect();
            predicates.retain(|p, _| known.contains(p));
        }
        for (i, (predicate, rows, subjects)) in directory.into_iter().enumerate() {
            let counts = if self.counts.complete {
                Some(predicates.entry(predicate).or_default())
            } else {
                predicates.get_mut(&predicate)
            };
            let mut sketches = None;
            if let Some(counts) = counts {
                counts.quads = counts.quads.checked_add(rows)?;
                counts.subject_count = counts.subject_count.checked_add(subjects)?;
                if i < details {
                    sketches = counts.sketches.as_mut();
                } else {
                    counts.sketches = None;
                }
            }
            if i < details {
                // Consume even an unusable sketch to locate the next one.
                let mut unused = Sketches::default();
                let sketches = sketches.unwrap_or(&mut unused);
                sketches.subjects.merge(&mut input)?;
                sketches.objects.merge(&mut input, rows)?;
            }
        }
        self.counts.complete &= complete;
        input.is_empty().then_some(())
    }

    pub(in crate::storage) fn distinct_subjects(&self) -> u64 {
        let count = self.counts.subjects.count();
        self.counts.versions.corrections().total.adjust(count)
    }

    // Summing the per-table counts avoids rounding a single lookup up to two
    // rows when a sketch slightly underestimates the number of subjects.
    fn merge_subject_counts(&mut self) -> Option<()> {
        self.ranges.sort_unstable();
        let mut disjoint = true;
        for [(_, last), (first, _)] in self.ranges.array_windows() {
            if last > first {
                // Use the sketches, but keep looking for split pairs. Each
                // known duplicate tightens the upper bound on distinct subjects.
                disjoint = false;
            } else if last == first {
                // A compaction can split the objects of one pair across files.
                let mut pair = first.as_slice();
                pair.read_term().ok()?;
                if let Some(counts) = self.counts.predicates.get_mut(&read_named_node(&mut pair)?) {
                    counts.subject_count = counts.subject_count.checked_sub(1)?;
                }
            }
        }
        disjoint.then_some(())
    }

    pub(in crate::storage) fn into_graph(mut self) -> GraphStatistics {
        let disjoint = self.merge_subject_counts().is_some();
        let corrections = self.counts.versions.corrections();
        let quads = corrections.total.adjust(self.counts.quads);
        let predicates = self
            .counts
            .predicates
            .into_iter()
            .filter_map(|(predicate, p)| {
                let live = corrections
                    .predicates
                    .get(&predicate)
                    .map_or(p.quads, |ratio| ratio.adjust(p.quads))
                    .min(quads);
                if live == 0 {
                    // In a partial directory an explicit zero is meaningful.
                    return (!self.counts.complete).then_some((predicate, PredicateCounts::EMPTY));
                }
                let subjects = p.subjects(disjoint).map(|n| n.min(live));
                let (objects, frequencies) = if let Some(sketches) = p.sketches {
                    let (objects, frequencies) = sketches.objects.into_counts(p.quads, live);
                    (Some(objects), frequencies)
                } else {
                    (None, None)
                };
                Some((
                    predicate,
                    PredicateCounts {
                        quads: live,
                        subjects,
                        objects,
                        frequencies,
                    },
                ))
            })
            .collect();
        GraphStatistics {
            quads,
            distinct_subjects: self.counts.subjects.count().min(quads),
            predicates,
            complete: self.counts.complete,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{NamedNode, vocab::rdf};
    use crate::storage::binary_encoder::{encode_term_quad, encode_term_triple};
    use crate::storage::numeric_encoder::EncodedTerm;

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
        assert_eq!(graph.counts(&p).unwrap().subjects, Some(1));
        assert_eq!(graph.counts(&p).unwrap().objects, Some(2));
        assert_eq!(graph.counts(&p).unwrap().quads, 4);
        assert_eq!(graph.counts(&rdf::TYPE).unwrap().quads, 4);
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
        assert_eq!(graph.counts(&predicate).unwrap().subjects, Some(100));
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
    fn split_pair_before_or_after_an_overlap() {
        let predicate = NamedNode::new_unchecked("urn:p");
        let p = EncodedTerm::from(&predicate);
        // Subject 50 has two objects split across SSTs. Interleave two
        // other SSTs on either side of that boundary, keeping the data fixed.
        for overlap in [0..24, 76..100] {
            let mut collectors: [SpoCollector; 4] =
                std::array::from_fn(|_| SpoCollector::default());
            for i in 0..100_u128 {
                let subject = EncodedTerm::NumericalBlankNode {
                    id: i.to_be_bytes(),
                };
                let part = if overlap.contains(&i) {
                    2 + usize::from(i % 2 == 1)
                } else {
                    usize::from(i > 50)
                };
                collectors[part].add_user_key(&encode_term_triple(&subject, &p, &p), true, 0);
                if i == 50 {
                    collectors[1].add_user_key(
                        &encode_term_triple(&subject, &p, &subject),
                        true,
                        0,
                    );
                }
            }
            let mut merged = TableStatistics::default();
            for mut collector in collectors {
                merged.merge(collector.finish().unwrap()).unwrap();
            }
            let graph = merged.into_graph();
            assert_eq!(
                graph.quad_count(Some(&predicate.clone().into()), Some(&predicate), None),
                Some(2)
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
        let graph = merged.into_graph();
        let counts = graph.counts(&predicate).unwrap();
        assert_eq!(counts.quads, 20);
        assert_eq!(counts.subjects, Some(18));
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
        assert_eq!(graph.counts(&rdf::TYPE).unwrap().quads, 1);
    }

    #[test]
    fn frequent_objects_follow_duplicates_and_deletes() {
        let predicate = rdf::TYPE;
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
        assert_eq!(counts.subjects, Some(1));
        assert_eq!(counts.quads, 2);
        assert_eq!(counts.objects, Some(2));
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
    fn predicate_overflow_keeps_known_counts() {
        let term = EncodedTerm::from(&rdf::TYPE);
        let mut large = SpoCollector::default();
        for i in 0..MAX_ENTRIES {
            let predicate = EncodedTerm::from(&NamedNode::new_unchecked(format!("urn:p{i}")));
            large.add_user_key(&encode_term_triple(&term, &predicate, &term), true, 0);
        }
        let missing = encode_term_triple(&term, &term, &term);
        large.add_user_key(&missing, true, 0);
        let known = NamedNode::new_unchecked("urn:p0");
        let extra = encode_term_triple(
            &term,
            &EncodedTerm::from(&known),
            &EncodedTerm::BooleanLiteral(true.into()),
        );
        large.add_user_key(&extra, true, 0);
        let mut small = SpoCollector::default();
        small.add_user_key(&missing, true, 0);
        let large = large.finish().unwrap();
        let small = small.finish().unwrap();
        assert!(large.len() <= MAX_PROPERTY_BYTES);
        for tables in [[small, large], [large, small]] {
            let mut merged = TableStatistics::default();
            for table in tables {
                merged.merge(table).unwrap();
            }
            let graph = merged.into_graph();
            assert_eq!(graph.quads, MAX_ENTRIES as u64 + 3);
            assert!(!graph.complete);
            assert_eq!(graph.quad_count(None, Some(&known), None), Some(2));
            assert_eq!(graph.quad_count(None, Some(&rdf::TYPE), None), None);
        }
    }

    #[test]
    fn missing_sketches_do_not_erase_rows_or_imply_zero() {
        let term = EncodedTerm::from(&rdf::TYPE);
        let mut large = SpoCollector::default();
        let mut predicates = (0..MAX_ENTRIES)
            .map(|i| NamedNode::new_unchecked(format!("urn:p{i}")))
            .collect::<Vec<_>>();
        predicates.sort_unstable_by_key(|p| StrHash::new(p.as_str()).to_be_bytes());
        let cold = predicates.last().unwrap();
        let hot = &predicates[0];
        for predicate in &predicates {
            for j in 0_u128..if predicate == hot { 20 } else { 6 } {
                let object = EncodedTerm::NumericalBlankNode {
                    id: j.to_be_bytes(),
                };
                large.add_user_key(
                    &encode_term_triple(&term, &EncodedTerm::from(predicate), &object),
                    true,
                    0,
                );
            }
        }
        let mut small = SpoCollector::default();
        small.add_user_key(
            &encode_term_triple(&term, &EncodedTerm::from(cold), &term),
            true,
            0,
        );
        let large = large.finish().unwrap();
        let small = small.finish().unwrap();
        assert!(large.len() <= MAX_PROPERTY_BYTES);
        for tables in [[small, large], [large, small]] {
            let mut merged = TableStatistics::default();
            for table in tables {
                merged.merge(table).unwrap();
            }
            let graph = merged.into_graph();
            assert!(graph.complete);
            assert_eq!(graph.predicates.len(), MAX_ENTRIES);
            assert_eq!(graph.counts(hot).unwrap().objects, Some(20));
            assert_eq!(graph.quad_count(None, Some(cold), None), Some(7));
            assert_eq!(graph.counts(cold).unwrap().objects, None);
            let value = rdf::TYPE.into();
            assert_eq!(graph.quad_count(None, Some(cold), Some(&value)), None);
            assert_eq!(
                graph.quad_count(None, Some(&rdf::TYPE), Some(&value)),
                Some(0)
            );
        }
    }

    #[test]
    fn skew_in_a_rare_predicate_survives_busy_tables() {
        let predicate = NamedNode::new_unchecked("urn:rare");
        let common = NamedNode::new_unchecked("urn:common");
        let mut merged = TableStatistics::default();
        for batch in 0..2 {
            let mut collector = SpoCollector::default();
            for i in 0..10_000_u128 {
                let subject = EncodedTerm::NumericalBlankNode {
                    id: (batch * 10_000 + i).to_be_bytes(),
                };
                let (p, object) = if i < 80 {
                    (predicate.clone(), EncodedTerm::from(&common))
                } else if i < 100 {
                    (predicate.clone(), subject.clone())
                } else {
                    (rdf::TYPE, subject.clone())
                };
                collector.add_user_key(
                    &encode_term_triple(&subject, &EncodedTerm::from(&p), &object),
                    true,
                    0,
                );
            }
            merged.merge(collector.finish().unwrap()).unwrap();
        }
        // Force the limiting case where no keys survive version sampling.
        merged.counts.versions = Versions::default();
        let graph = merged.into_graph();
        let estimate = graph
            .quad_count(None, Some(&predicate), Some(&common.into()))
            .unwrap();
        assert!((150..=160).contains(&estimate));
    }
}
