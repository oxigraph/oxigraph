//! Keep the minimum key hash in each of 128 slots. Every version of a
//! winning key survives sampling, regardless of how SSTs are partitioned.

use super::{ObjectFrequencies, PredicateCounts, read_count};
use crate::storage::binary_encoder::{TermReader, write_term};
use crate::storage::numeric_encoder::{EncodedTerm, StrHash};
use rustc_hash::FxHashMap;

const SAMPLE_SIZE: usize = 128;

pub(super) struct Versions {
    entries: Box<[Option<Entry>; SAMPLE_SIZE]>,
}

impl Default for Versions {
    fn default() -> Self {
        Self {
            entries: Box::new([const { None }; SAMPLE_SIZE]),
        }
    }
}

struct Entry {
    hash: u64,
    object_hash: u64,
    // The low bit records whether the newest version is a put.
    latest: u64,
    puts: u64,
    predicate: Option<EncodedTerm>,
    class: Option<EncodedTerm>,
}

impl Versions {
    pub(super) fn add(
        &mut self,
        hash: u64,
        object_hash: u64,
        is_put: bool,
        sequence: u64,
        mut tail: &[u8],
        rdf_type: &EncodedTerm,
    ) -> Option<()> {
        // Bulk SSTs are written at sequence zero. A bulk reinsertion after
        // a transactional delete can be underestimated until compaction.
        let latest = (sequence << 1) | u64::from(is_put);
        self.insert(hash, object_hash, latest, u64::from(is_put), || {
            // The graphs index has no terms after the subject.
            if tail.is_empty() {
                return Some((None, None));
            }
            let predicate = tail.read_term().ok()?;
            let class = if predicate == *rdf_type {
                Some(tail.read_term().ok()?)
            } else {
                None
            };
            Some((Some(predicate), class))
        })
    }

    fn insert(
        &mut self,
        hash: u64,
        object_hash: u64,
        latest: u64,
        puts: u64,
        terms: impl FnOnce() -> Option<(Option<EncodedTerm>, Option<EncodedTerm>)>,
    ) -> Option<()> {
        let slot = &mut self.entries[usize::from(hash.to_le_bytes()[0]) % SAMPLE_SIZE];
        if let Some(old) = slot {
            if hash > old.hash {
                return Some(());
            }
            if hash == old.hash {
                old.latest = old.latest.max(latest);
                old.puts = old.puts.checked_add(puts)?;
                return Some(());
            }
        }
        let (predicate, class) = terms()?;
        *slot = Some(Entry {
            hash,
            object_hash,
            latest,
            puts,
            predicate,
            class,
        });
        Some(())
    }

    pub(super) fn encode(&self, bytes: &mut Vec<u8>) {
        for entry in self.entries.iter().flatten() {
            bytes.extend(entry.hash.to_be_bytes());
            bytes.extend(entry.latest.to_be_bytes());
            bytes.extend(entry.puts.to_be_bytes());
            bytes.push(u8::from(entry.predicate.is_some()) + u8::from(entry.class.is_some()));
            if let Some(predicate) = &entry.predicate {
                write_term(bytes, predicate);
            }
            if let Some(class) = &entry.class {
                write_term(bytes, class);
            } else if entry.predicate.is_some() {
                bytes.extend(entry.object_hash.to_be_bytes());
            }
        }
    }

    pub(super) fn merge(&mut self, mut input: &[u8]) -> Option<()> {
        while !input.is_empty() {
            let hash = read_count(&mut input)?;
            let latest = read_count(&mut input)?;
            let puts = read_count(&mut input)?;
            let terms = *input.split_off_first()?;
            if terms > 2 || (puts == 0 && latest & 1 != 0) {
                return None;
            }
            let predicate = if terms >= 1 {
                Some(input.read_term().ok()?)
            } else {
                None
            };
            let class = if terms == 2 {
                Some(input.read_term().ok()?)
            } else {
                None
            };
            let object_hash = if terms == 1 {
                read_count(&mut input)?
            } else {
                0
            };
            self.insert(hash, object_hash, latest, puts, || Some((predicate, class)))?;
        }
        Some(())
    }

