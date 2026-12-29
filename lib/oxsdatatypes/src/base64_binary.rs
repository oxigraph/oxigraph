use std::fmt;
use std::str::FromStr;
use thiserror::Error;

/// [XML Schema `base64Binary` datatype](https://www.w3.org/TR/xmlschema11-2/#base64Binary).
///
/// Uses internally a `Box<[u8]>`. Values are ordered lexicographically by their bytes.
#[derive(Debug, Clone, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Base64Binary {
    value: Box<[u8]>,
}

impl From<Box<[u8]>> for Base64Binary {
    #[inline]
    fn from(value: Box<[u8]>) -> Self {
        Self { value }
    }
}

impl From<Base64Binary> for Box<[u8]> {
    #[inline]
    fn from(binary: Base64Binary) -> Self {
        binary.value
    }
}

impl From<Vec<u8>> for Base64Binary {
    #[inline]
    fn from(value: Vec<u8>) -> Self {
        Self::from(value.into_boxed_slice())
    }
}

impl From<Base64Binary> for Vec<u8> {
    #[inline]
    fn from(binary: Base64Binary) -> Self {
        binary.value.into_vec()
    }
}

impl AsRef<[u8]> for Base64Binary {
    #[inline]
    fn as_ref(&self) -> &[u8] {
        &self.value
    }
}

impl FromStr for Base64Binary {
    type Err = ParseBase64BinaryError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        // The lexical grammar permits single spaces between symbols only.
        if input.ends_with(' ') {
            return Err(ParseBase64BinaryError);
        }
        let mut input = input.as_bytes();
        let mut value = Vec::with_capacity(input.len() / 4 * 3);
        while !input.is_empty() {
            let first = read_base64_digit(&mut input)?;
            let second = read_base64_digit(&mut input)?;
            value.push((first << 2) | (second >> 4));

            if matches!(input, b"==" | b"= =") {
                if second & 0x0F != 0 {
                    return Err(ParseBase64BinaryError);
                }
                break;
            }

            let third = read_base64_digit(&mut input)?;
            value.push((second << 4) | (third >> 2));
            if input == b"=" {
                if third & 0x03 != 0 {
                    return Err(ParseBase64BinaryError);
                }
                break;
            }

            let fourth = read_base64_digit(&mut input)?;
            value.push((third << 6) | fourth);
        }
        Ok(Self::from(value))
    }
}

fn read_base64_digit(input: &mut &[u8]) -> Result<u8, ParseBase64BinaryError> {
    let (&digit, rest) = input.split_first().ok_or(ParseBase64BinaryError)?;
    *input = rest.strip_prefix(b" ").unwrap_or(rest);
    Ok(match digit {
        b'A'..=b'Z' => digit - b'A',
        b'a'..=b'z' => digit - b'a' + 26,
        b'0'..=b'9' => digit - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return Err(ParseBase64BinaryError),
    })
}

impl fmt::Display for Base64Binary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut buffer = [[0; 4]; 32];
        for chunk in self.value.chunks(buffer.len() * 3) {
            let (triples, remainder) = chunk.as_chunks::<3>();
            let encoded = &mut buffer[..chunk.len().div_ceil(3)];
            let (quads, tail) = encoded.split_at_mut(triples.len());
            for (&bytes, output) in triples.iter().zip(quads) {
                *output = encode_base64_quad(bytes);
            }
            if let Some(output) = tail.first_mut() {
                let mut bytes = [0; 3];
                bytes[..remainder.len()].copy_from_slice(remainder);
                *output = encode_base64_quad(bytes);
                output[remainder.len() + 1..].fill(b'=');
            }
            f.write_str(str::from_utf8(encoded.as_flattened()).map_err(|_| fmt::Error)?)?;
        }
        Ok(())
    }
}

fn encode_base64_quad([first, second, third]: [u8; 3]) -> [u8; 4] {
    const BASE64_ALPHABET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    [
        BASE64_ALPHABET[usize::from(first >> 2)],
        BASE64_ALPHABET[usize::from(((first & 0x03) << 4) | (second >> 4))],
        BASE64_ALPHABET[usize::from(((second & 0x0F) << 2) | (third >> 6))],
        BASE64_ALPHABET[usize::from(third & 0x3F)],
    ]
}

/// An error returned when parsing an invalid `xsd:base64Binary` value.
#[derive(Debug, Error)]
#[error("invalid xsd:base64Binary value")]
pub struct ParseBase64BinaryError;

#[cfg(test)]
#[expect(clippy::panic_in_result_fn)]
mod tests {
    use super::*;

    #[test]
    fn base64_binary() -> Result<(), ParseBase64BinaryError> {
        let value: Base64Binary = "+ w = =".parse()?;
        assert_eq!(value.as_ref(), &[0xfb]);
        assert_eq!(Base64Binary::from(value.as_ref().to_vec()), value);
        assert_eq!(value.to_string(), "+w==");
        assert_eq!(value, "+w==".parse()?);
        assert!(Base64Binary::from(vec![0]) < value);
        assert!(value < "+wA=".parse()?);
        assert_eq!(Vec::from(value), [0xfb]);
        for (input, bytes, canonical) in [
            ("", b"".as_slice(), ""),
            ("Y W I =", b"ab", "YWI="),
            ("Z m 9 v", b"foo", "Zm9v"),
            ("Z m 9 v Y g = =", b"foob", "Zm9vYg=="),
            ("Zm9vY m E =", b"fooba", "Zm9vYmE="),
            ("Zm9vY m F y", b"foobar", "Zm9vYmFy"),
            ("//8=", b"\xff\xff", "//8="),
        ] {
            let value: Base64Binary = input.parse()?;
            assert_eq!(value.as_ref(), bytes);
            assert_eq!(value.to_string(), canonical);
        }
        let mut bytes = vec![0; 96];
        bytes.push(0xfb);
        assert_eq!(
            Base64Binary::from(bytes).to_string(),
            format!("{}+w==", "AAAA".repeat(32))
        );
        for invalid in [
            " ",
            " +w==",
            "+w== ",
            "Zm9v ",
            "+  w==",
            "+w=  =",
            "Zm9v  Zm9v",
            "+w\t==",
            "+w\n==",
            "+w\r==",
            "+w\u{a0}==",
            "+w",
            "+w=",
            "+w===",
            "+w==Zm9v",
            "Zm8= Zm9v",
            "+x==",
            "+zB=",
            "-w==",
            "_w==",
        ] {
            assert!(invalid.parse::<Base64Binary>().is_err(), "{invalid:?}");
        }
        Ok(())
    }
}
