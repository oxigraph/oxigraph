use std::fmt;
use std::str::FromStr;
use thiserror::Error;

/// [XML Schema `hexBinary` datatype](https://www.w3.org/TR/xmlschema11-2/#hexBinary).
///
/// Uses internally a `Box<[u8]>`. Values are ordered lexicographically by their bytes.
#[derive(Debug, Clone, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct HexBinary {
    value: Box<[u8]>,
}

impl From<Box<[u8]>> for HexBinary {
    #[inline]
    fn from(value: Box<[u8]>) -> Self {
        Self { value }
    }
}

impl From<HexBinary> for Box<[u8]> {
    #[inline]
    fn from(binary: HexBinary) -> Self {
        binary.value
    }
}

impl From<Vec<u8>> for HexBinary {
    #[inline]
    fn from(value: Vec<u8>) -> Self {
        Self::from(value.into_boxed_slice())
    }
}

impl From<HexBinary> for Vec<u8> {
    #[inline]
    fn from(binary: HexBinary) -> Self {
        binary.value.into_vec()
    }
}

impl AsRef<[u8]> for HexBinary {
    #[inline]
    fn as_ref(&self) -> &[u8] {
        &self.value
    }
}

impl FromStr for HexBinary {
    type Err = ParseHexBinaryError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let (pairs, remainder) = input.as_bytes().as_chunks::<2>();
        if !remainder.is_empty() {
            return Err(ParseHexBinaryError);
        }
        let mut value = Vec::with_capacity(pairs.len());
        for &[high, low] in pairs {
            value.push((decode_hex_digit(high)? << 4) | decode_hex_digit(low)?);
        }
        Ok(Self::from(value))
    }
}

fn decode_hex_digit(digit: u8) -> Result<u8, ParseHexBinaryError> {
    Ok(match digit {
        b'0'..=b'9' => digit - b'0',
        b'A'..=b'F' => digit - b'A' + 10,
        b'a'..=b'f' => digit - b'a' + 10,
        _ => return Err(ParseHexBinaryError),
    })
}

impl fmt::Display for HexBinary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const HEX_ALPHABET: &[u8; 16] = b"0123456789ABCDEF";

        let mut buffer = [0; 128];
        for chunk in self.value.chunks(buffer.len() / 2) {
            let encoded = &mut buffer[..chunk.len() * 2];
            let (pairs, _) = encoded.as_chunks_mut::<2>();
            for (&byte, pair) in chunk.iter().zip(pairs) {
                *pair = [
                    HEX_ALPHABET[usize::from(byte >> 4)],
                    HEX_ALPHABET[usize::from(byte & 0x0F)],
                ];
            }
            f.write_str(str::from_utf8(encoded).map_err(|_| fmt::Error)?)?;
        }
        Ok(())
    }
}

/// An error returned when parsing an invalid `xsd:hexBinary` value.
#[derive(Debug, Error)]
#[error("invalid xsd:hexBinary value")]
pub struct ParseHexBinaryError;

#[cfg(test)]
#[expect(clippy::panic_in_result_fn)]
mod tests {
    use super::*;

    #[test]
    fn hex_binary() -> Result<(), ParseHexBinaryError> {
        let value: HexBinary = "0aFf".parse()?;
        assert_eq!(value.as_ref(), &[0x0a, 0xff]);
        assert_eq!(HexBinary::from(value.as_ref().to_vec()), value);
        assert_eq!(value.to_string(), "0AFF");
        assert_eq!(HexBinary::from(vec![0xab; 65]).to_string(), "AB".repeat(65));
        assert_eq!(value, "0AFF".parse()?);
        assert!(HexBinary::from(vec![0x0a]) < value);
        assert!(value < "0B".parse()?);
        assert_eq!(Vec::from(value), [0x0a, 0xff]);
        assert_eq!("".parse::<HexBinary>()?, HexBinary::default());
        for invalid in [
            "A",
            "00F",
            "AG",
            "0x12",
            " 00",
            "00 ",
            "0 0",
            "  ",
            "\t00",
            "00\n",
            "00\r00",
            "\u{e9}0",
            "\u{a0}00",
            "\u{ff10}\u{ff11}",
        ] {
            assert!(invalid.parse::<HexBinary>().is_err(), "{invalid:?}");
        }
        Ok(())
    }
}