    pub(super) fn frequent_objects(
        &self,
        predicates: &FxHashMap<EncodedTerm, PredicateCounts>,
    ) -> FxHashMap<EncodedTerm, ObjectFrequencies> {
        // Only live keys contribute. rdf:type already has its own class counts.
        let mut sample = Vec::with_capacity(SAMPLE_SIZE);
        for entry in self.entries.iter().flatten() {
            if entry.latest & 1 != 0
                && entry.class.is_none()
                && let Some(EncodedTerm::NamedNode { iri_id }) = &entry.predicate
            {
                sample.push((iri_id.to_be_bytes(), entry.object_hash));
            }
        }
        sample.sort_unstable();
        let mut result = FxHashMap::default();
        for group in sample.chunk_by(|a, b| a.0 == b.0) {
            let size = group.len() as u64;
            if size < 16 {
                continue;
            }
            let predicate = EncodedTerm::NamedNode {
                iri_id: StrHash::from_be_bytes(group[0].0),
            };
            let Some(counts) = predicates.get(&predicate) else {
                continue;
            };
            if counts.objects <= 1 || counts.objects >= counts.quads {
                continue;
            }
            let expected = size.div_ceil(counts.objects);
            let mut frequent = FxHashMap::default();
            let mut remaining = counts.quads;
            let mut distinct = counts.objects;
            for run in group.chunk_by(|a, b| a.1 == b.1) {
                let hits = run.len() as u64;
                // Require repeated observations well above the uniform expectation
                // (roughly three standard deviations for a small probability).
                if hits < 5 || hits.saturating_sub(expected).pow(2) < 9 * expected {
                    continue;
                }
                // Reserve at least one row for each remaining distinct object.
                distinct -= 1;
                let rows = scale(counts.quads, hits, size).min(remaining - distinct);
                frequent.insert(run[0].1, rows);
                remaining -= rows;
            }
            if !frequent.is_empty() {
                result.insert(
                    predicate,
                    ObjectFrequencies {
                        frequent,
                        other: scale(remaining, 1, distinct),
                    },
                );
            }
        }
        result
    }

    pub(super) fn corrections(&self) -> Corrections {
        let mut result = Corrections::default();
        if self
            .entries
            .iter()
            .flatten()
            .all(|e| e.puts == (e.latest & 1))
        {
            return result;
        }
        for entry in self.entries.iter().flatten() {
            if entry.puts == 0 {
                continue; // Deleting an absent key has no effect.
            }
            let live = entry.latest & 1;
            if let Some(predicate) = &entry.predicate {
                result.total.record(entry.puts, live);
                result
                    .predicates
                    .entry(predicate.clone())
                    .or_default()
                    .record(entry.puts, live);
                if let Some(class) = &entry.class {
                    result
                        .classes
                        .entry(class.clone())
                        .or_default()
                        .record(entry.puts, live);
                }
            } else {
                // Named graphs are already deduplicated by their distinct sketch.
                result.total.record(1, live);
            }
        }
        result
    }
}

#[derive(Default)]
pub(super) struct Corrections {
    pub total: Ratio,
    pub predicates: FxHashMap<EncodedTerm, Ratio>,
    pub classes: FxHashMap<EncodedTerm, Ratio>,
}

#[derive(Default)]
pub(super) struct Ratio {
    puts: u64,
    live: u64,
    keys: usize,
}

impl Ratio {
    fn record(&mut self, puts: u64, live: u64) {
        self.puts = self.puts.saturating_add(puts);
        self.live += live;
        self.keys += 1;
    }

    pub(super) fn adjust(&self, count: u64) -> u64 {
        // Avoid extrapolating from a handful of keys for a rare predicate.
        if self.live == self.puts || (self.keys < 16 && self.puts != count) {
            return count;
        }
        scale(count, self.live, self.puts)
    }
}

// Round sampled estimates to the nearest row so a small sampling error
// does not turn a single-row lookup into two.
fn scale(count: u64, numerator: u64, denominator: u64) -> u64 {
    let scaled = u128::from(count) * u128::from(numerator) + u128::from(denominator / 2);
    u64::try_from(scaled / u128::from(denominator)).unwrap()
}
