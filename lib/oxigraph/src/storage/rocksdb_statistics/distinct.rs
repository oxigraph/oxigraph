//! Mergeable distinct counts. Small sets of hashes are cheaper to store verbatim
//! and keep low cardinalities stable, even when a value occurs in several SSTs.

use crate::storage::numeric_encoder::StrHash;
use siphasher::sip::SipHasher13;
use std::hash::Hasher;

const BITS: u32 = 9;
const REGISTERS: usize = 1 << BITS;
const SMALL_LIMIT: usize = 32;
const DENSE: u8 = 255;

pub(super) enum Distinct {
    Small(Vec<u64>),
    HyperLogLog(Box<[u8; REGISTERS]>),
}

impl Default for Distinct {
    fn default() -> Self {
        Self::Small(Vec::new())
    }
}

impl Distinct {
    // Named nodes already store a 128-bit hash of the IRI.
    pub(super) fn iri_hash(id: StrHash) -> u64 {
        u64::from_be_bytes(*id.to_be_bytes().first_chunk().unwrap())
    }

    // Hash the on-disk bytes with fixed keys. Rust's Hash is not stable across builds.
    pub(super) fn hash(term: &[u8]) -> u64 {
        let mut input = term;
        if let Some(id) = super::read_named_node(&mut input) {
            return Self::iri_hash(id);
        }
        let mut hasher = SipHasher13::new();
        hasher.write(term);
        hasher.finish()
    }

    pub(super) fn insert(&mut self, hash: u64) {
        if let Self::Small(values) = self {
            if values.contains(&hash) {
                return;
            }
            if values.len() < SMALL_LIMIT {
                values.push(hash);
                return;
            }
        }
        Self::record(self.registers(), hash);
    }

    fn registers(&mut self) -> &mut [u8; REGISTERS] {
        if let Self::Small(values) = self {
            let mut registers = Box::new([0; REGISTERS]);
            for &value in values.iter() {
                Self::record(&mut registers, value);
            }
            *self = Self::HyperLogLog(registers);
        }
        let Self::HyperLogLog(registers) = self else {
            unreachable!()
        };
        registers
    }

    fn record(registers: &mut [u8; REGISTERS], hash: u64) {
        let index = (hash >> (64 - BITS)) as usize;
        let rank = (hash << BITS).leading_zeros().min(64 - BITS) + 1;
        registers[index] = registers[index].max(u8::try_from(rank).unwrap());
    }

    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_sign_loss,
        clippy::cast_possible_truncation
    )]
    pub(super) fn count(&self) -> u64 {
        let registers = match self {
            Self::Small(values) => return values.len() as u64,
            Self::HyperLogLog(registers) => registers.as_slice(),
        };
        // HyperLogLog with linear counting for the small range.
        let m = REGISTERS as f64;
        let mut zeroes = 0_u32;
        let mut sum = 0.;
        for &rank in registers {
            zeroes += u32::from(rank == 0);
            sum += 2_f64.powi(-i32::from(rank));
        }
        let estimate = (0.7213 / (1. + 1.079 / m)) * m * m / sum;
        if estimate <= 2.5 * m && zeroes > 0 {
            (m * (m / f64::from(zeroes)).ln()).round() as u64
        } else {
            estimate.round() as u64
        }
    }

    pub(super) fn encode(&self, bytes: &mut Vec<u8>) {
        match self {
            Self::Small(values) => {
                bytes.push(u8::try_from(values.len()).unwrap());
                for hash in values {
                    bytes.extend(hash.to_be_bytes());
                }
            }
            Self::HyperLogLog(registers) => {
                bytes.push(DENSE);
                // Pack two ranks per byte. Keep large ranks verbatim after
                // the packed array so merging never loses precision.
                for &[a, b] in registers.as_chunks::<2>().0 {
                    bytes.push((a.min(15) << 4) | b.min(15));
                }
                bytes.extend(registers.iter().copied().filter(|&rank| rank >= 15));
            }
        }
    }

    pub(super) fn merge(&mut self, input: &mut &[u8]) -> Option<()> {
        let size = *input.split_off_first()?;
        if size == DENSE {
            let packed = input.split_off(..REGISTERS / 2)?;
            let ranks = packed.iter().flat_map(|byte| [byte >> 4, byte & 15]);
            for (register, mut rank) in self.registers().iter_mut().zip(ranks) {
                if rank == 15 {
                    rank = *input.split_off_first()?;
                    if !(15..=65 - BITS).contains(&u32::from(rank)) {
                        return None;
                    }
                }
                *register = (*register).max(rank);
            }
        } else if usize::from(size) <= SMALL_LIMIT {
            for _ in 0..size {
                self.insert(super::read_hash(input)?);
            }
        } else {
            return None;
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_ranks_round_trip() {
        let mut registers = Box::new([0; REGISTERS]);
        registers[..6].copy_from_slice(&[0, 14, 15, 16, 56, 1]);
        let mut bytes = Vec::new();
        Distinct::HyperLogLog(registers.clone()).encode(&mut bytes);
        assert_eq!(bytes.len(), 1 + REGISTERS / 2 + 3);
        let mut input = bytes.as_slice();
        let mut merged = Distinct::default();
        merged.merge(&mut input).unwrap();
        assert!(input.is_empty());
        assert!(matches!(merged, Distinct::HyperLogLog(values) if values == registers));
        bytes.pop();
        assert!(Distinct::default().merge(&mut bytes.as_slice()).is_none());
        bytes.push(57);
        assert!(Distinct::default().merge(&mut bytes.as_slice()).is_none());
    }

    #[test]
    fn overlapping_tables() {
        let mut all = Distinct::default();
        let mut merged = Distinct::default();
        for values in [0_u64..20, 10..30, 20..5_000, 3_000..10_000, 0..12] {
            let mut table = Distinct::default();
            for value in values {
                let hash = Distinct::hash(&value.to_be_bytes());
                table.insert(hash);
                all.insert(hash);
            }
            let mut bytes = Vec::new();
            table.encode(&mut bytes);
            assert!(merged.merge(&mut bytes.as_slice()).is_some());
            assert_eq!(merged.count(), all.count());
        }
        assert!((9_000..=11_000).contains(&merged.count()));
    }
}
