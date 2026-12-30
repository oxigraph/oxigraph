//! Keep the minimum key hash in each of 128 slots. Every version of a
//! winning key survives sampling, regardless of how SSTs are partitioned.

use super::{
    ObjectFrequencies, PredicateCounts, PredicateMap, read_count, read_hash, read_predicate,
    write_count,
};
use crate::storage::numeric_encoder::StrHash;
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
    key: SampledKey,
    // The low bit records whether the newest version is a put.
    latest: u64,
    puts: u64,
}

enum SampledKey {
    Graph,
    Triple {
        predicate: StrHash,
        object_hash: u64,
    },
}

impl Versions {
    pub(super) fn add(
        &mut self,
        hash: u64,
        object_hash: u64,
        is_put: bool,
        sequence: u64,
        mut tail: &[u8],
    ) -> Option<()> {
        // Bulk SSTs are written at sequence zero. A bulk reinsertion after
        // a transactional delete can be underestimated until compaction.
        let latest = (sequence << 1) | u64::from(is_put);
        self.insert(hash, latest, u64::from(is_put), || {
            if tail.is_empty() {
                return Some(SampledKey::Graph);
            }
            Some(SampledKey::Triple {
                predicate: read_predicate(&mut tail)?,
                object_hash,
            })
        })
    }

    fn insert(
        &mut self,
        hash: u64,
        latest: u64,
        puts: u64,
        key: impl FnOnce() -> Option<SampledKey>,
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
        *slot = Some(Entry {
            hash,
            key: key()?,
            latest,
            puts,
        });
        Some(())
    }

    // Tag 0 denotes graphs. Other tags index predicates
    // in order of first use. At most SAMPLE_SIZE predicates can occur.
    pub(super) fn encode(&self, bytes: &mut Vec<u8>) {
        let mut predicates = PredicateMap::default();
        for entry in self.entries.iter().flatten() {
            bytes.extend(entry.hash.to_be_bytes());
            write_count(bytes, entry.latest);
            write_count(bytes, entry.puts);
            match &entry.key {
                SampledKey::Graph => bytes.push(0),
                SampledKey::Triple {
                    predicate,
                    object_hash,
                } => {
                    let next = u8::try_from(predicates.len() + 1).unwrap();
                    let tag = *predicates.entry(*predicate).or_insert(next);
                    bytes.push(tag);
                    if tag == next {
                        bytes.extend(predicate.to_be_bytes());
                    }
                    bytes.extend(object_hash.to_be_bytes());
                }
            }
        }
    }

    pub(super) fn merge(&mut self, mut input: &[u8]) -> Option<()> {
        let mut predicates = Vec::new();
        while !input.is_empty() {
            let hash = read_hash(&mut input)?;
            let latest = read_count(&mut input)?;
            let puts = read_count(&mut input)?;
            if puts == 0 && latest & 1 != 0 {
                return None;
            }
            let key = match *input.split_off_first()? {
                0 => SampledKey::Graph,
                tag => {
                    let index = usize::from(tag - 1);
                    if index == predicates.len() {
                        predicates.push(StrHash::from_be_bytes(
                            input.split_off(..16)?.try_into().ok()?,
                        ));
                    }
                    SampledKey::Triple {
                        predicate: *predicates.get(index)?,
                        object_hash: read_hash(&mut input)?,
                    }
                }
            };
            self.insert(hash, latest, puts, || Some(key))?;
        }
        Some(())
    }

    pub(super) fn fill_frequencies(&self, predicates: &mut PredicateMap<PredicateCounts>) {
        if predicates.is_empty() {
            return;
        }
        // Only live keys contribute.
        let mut sample = Vec::with_capacity(SAMPLE_SIZE);
        for entry in self.entries.iter().flatten() {
            if entry.latest & 1 != 0
                && let SampledKey::Triple {
                    predicate,
                    object_hash,
                } = entry.key
            {
                sample.push((predicate.to_be_bytes(), object_hash));
            }
        }
        sample.sort_unstable();
        for group in sample.chunk_by(|a, b| a.0 == b.0) {
            let size = group.len() as u64;
            if size < 16 {
                continue;
            }
            let predicate = StrHash::from_be_bytes(group[0].0);
            let Some(counts) = predicates.get_mut(&predicate) else {
                continue;
            };
            if counts.objects <= 1 || counts.objects >= counts.quads {
                continue;
            }
            let expected = size.div_ceil(counts.objects);
            let runs = || group.chunk_by(|a, b| a.1 == b.1);
            // When one value takes at least half the sample, four hits in
            // the remaining half give stronger evidence of a second heavy hitter.
            let min_hits = if runs().any(|run| run.len() * 2 >= group.len()) {
                4
            } else {
                5
            };
            let mut frequent = FxHashMap::default();
            let mut total_hits = 0;
            for run in runs() {
                let hits = run.len() as u64;
                // Require roughly three standard deviations above uniform.
                if hits < min_hits || hits.saturating_sub(expected).pow(2) < 9 * expected {
                    continue;
                }
                frequent.insert(run[0].1, hits);
                total_hits += hits;
            }
            if !frequent.is_empty() {
                // Reserve one row per other distinct object. If sampling
                // overstates the frequent values, scale them down together
                // so their estimates do not depend on hash order.
                let distinct = counts.objects - frequent.len() as u64;
                let rows = scale(counts.quads, total_hits, size).min(counts.quads - distinct);
                for hits in frequent.values_mut() {
                    *hits = scale(rows, *hits, total_hits).max(1);
                }
                counts.frequencies = Some(Box::new(ObjectFrequencies {
                    frequent,
                    other: scale(counts.quads - rows, 1, distinct),
                }));
            }
        }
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
            let predicate = match &entry.key {
                SampledKey::Graph => {
                    // Named graphs are already deduplicated by their distinct sketch.
                    result.total.record(1, live);
                    continue;
                }
                SampledKey::Triple { predicate, .. } => *predicate,
            };
            result.total.record(entry.puts, live);
            result
                .predicates
                .entry(predicate)
                .or_default()
                .record(entry.puts, live);
        }
        result
    }
}

#[derive(Default)]
pub(super) struct Corrections {
    pub total: Ratio,
    pub predicates: PredicateMap<Ratio>,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secondary_frequent_object_is_independent_of_hash_order() {
        let predicate = StrHash::new("urn:p");
        let estimate = |dominant: Option<u64>, secondary| {
            let mut versions = Versions::default();
            for hash in 0..128 {
                let object_hash = if hash < 4 {
                    secondary
                } else if hash < 124 {
                    dominant.unwrap_or(hash)
                } else {
                    hash
                };
                versions
                    .insert(hash, 1, 1, || {
                        Some(SampledKey::Triple {
                            predicate,
                            object_hash,
                        })
                    })
                    .unwrap();
            }
            let mut predicates = PredicateMap::default();
            predicates.insert(
                predicate,
                PredicateCounts {
                    quads: 8192,
                    subjects: 8192,
                    objects: 521,
                    frequencies: None,
                },
            );
            versions.fill_frequencies(&mut predicates);
            predicates.remove(&predicate).unwrap().frequencies
        };
        // Four observations alone are insufficient without a dominant value.
        assert!(estimate(None, 0).is_none());
        let first = estimate(Some(0), 1).unwrap();
        let second = estimate(Some(1), 0).unwrap();
        assert_eq!(first.frequent[&0], second.frequent[&1]);
        assert_eq!(first.frequent[&1], second.frequent[&0]);
        assert!(first.frequent[&0] > 7000);
        assert!((200..=300).contains(&first.frequent[&1]));
        assert_eq!(first.other, 1);
    }
}
