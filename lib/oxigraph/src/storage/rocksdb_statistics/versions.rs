//! Keep the minimum key hash in each of 128 slots. Every version of a
//! winning key survives sampling, regardless of how SSTs are partitioned.

use super::{PredicateMap, read_count, read_hash, scale, write_count};
use crate::storage::numeric_encoder::StrHash;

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
    predicate: Option<StrHash>,
    // The low bit records whether the newest version is a put.
    latest: u64,
    puts: u64,
}

impl Versions {
    pub(super) fn add(
        &mut self,
        hash: u64,
        is_put: bool,
        sequence: u64,
        predicate: Option<StrHash>,
    ) -> Option<()> {
        // Bulk SSTs are written at sequence zero. A bulk reinsertion after
        // a transactional delete can be underestimated until compaction.
        let latest = (sequence << 1) | u64::from(is_put);
        self.insert(hash, latest, u64::from(is_put), predicate)
    }

    fn insert(
        &mut self,
        hash: u64,
        latest: u64,
        puts: u64,
        predicate: Option<StrHash>,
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
            predicate,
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
            if let Some(predicate) = entry.predicate {
                let next = u8::try_from(predicates.len() + 1).unwrap();
                let tag = *predicates.entry(predicate).or_insert(next);
                bytes.push(tag);
                if tag == next {
                    bytes.extend(predicate.to_be_bytes());
                }
            } else {
                bytes.push(0);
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
            let tag = *input.split_off_first()?;
            let predicate = if tag == 0 {
                None
            } else {
                let index = usize::from(tag - 1);
                if index == predicates.len() {
                    predicates.push(StrHash::from_be_bytes(
                        input.split_off(..16)?.try_into().ok()?,
                    ));
                }
                Some(*predicates.get(index)?)
            };
            self.insert(hash, latest, puts, predicate)?;
        }
        Some(())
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
            let Some(predicate) = entry.predicate else {
                // Named graphs are already deduplicated by their distinct sketch.
                result.total.record(1, live);
                continue;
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
