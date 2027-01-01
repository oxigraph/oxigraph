//! Keep the minimum key hash in each of 128 slots. Every version of a
//! winning key survives sampling, regardless of how SSTs are partitioned.

use super::{PredicateMap, read_bytes, read_count, read_hash, scale, write_count};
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

    // The low tag bit signals explicit version data. A single bulk put
    // (latest = puts = 1) needs only its key hash and predicate reference.
    // Reference 0 denotes a graph, 1 an IRI omitted from a partial directory.
    pub(super) fn encode(&self, bytes: &mut Vec<u8>, directory: &PredicateMap<usize>) {
        let start = bytes.len();
        bytes.push(0);
        for entry in self.entries.iter().flatten() {
            bytes[start] += 1;
            bytes.extend(entry.hash.to_be_bytes());
            let reference = entry
                .predicate
                .map_or(0, |p| directory.get(&p).map_or(1, |i| i + 2));
            let explicit = entry.latest != 1 || entry.puts != 1;
            write_count(bytes, ((reference as u64) << 1) | u64::from(explicit));
            if reference == 1
                && let Some(predicate) = entry.predicate
            {
                bytes.extend(predicate.to_be_bytes());
            }
            if explicit {
                write_count(bytes, entry.latest);
                write_count(bytes, entry.puts);
            }
        }
    }

    pub(super) fn merge(
        &mut self,
        input: &mut &[u8],
        predicate_at: impl Fn(usize) -> Option<StrHash>,
    ) -> Option<()> {
        let len = usize::from(*input.split_off_first()?);
        if len > SAMPLE_SIZE {
            return None;
        }
        for _ in 0..len {
            let hash = read_hash(input)?;
            let tag = read_count(input)?;
            let predicate = match usize::try_from(tag >> 1).ok()? {
                0 => None,
                1 => Some(StrHash::from_be_bytes(read_bytes(input)?)),
                index => Some(predicate_at(index - 2)?),
            };
            let (latest, puts) = if tag & 1 == 0 {
                (1, 1)
            } else {
                (read_count(input)?, read_count(input)?)
            };
            if puts == 0 && latest & 1 != 0 {
                return None;
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_references_are_local_to_each_table() {
        let p = StrHash::new("urn:p");
        let q = StrHash::new("urn:q");
        let mut puts = Versions::default();
        puts.add(0, true, 0, Some(p)).unwrap();
        puts.add(1, true, 0, Some(q)).unwrap();
        let mut deletes = Versions::default();
        deletes.add(0, false, 42, Some(p)).unwrap();

        // The first table omits q. The second puts q first in its directory.
        let mut bytes = Vec::new();
        puts.encode(&mut bytes, &[(p, 0)].into_iter().collect());
        deletes.encode(&mut bytes, &[(q, 0), (p, 1)].into_iter().collect());

        let mut merged = Versions::default();
        let mut input = bytes.as_slice();
        merged.merge(&mut input, |i| [p].get(i).copied()).unwrap();
        merged
            .merge(&mut input, |i| [q, p].get(i).copied())
            .unwrap();
        assert!(input.is_empty());
        let corrections = merged.corrections();
        assert_eq!(corrections.predicates[&p].adjust(1), 0);
        assert_eq!(corrections.predicates[&q].adjust(1), 1);
        assert!(
            Versions::default()
                .merge(&mut bytes.as_slice(), |_| None)
                .is_none()
        );
    }
}
