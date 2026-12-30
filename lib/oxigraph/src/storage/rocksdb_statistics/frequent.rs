//! Per-predicate Misra-Gries counters. Keep residual counts, not a sample
//! of keys, so a rare predicate can still have a well-observed hot object.

use super::{Distinct, ObjectFrequencies, read_count, read_hash, scale, write_count};
use rustc_hash::FxHashMap;

const CAPACITY: usize = 32;

#[derive(Default)]
struct Counters(Vec<(u64, u64)>);

impl Counters {
    // Weighted updates also merge the residual counters from another SST.
    fn add(&mut self, hash: u64, mut weight: u64) {
        if let Some((_, count)) = self.0.iter_mut().find(|(key, _)| *key == hash) {
            *count += weight;
            return;
        }
        if self.0.len() == CAPACITY {
            let decrement = if weight == 1 {
                1
            } else {
                self.0.iter().map(|(_, n)| *n).min().unwrap().min(weight)
            };
            self.0.retain_mut(|(_, count)| {
                *count -= decrement;
                *count != 0
            });
            weight -= decrement;
        }
        if weight != 0 {
            self.0.push((hash, weight));
        }
    }

    fn encode(&self, bytes: &mut Vec<u8>) {
        bytes.push(u8::try_from(self.0.len()).unwrap());
        for (hash, count) in &self.0 {
            bytes.extend(hash.to_be_bytes());
            write_count(bytes, *count);
        }
    }

    fn merge(
        &mut self,
        input: &mut &[u8],
        mut limit: u64,
        mut visit: impl FnMut(u64),
    ) -> Option<u64> {
        let len = *input.split_off_first()?;
        if usize::from(len) > CAPACITY {
            return None;
        }
        for _ in 0..len {
            let hash = read_hash(input)?;
            let count = read_count(input)?;
            limit = limit.checked_sub(count)?;
            visit(hash);
            self.add(hash, count);
        }
        Some(limit)
    }
}

#[derive(Default)]
pub(super) struct ObjectStatistics {
    distinct: Distinct,
    puts: Counters,
    deletes: Counters,
    deleted: u64,
}

impl ObjectStatistics {
    pub(super) fn add(&mut self, hash: u64, is_put: bool) {
        if is_put {
            self.distinct.insert(hash);
            self.puts.add(hash, 1);
        } else {
            self.deletes.add(hash, 1);
            self.deleted += 1;
        }
    }

    pub(super) fn encode(&self, bytes: &mut Vec<u8>, puts: u64) {
        self.puts.encode(bytes);
        // Until the first reduction these counters already contain the
        // complete set of object hashes. Avoid storing that set twice.
        if self.puts.0.iter().map(|(_, n)| *n).sum::<u64>() != puts {
            self.distinct.encode(bytes);
        }
        write_count(bytes, self.deleted);
        if self.deleted != 0 {
            self.deletes.encode(bytes);
        }
    }

    pub(super) fn merge(&mut self, input: &mut &[u8], puts: u64) -> Option<()> {
        if self
            .puts
            .merge(input, puts, |hash| self.distinct.insert(hash))?
            != 0
        {
            self.distinct.merge(input)?;
        }
        let deleted = read_count(input)?;
        self.deleted = self.deleted.checked_add(deleted)?;
        if deleted != 0 {
            self.deletes.merge(input, deleted, |_| {})?;
        }
        Some(())
    }

    pub(super) fn into_counts(self, puts: u64, live: u64) -> (u64, Option<Box<ObjectFrequencies>>) {
        let objects = self.distinct.count().min(live);
        (objects, self.estimate(puts, live, objects))
    }

    fn estimate(self, puts: u64, live: u64, objects: u64) -> Option<Box<ObjectFrequencies>> {
        if objects <= 1 || objects >= live {
            return None;
        }
        // The row estimate already discounts duplicate puts and deletes.
        // Distribute duplicates proportionally, then charge observed deletes
        // to their objects. An absent-key delete cannot remove an extra row.
        let removed = self.deleted.min(puts - live);
        let mut frequent = FxHashMap::default();
        let mut total = 0_u64;
        let average = live.div_ceil(objects);
        for (hash, count) in self.puts.0 {
            let mut rows = scale(live + removed, count, puts);
            if removed != 0
                && let Some((_, n)) = self.deletes.0.iter().find(|(key, _)| *key == hash)
            {
                rows = rows.saturating_sub(scale(removed, *n, self.deleted));
            }
            if rows > average {
                frequent.insert(hash, rows);
                total = total.checked_add(rows)?;
            }
        }
        if frequent.is_empty() || frequent.len() as u64 >= objects {
            return None;
        }
        let distinct = objects - frequent.len() as u64;
        let rows = total.min(live - distinct);
        if rows < total {
            for count in frequent.values_mut() {
                *count = scale(rows, *count, total).max(1);
            }
        }
        Some(Box::new(ObjectFrequencies {
            frequent,
            other: scale(live - rows, 1, distinct),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frequent_objects_survive_counter_reductions() {
        let mut counters = ObjectStatistics::default();
        for hash in 0..8192 {
            counters.add(
                if hash < 7168 {
                    0
                } else if hash < 7680 {
                    1
                } else {
                    hash
                },
                true,
            );
        }
        let frequencies = counters.estimate(8192, 8192, 514).unwrap();
        assert_eq!(frequencies.frequent.len(), 2);
        assert!(frequencies.frequent[&0] > 7000);
        assert!(frequencies.frequent[&1] > 450);
        assert_eq!(frequencies.other, 1);
    }

    #[test]
    fn uniform_objects_use_the_predicate_average() {
        for objects in [8, 32, 128, 512] {
            let mut counters = ObjectStatistics::default();
            for i in 0..8192 {
                counters.add(i % objects, true);
            }
            assert!(counters.estimate(8192, 8192, objects).is_none());
        }
    }
}
