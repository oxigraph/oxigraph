use crate::{Boolean, Double, Float, Integer, TooLargeForIntegerError};
use std::str::FromStr;
use std::{fmt, str};

const DECIMAL_PART_DIGITS: u32 = 18;
const DECIMAL_PART_POW: i128 = 1_000_000_000_000_000_000;

/// [XML Schema `decimal` datatype](https://www.w3.org/TR/xmlschema11-2/#decimal)
///
/// It stores the decimal in a fix point encoding allowing nearly 18 digits before and 18 digits after ".".
///
/// It stores the value in a [`i128`] integer after multiplying it by 10¹⁸.
#[derive(Eq, PartialEq, Ord, PartialOrd, Debug, Clone, Copy, Hash, Default)]
#[repr(Rust, packed(8))]
pub struct Decimal {
    value: i128, // value * 10^18
}

impl Decimal {
    pub const MAX: Self = Self { value: i128::MAX };
    pub const MIN: Self = Self { value: i128::MIN };
    #[cfg(test)]
    pub const STEP: Self = Self { value: 1 };

    /// Constructs the decimal i / 10^n
    #[inline]
    pub const fn new(i: i128, n: u32) -> Result<Self, TooLargeForDecimalError> {
        let Some(shift) = DECIMAL_PART_DIGITS.checked_sub(n) else {
            return Err(TooLargeForDecimalError);
        };
        let Some(value) = i.checked_mul(10_i128.pow(shift)) else {
            return Err(TooLargeForDecimalError);
        };
        Ok(Self { value })
    }

    pub(crate) const fn new_from_i128_unchecked(value: i128) -> Self {
        Self {
            value: value * DECIMAL_PART_POW,
        }
    }

    #[inline]
    #[must_use]
    pub fn from_be_bytes(bytes: [u8; 16]) -> Self {
        Self {
            value: i128::from_be_bytes(bytes),
        }
    }

    #[inline]
    #[must_use]
    pub fn to_be_bytes(self) -> [u8; 16] {
        self.value.to_be_bytes()
    }

    /// [op:numeric-add](https://www.w3.org/TR/xpath-functions-31/#func-numeric-add)
    ///
    /// Returns `None` in case of overflow ([FOAR0002](https://www.w3.org/TR/xpath-functions-31/#ERRFOAR0002)).
    #[inline]
    #[must_use]
    pub fn checked_add(self, rhs: impl Into<Self>) -> Option<Self> {
        Some(Self {
            value: self.value.checked_add(rhs.into().value)?,
        })
    }

    /// [op:numeric-subtract](https://www.w3.org/TR/xpath-functions-31/#func-numeric-subtract)
    ///
    /// Returns `None` in case of overflow ([FOAR0002](https://www.w3.org/TR/xpath-functions-31/#ERRFOAR0002)).
    #[inline]
    #[must_use]
    pub fn checked_sub(self, rhs: impl Into<Self>) -> Option<Self> {
        Some(Self {
            value: self.value.checked_sub(rhs.into().value)?,
        })
    }

    /// [op:numeric-multiply](https://www.w3.org/TR/xpath-functions-31/#func-numeric-multiply)
    ///
    /// The result is truncated toward zero to 18 fractional digits.
    ///
    /// Returns `None` in case of overflow ([FOAR0002](https://www.w3.org/TR/xpath-functions-31/#ERRFOAR0002)).
    #[inline]
    #[must_use]
    pub fn checked_mul(self, rhs: impl Into<Self>) -> Option<Self> {
        let left = self.value;
        let right = rhs.into().value;
        if let Some(product) = left.checked_mul(right) {
            return Some(Self {
                value: product / DECIMAL_PART_POW,
            });
        }
        // The raw product does not fit in an i128, we compute it on 256 bits
        let (high, low) = widening_mul(left.unsigned_abs(), right.unsigned_abs());
        let value = signed_from_abs(
            div_by_decimal_part_pow(high, low)?,
            (left < 0) != (right < 0),
        )?;
        Some(Self { value })
    }

    /// [op:numeric-divide](https://www.w3.org/TR/xpath-functions-31/#func-numeric-divide)
    ///
    /// The result is truncated toward zero to 18 fractional digits.
    ///
    /// Returns `None` in case of division by 0 ([FOAR0001](https://www.w3.org/TR/xpath-functions-31/#ERRFOAR0001)) or overflow ([FOAR0002](https://www.w3.org/TR/xpath-functions-31/#ERRFOAR0002)).
    #[inline]
    #[must_use]
    pub fn checked_div(self, rhs: impl Into<Self>) -> Option<Self> {
        let left = self.value;
        let right = rhs.into().value;
        if right == 0 {
            return None;
        }
        if let Some(scaled) = left.checked_mul(DECIMAL_PART_POW) {
            return Some(Self {
                value: scaled.checked_div(right)?,
            });
        }
        // The scaled dividend does not fit in an i128, we compute it on 256 bits
        let (high, low) = widening_mul(left.unsigned_abs(), DECIMAL_PART_POW as u128);
        let value = signed_from_abs(
            div_wide(high, low, right.unsigned_abs())?,
            (left < 0) != (right < 0),
        )?;
        Some(Self { value })
    }

    /// [op:numeric-mod](https://www.w3.org/TR/xpath-functions-31/#func-numeric-mod)
    ///
    /// Returns `None` in case of division by 0 ([FOAR0001](https://www.w3.org/TR/xpath-functions-31/#ERRFOAR0001)) or overflow ([FOAR0002](https://www.w3.org/TR/xpath-functions-31/#ERRFOAR0002)).
    #[inline]
    #[must_use]
    pub fn checked_rem(self, rhs: impl Into<Self>) -> Option<Self> {
        Some(Self {
            value: self.value.checked_rem(rhs.into().value)?,
        })
    }

    /// Euclidean remainder
    ///
    /// Returns `None` in case of division by 0 ([FOAR0001](https://www.w3.org/TR/xpath-functions-31/#ERRFOAR0001)) or overflow ([FOAR0002](https://www.w3.org/TR/xpath-functions-31/#ERRFOAR0002)).
    #[inline]
    #[must_use]
    pub fn checked_rem_euclid(self, rhs: impl Into<Self>) -> Option<Self> {
        Some(Self {
            value: self.value.checked_rem_euclid(rhs.into().value)?,
        })
    }

    /// [op:numeric-unary-minus](https://www.w3.org/TR/xpath-functions-31/#func-numeric-unary-minus)
    ///
    /// Returns `None` in case of overflow ([FOAR0002](https://www.w3.org/TR/xpath-functions-31/#ERRFOAR0002)).
    #[inline]
    #[must_use]
    pub fn checked_neg(self) -> Option<Self> {
        Some(Self {
            value: self.value.checked_neg()?,
        })
    }

    /// [fn:abs](https://www.w3.org/TR/xpath-functions-31/#func-abs)
    ///
    /// Returns `None` in case of overflow ([FOAR0002](https://www.w3.org/TR/xpath-functions-31/#ERRFOAR0002)).
    #[inline]
    #[must_use]
    pub fn checked_abs(self) -> Option<Self> {
        Some(Self {
            value: self.value.checked_abs()?,
        })
    }

    /// [fn:round](https://www.w3.org/TR/xpath-functions-31/#func-round)
    ///
    /// Returns `None` in case of overflow ([FOAR0002](https://www.w3.org/TR/xpath-functions-31/#ERRFOAR0002)).
    #[inline]
    #[must_use]
    pub fn checked_round(self) -> Option<Self> {
        let integer_part = self.value / DECIMAL_PART_POW;
        let fractional_part = self.value % DECIMAL_PART_POW;
        let half = DECIMAL_PART_POW / 2;
        Some(Self {
            value: if fractional_part >= half {
                integer_part + 1
            } else if fractional_part < -half {
                integer_part - 1
            } else {
                integer_part
            }
            .checked_mul(DECIMAL_PART_POW)?,
        })
    }

    /// [fn:ceiling](https://www.w3.org/TR/xpath-functions-31/#func-ceiling)
    ///
    /// Returns `None` in case of overflow ([FOAR0002](https://www.w3.org/TR/xpath-functions-31/#ERRFOAR0002)).
    #[inline]
    #[must_use]
    pub fn checked_ceil(self) -> Option<Self> {
        Some(Self {
            value: if self.value > 0 && self.value % DECIMAL_PART_POW != 0 {
                self.value / DECIMAL_PART_POW + 1
            } else {
                self.value / DECIMAL_PART_POW
            }
            .checked_mul(DECIMAL_PART_POW)?,
        })
    }

    /// [fn:floor](https://www.w3.org/TR/xpath-functions-31/#func-floor)
    ///
    /// Returns `None` in case of overflow ([FOAR0002](https://www.w3.org/TR/xpath-functions-31/#ERRFOAR0002)).
    #[inline]
    #[must_use]
    pub fn checked_floor(self) -> Option<Self> {
        Some(Self {
            value: if self.value >= 0 || self.value % DECIMAL_PART_POW == 0 {
                self.value / DECIMAL_PART_POW
            } else {
                self.value / DECIMAL_PART_POW - 1
            }
            .checked_mul(DECIMAL_PART_POW)?,
        })
    }

    #[inline]
    #[must_use]
    pub const fn is_negative(self) -> bool {
        self.value < 0
    }

    #[inline]
    #[must_use]
    pub const fn is_positive(self) -> bool {
        self.value > 0
    }

    /// Checks if the two values are [identical](https://www.w3.org/TR/xmlschema11-2/#identity).
    #[inline]
    #[must_use]
    pub fn is_identical_with(self, other: Self) -> bool {
        self == other
    }

    #[inline]
    #[must_use]
    pub(super) const fn as_i128(self) -> i128 {
        self.value / DECIMAL_PART_POW
    }

    #[inline]
    #[must_use]
    pub(super) const fn as_i128_floor(self) -> i128 {
        self.value.div_euclid(DECIMAL_PART_POW)
    }
}

impl From<bool> for Decimal {
    #[inline]
    fn from(value: bool) -> Self {
        Self {
            value: i128::from(value) * DECIMAL_PART_POW,
        }
    }
}

impl From<i8> for Decimal {
    #[inline]
    fn from(value: i8) -> Self {
        Self {
            value: i128::from(value) * DECIMAL_PART_POW,
        }
    }
}

impl From<i16> for Decimal {
    #[inline]
    fn from(value: i16) -> Self {
        Self {
            value: i128::from(value) * DECIMAL_PART_POW,
        }
    }
}

impl From<i32> for Decimal {
    #[inline]
    fn from(value: i32) -> Self {
        Self {
            value: i128::from(value) * DECIMAL_PART_POW,
        }
    }
}

impl From<i64> for Decimal {
    #[inline]
    fn from(value: i64) -> Self {
        Self {
            value: i128::from(value) * DECIMAL_PART_POW,
        }
    }
}

impl From<u8> for Decimal {
    #[inline]
    fn from(value: u8) -> Self {
        Self {
            value: i128::from(value) * DECIMAL_PART_POW,
        }
    }
}

impl From<u16> for Decimal {
    #[inline]
    fn from(value: u16) -> Self {
        Self {
            value: i128::from(value) * DECIMAL_PART_POW,
        }
    }
}

impl From<u32> for Decimal {
    #[inline]
    fn from(value: u32) -> Self {
        Self {
            value: i128::from(value) * DECIMAL_PART_POW,
        }
    }
}

impl From<u64> for Decimal {
    #[inline]
    fn from(value: u64) -> Self {
        Self {
            value: i128::from(value) * DECIMAL_PART_POW,
        }
    }
}

impl From<Integer> for Decimal {
    #[inline]
    fn from(value: Integer) -> Self {
        i64::from(value).into()
    }
}

impl TryFrom<i128> for Decimal {
    type Error = TooLargeForDecimalError;

    #[inline]
    fn try_from(value: i128) -> Result<Self, Self::Error> {
        Ok(Self {
            value: value
                .checked_mul(DECIMAL_PART_POW)
                .ok_or(TooLargeForDecimalError)?,
        })
    }
}

impl TryFrom<u128> for Decimal {
    type Error = TooLargeForDecimalError;

    #[inline]
    fn try_from(value: u128) -> Result<Self, Self::Error> {
        Ok(Self {
            value: i128::try_from(value)
                .map_err(|_| TooLargeForDecimalError)?
                .checked_mul(DECIMAL_PART_POW)
                .ok_or(TooLargeForDecimalError)?,
        })
    }
}

impl From<Boolean> for Decimal {
    #[inline]
    fn from(value: Boolean) -> Self {
        bool::from(value).into()
    }
}

impl TryFrom<Float> for Decimal {
    type Error = TooLargeForDecimalError;

    #[inline]
    fn try_from(value: Float) -> Result<Self, Self::Error> {
        Double::from(value).try_into()
    }
}

impl TryFrom<Double> for Decimal {
    type Error = TooLargeForDecimalError;

    #[inline]
    fn try_from(value: Double) -> Result<Self, Self::Error> {
        let value = f64::from(value);
        if !value.is_finite() {
            return Err(TooLargeForDecimalError);
        }
        if !value.is_normal() {
            // Zeros and subnormals all round to zero at this scale.
            return Ok(Self::default());
        }

        // Scale the IEEE 754 significand exactly before applying the binary exponent.
        let bits = value.to_bits();
        let significand = (bits & ((1 << 52) - 1)) | (1 << 52);
        let exponent =
            i32::try_from((bits >> 52) & 0x7ff).map_err(|_| TooLargeForDecimalError)? - 1023 - 52;
        let scaled = i128::from(significand) * DECIMAL_PART_POW;
        let sign = if value.is_sign_negative() { -1 } else { 1 };
        let value = match exponent {
            ..=-1 => {
                // Shifts of 127 or more all round to zero at this scale.
                let shift = (-exponent).min(127);
                // Adding half a unit minus one rounds to nearest with ties toward zero.
                let half = 1_i128 << (shift - 1);
                sign * ((scaled + half - 1) >> shift)
            }
            0..=126 => (sign * scaled)
                .checked_mul(1_i128 << exponent)
                .ok_or(TooLargeForDecimalError)?,
            127.. => return Err(TooLargeForDecimalError),
        };
        Ok(Self { value })
    }
}

impl From<Decimal> for Float {
    #[inline]
    fn from(value: Decimal) -> Self {
        Double::from(value).into()
    }
}

impl From<Decimal> for Double {
    #[inline]
    #[expect(clippy::cast_precision_loss)]
    fn from(value: Decimal) -> Self {
        let mut value = value.value;
        let mut shift = DECIMAL_PART_POW;

        // Hack to improve precision
        if value != 0 {
            while shift != 1 && value % 10 == 0 {
                value /= 10;
                shift /= 10;
            }
        }

        ((value as f64) / (shift as f64)).into()
    }
}

impl TryFrom<Decimal> for Integer {
    type Error = TooLargeForIntegerError;

    #[inline]
    fn try_from(value: Decimal) -> Result<Self, Self::Error> {
        Ok(i64::try_from(
            value
                .value
                .checked_div(DECIMAL_PART_POW)
                .ok_or(TooLargeForIntegerError)?,
        )
        .map_err(|_| TooLargeForIntegerError)?
        .into())
    }
}

impl FromStr for Decimal {
    type Err = ParseDecimalError;

    /// Parses decimals lexical mapping
    fn from_str(input: &str) -> Result<Self, Self::Err> {
        // (\+|-)?([0-9]+(\.[0-9]*)?|\.[0-9]+)
        let input = input.as_bytes();
        if input.is_empty() {
            return Err(PARSE_UNEXPECTED_END);
        }

        let (sign, mut input) = match input.first() {
            Some(b'+') => (1_i128, &input[1..]),
            Some(b'-') => (-1_i128, &input[1..]),
            _ => (1, input),
        };

        let mut value = 0_i128;
        let with_before_dot = input.first().is_some_and(u8::is_ascii_digit);
        while let Some(c) = input.first() {
            if c.is_ascii_digit() {
                value = value
                    .checked_mul(10)
                    .ok_or(PARSE_OVERFLOW)?
                    .checked_add(sign * i128::from(*c - b'0'))
                    .ok_or(PARSE_OVERFLOW)?;
                input = &input[1..];
            } else {
                break;
            }
        }

        let mut exp = DECIMAL_PART_POW;
        if let Some(c) = input.first() {
            if *c != b'.' {
                return Err(PARSE_UNEXPECTED_CHAR);
            }
            input = &input[1..];
            if input.is_empty() && !with_before_dot {
                // We only have a dot
                return Err(PARSE_UNEXPECTED_END);
            }
            while input.last() == Some(&b'0') {
                // Hack to avoid underflows
                input = &input[..input.len() - 1];
            }
            while let Some(c) = input.first() {
                if c.is_ascii_digit() {
                    exp /= 10;
                    value = value
                        .checked_mul(10)
                        .ok_or(PARSE_OVERFLOW)?
                        .checked_add(sign * i128::from(*c - b'0'))
                        .ok_or(PARSE_OVERFLOW)?;
                    input = &input[1..];
                } else {
                    return Err(PARSE_UNEXPECTED_CHAR);
                }
            }
            if exp == 0 {
                // Underflow
                return Err(PARSE_UNDERFLOW);
            }
        } else if !with_before_dot {
            // It's empty
            return Err(PARSE_UNEXPECTED_END);
        }

        Ok(Self {
            value: value.checked_mul(exp).ok_or(PARSE_OVERFLOW)?,
        })
    }
}

impl fmt::Display for Decimal {
    /// Formats the decimal following its canonical representation.
    #[expect(clippy::cast_possible_truncation)]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.value == 0 {
            return f.pad_integral(true, "", "0");
        }

        let mut value = self.value;
        let mut digits = [b'0'; 40];
        let mut i = 0;
        while value != 0 {
            digits[i] = b'0' + ((value % 10).unsigned_abs() as u8);
            value /= 10;
            i += 1;
        }

        let last_non_zero = i - 1;
        let first_non_zero = digits.iter().position(|v| *v != b'0').unwrap_or(40);

        let decimal_part_digits = usize::try_from(DECIMAL_PART_DIGITS).map_err(|_| fmt::Error)?;
        let mut output = [0; 40];
        let mut output_len = 0;
        if last_non_zero >= decimal_part_digits {
            for c in digits[decimal_part_digits..=last_non_zero].iter().rev() {
                output[output_len] = *c;
                output_len += 1;
            }
        } else {
            output[output_len] = b'0';
            output_len += 1;
        }
        if decimal_part_digits > first_non_zero {
            output[output_len] = b'.';
            output_len += 1;
            let start = if let Some(precision) = f.precision() {
                if decimal_part_digits - first_non_zero > precision {
                    decimal_part_digits - precision
                } else {
                    first_non_zero
                }
            } else {
                first_non_zero
            };
            for c in digits[start..decimal_part_digits].iter().rev() {
                output[output_len] = *c;
                output_len += 1;
            }
        }

        f.pad_integral(
            !self.value.is_negative(),
            "",
            str::from_utf8(&output[..output_len]).map_err(|_| fmt::Error)?,
        )
    }
}

/// An error when parsing a [`Decimal`].
#[derive(Debug, thiserror::Error)]
#[error(transparent)]
pub struct ParseDecimalError(#[from] DecimalParseErrorKind);

#[derive(Debug, Clone, thiserror::Error)]
enum DecimalParseErrorKind {
    #[error("Value overflow")]
    Overflow,
    #[error("Value underflow")]
    Underflow,
    #[error("Unexpected character")]
    UnexpectedChar,
    #[error("Unexpected end of string")]
    UnexpectedEnd,
}

const PARSE_OVERFLOW: ParseDecimalError = ParseDecimalError(DecimalParseErrorKind::Overflow);
const PARSE_UNDERFLOW: ParseDecimalError = ParseDecimalError(DecimalParseErrorKind::Underflow);
const PARSE_UNEXPECTED_CHAR: ParseDecimalError =
    ParseDecimalError(DecimalParseErrorKind::UnexpectedChar);
const PARSE_UNEXPECTED_END: ParseDecimalError =
    ParseDecimalError(DecimalParseErrorKind::UnexpectedEnd);

impl From<TooLargeForDecimalError> for ParseDecimalError {
    fn from(_: TooLargeForDecimalError) -> Self {
        Self(DecimalParseErrorKind::Overflow)
    }
}

/// The input is too large to fit into a [`Decimal`].
///
/// Matches XPath [`FOCA0001` error](https://www.w3.org/TR/xpath-functions-31/#ERRFOCA0001).
#[derive(Debug, Clone, Copy, thiserror::Error)]
#[error("Value too large for xsd:decimal internal representation")]
pub struct TooLargeForDecimalError;

/// Multiplies two integers into a 256-bit integer, returned as `(high, low)`.
fn widening_mul(a: u128, b: u128) -> (u128, u128) {
    const MASK: u128 = u64::MAX as u128;
    let (a_high, a_low) = (a >> 64, a & MASK);
    let (b_high, b_low) = (b >> 64, b & MASK);
    let low_low = a_low * b_low;
    let high_low = a_high * b_low;
    let low_high = a_low * b_high;
    let high_high = a_high * b_high;
    // The three terms of the middle column are each below 2^64, so their sum does not overflow
    let middle = (low_low >> 64) + (high_low & MASK) + (low_high & MASK);
    (
        high_high + (high_low >> 64) + (low_high >> 64) + (middle >> 64),
        (middle << 64) | (low_low & MASK),
    )
}

/// Divides the 256-bit integer `(high, low)` by 10¹⁸, rounding toward zero.
///
/// Returns `None` if the quotient does not fit in 128 bits.
fn div_by_decimal_part_pow(high: u128, low: u128) -> Option<u128> {
    const MASK: u128 = u64::MAX as u128;
    let divisor = DECIMAL_PART_POW as u128;
    let mut remainder = 0;
    let mut quotient = [0_u128; 4];
    for (q, limb) in quotient
        .iter_mut()
        .zip([high >> 64, high & MASK, low >> 64, low & MASK])
    {
        // The remainder is below 10^18 < 2^60, so the dividend is below 2^124
        let dividend = (remainder << 64) | limb;
        *q = dividend / divisor;
        remainder = dividend % divisor;
    }
    if quotient[0] != 0 || quotient[1] != 0 {
        return None;
    }
    Some((quotient[2] << 64) | quotient[3])
}

/// Divides the 256-bit integer `(high, low)` by `divisor`, rounding toward zero.
///
/// Returns `None` if the quotient does not fit in 128 bits.
fn div_wide(high: u128, low: u128, divisor: u128) -> Option<u128> {
    if high >= divisor {
        return None;
    }
    // Binary long division. The remainder stays below the divisor, which is at most 2^127.
    let mut remainder = high;
    let mut quotient = 0;
    for i in (0..128).rev() {
        remainder = (remainder << 1) | ((low >> i) & 1);
        quotient <<= 1;
        if remainder >= divisor {
            remainder -= divisor;
            quotient |= 1;
        }
    }
    Some(quotient)
}

/// Applies a sign to an absolute value. Returns `None` if the result does not fit in an `i128`.
fn signed_from_abs(abs: u128, negative: bool) -> Option<i128> {
    if negative {
        0_i128.checked_sub_unsigned(abs)
    } else {
        i128::try_from(abs).ok()
    }
}

#[cfg(test)]
#[expect(clippy::panic_in_result_fn)]
mod tests {
    use super::*;

    #[test]
    fn new() -> Result<(), ParseDecimalError> {
        assert_eq!(Decimal::new(1, 0)?.to_string(), "1");
        assert_eq!(Decimal::new(1, 1)?.to_string(), "0.1");
        assert_eq!(Decimal::new(10, 0)?.to_string(), "10");
        assert_eq!(Decimal::new(10, 1)?.to_string(), "1");
        assert_eq!(Decimal::new(10, 2)?.to_string(), "0.1");
        Ok(())
    }

    #[test]
    fn from_str() -> Result<(), ParseDecimalError> {
        Decimal::from_str("").unwrap_err();
        Decimal::from_str("+").unwrap_err();
        Decimal::from_str("-").unwrap_err();
        Decimal::from_str(".").unwrap_err();
        Decimal::from_str("+.").unwrap_err();
        Decimal::from_str("-.").unwrap_err();
        Decimal::from_str("a").unwrap_err();
        Decimal::from_str(".a").unwrap_err();
        assert_eq!(Decimal::from_str("210")?.to_string(), "210");
        assert_eq!(Decimal::from_str("1000")?.to_string(), "1000");
        assert_eq!(Decimal::from_str("-1.23")?.to_string(), "-1.23");
        assert_eq!(
            Decimal::from_str("12678967.543233")?.to_string(),
            "12678967.543233"
        );
        assert_eq!(Decimal::from_str("+100000.00")?.to_string(), "100000");
        assert_eq!(Decimal::from_str("0.1220")?.to_string(), "0.122");
        assert_eq!(Decimal::from_str(".12200")?.to_string(), "0.122");
        assert_eq!(Decimal::from_str("1.")?.to_string(), "1");
        assert_eq!(Decimal::from_str("1.0")?.to_string(), "1");
        assert_eq!(Decimal::from_str("01.0")?.to_string(), "1");
        assert_eq!(Decimal::from_str("0")?.to_string(), "0");
        assert_eq!(Decimal::from_str("-0")?.to_string(), "0");
        assert_eq!(Decimal::from_str(&Decimal::MAX.to_string())?, Decimal::MAX);
        assert_eq!(Decimal::from_str(&Decimal::MIN.to_string())?, Decimal::MIN);
        Decimal::from_str("0.0000000000000000001").unwrap_err();
        Decimal::from_str("1000000000000000000000").unwrap_err();
        assert_eq!(
            Decimal::from_str("0.100000000000000000000000000")?,
            Decimal::from_str("0.1")?
        );
        Ok(())
    }

    #[test]
    fn format() {
        assert_eq!(format!("{}", Decimal::from(0)), "0");
        assert_eq!(format!("{}", Decimal::from(1)), "1");
        assert_eq!(format!("{}", Decimal::from(10)), "10");
        assert_eq!(format!("{}", Decimal::from(100)), "100");
        assert_eq!(format!("{}", Decimal::from(-1)), "-1");
        assert_eq!(format!("{}", Decimal::from(-10)), "-10");
        assert_eq!(
            format!("{}", Decimal::MIN),
            "-170141183460469231731.687303715884105728"
        );
        assert_eq!(
            format!("{}", Decimal::MAX),
            "170141183460469231731.687303715884105727"
        );
        assert_eq!(format!("{}", Decimal::STEP), "0.000000000000000001");

        assert_eq!(format!("{:02}", Decimal::from(0)), "00");
        assert_eq!(format!("{:02}", Decimal::from(1)), "01");
        assert_eq!(format!("{:02}", Decimal::from(10)), "10");
        assert_eq!(format!("{:02}", Decimal::from(100)), "100");
        assert_eq!(format!("{:02}", Decimal::from(-1)), "-1");
        assert_eq!(format!("{:02}", Decimal::from(-10)), "-10");

        assert_eq!(
            format!("{:30}", Decimal::from(1)),
            "                             1"
        );
        assert_eq!(
            format!("{:030}", Decimal::from(1)),
            "000000000000000000000000000001"
        );
        assert_eq!(
            format!("{:030}", Decimal::from(-1)),
            "-00000000000000000000000000001"
        );
    }

    #[test]
    fn add() {
        assert!(Decimal::MIN.checked_add(Decimal::STEP).is_some());
        assert!(Decimal::MAX.checked_add(Decimal::STEP).is_none());
        assert_eq!(
            Decimal::MAX.checked_add(Decimal::MIN),
            Decimal::STEP.checked_neg()
        );
    }

    #[test]
    fn sub() {
        assert!(Decimal::MIN.checked_sub(Decimal::STEP).is_none());
        assert!(Decimal::MAX.checked_sub(Decimal::STEP).is_some());
    }

    #[test]
    fn mul() -> Result<(), ParseDecimalError> {
        assert_eq!(Decimal::from(1).checked_mul(-1), Some(Decimal::from(-1)));
        assert_eq!(
            Decimal::from(1000).checked_mul(1000),
            Some(Decimal::from(1_000_000))
        );
        assert_eq!(
            Decimal::from_str("0.1")?.checked_mul(Decimal::from_str("0.01")?),
            Some(Decimal::from_str("0.001")?)
        );
        assert_eq!(
            Decimal::from(0).checked_mul(Decimal::from_str("0.1")?),
            Some(Decimal::from(0))
        );
        assert_eq!(
            Decimal::from_str("0.000000000000000002")?.checked_mul(Decimal::from_str("0.5")?),
            Some(Decimal::from_str("0.000000000000000001")?)
        );
        assert_eq!(
            Decimal::STEP.checked_mul(Decimal::from_str("0.1")?),
            Some(Decimal::from(0))
        );
        assert_eq!(Decimal::from(0).checked_mul(1), Some(Decimal::from(0)));
        assert_eq!(Decimal::from(1).checked_mul(0), Some(Decimal::from(0)));
        assert_eq!(Decimal::MAX.checked_mul(1), Some(Decimal::MAX));
        assert_eq!(Decimal::MIN.checked_mul(1), Some(Decimal::MIN));
        assert_eq!(
            Decimal::from(1).checked_mul(Decimal::MAX),
            Some(Decimal::MAX)
        );
        assert_eq!(
            Decimal::from(1).checked_mul(Decimal::MIN),
            Some(Decimal::MIN)
        );
        assert_eq!(
            Decimal::MAX.checked_mul(-1),
            Some(Decimal::MIN.checked_add(Decimal::STEP).unwrap())
        );
        assert_eq!(Decimal::MIN.checked_mul(-1), None);
        assert_eq!(
            Decimal::MIN
                .checked_add(Decimal::STEP)
                .unwrap()
                .checked_mul(-1),
            Some(Decimal::MAX)
        );
        Ok(())
    }

    #[test]
    fn mul_truncates_extra_fractional_digits() -> Result<(), ParseDecimalError> {
        let third = Decimal::from_str("0.333333333333333333")?;
        assert_eq!(
            third.checked_mul(Decimal::from_str("1.7")?),
            Some(Decimal::from_str("0.566666666666666666")?)
        );
        assert_eq!(
            third.checked_mul(Decimal::from_str("1.5")?),
            Some(Decimal::from_str("0.499999999999999999")?)
        );
        assert_eq!(
            third.checked_mul(Decimal::from_str("-1.5")?),
            Some(Decimal::from_str("-0.499999999999999999")?)
        );
        assert_eq!(
            Decimal::from_str("-0.333333333333333333")?.checked_mul(Decimal::from_str("-1.5")?),
            Some(Decimal::from_str("0.499999999999999999")?)
        );
        assert_eq!(
            Decimal::from_str("2.333333333333333333")?.checked_mul(Decimal::from_str("1.5")?),
            Some(Decimal::from_str("3.499999999999999999")?)
        );
        assert_eq!(
            Decimal::from_str("0.000000000000000001")?
                .checked_mul(Decimal::from_str("-0.000000000000000001")?),
            Some(Decimal::from(0))
        );
        Ok(())
    }

    #[test]
    fn mul_with_a_raw_product_larger_than_i128() -> Result<(), ParseDecimalError> {
        let big = Decimal::from_str("10000000000000000000")?;
        assert_eq!(big.checked_mul(big), None);
        let big = Decimal::from_str("99999999999.999999999999999999")?;
        assert_eq!(
            big.checked_mul(Decimal::from_str("1.7")?),
            Some(Decimal::from_str("169999999999.999999999999999998")?)
        );
        assert_eq!(Decimal::MAX.checked_mul(Decimal::MAX), None);
        assert_eq!(Decimal::MIN.checked_mul(Decimal::MIN), None);
        assert_eq!(Decimal::MIN.checked_mul(Decimal::MAX), None);
        assert_eq!(
            Decimal::MIN.checked_mul(Decimal::from_str("0.5")?),
            Some(Decimal::from_str(
                "-85070591730234615865.843651857942052864"
            )?)
        );
        Ok(())
    }

    #[test]
    fn div() -> Result<(), ParseDecimalError> {
        assert_eq!(Decimal::from(1).checked_div(1), Some(Decimal::from(1)));
        assert_eq!(Decimal::from(100).checked_div(10), Some(Decimal::from(10)));
        assert_eq!(
            Decimal::from(10).checked_div(100),
            Some(Decimal::from_str("0.1")?)
        );
        assert_eq!(Decimal::from(1).checked_div(0), None);
        assert_eq!(Decimal::from(0).checked_div(1), Some(Decimal::from(0)));
        assert_eq!(Decimal::MAX.checked_div(1), Some(Decimal::MAX));
        assert_eq!(Decimal::MIN.checked_div(1), Some(Decimal::MIN));
        assert_eq!(
            Decimal::MAX.checked_div(-1),
            Some(Decimal::MIN.checked_add(Decimal::STEP).unwrap())
        );
        assert_eq!(Decimal::MIN.checked_div(-1), None);
        assert_eq!(
            Decimal::MIN
                .checked_add(Decimal::STEP)
                .unwrap()
                .checked_div(-1),
            Some(Decimal::MAX)
        );
        Ok(())
    }

    #[test]
    fn div_truncates_extra_fractional_digits() -> Result<(), ParseDecimalError> {
        let third = Decimal::from_str("0.333333333333333333")?;
        assert_eq!(
            Decimal::from(1).checked_div(3),
            Some(Decimal::from_str("0.333333333333333333")?)
        );
        assert_eq!(
            Decimal::from(100).checked_div(third),
            Some(Decimal::from_str("300.0000000000000003")?)
        );
        assert_eq!(
            Decimal::from(170).checked_div(third),
            Some(Decimal::from_str("510.00000000000000051")?)
        );
        assert_eq!(
            Decimal::from(171).checked_div(third),
            Some(Decimal::from_str("513.000000000000000513")?)
        );
        assert_eq!(
            Decimal::from(1000).checked_div(third),
            Some(Decimal::from_str("3000.000000000000003")?)
        );
        assert_eq!(
            Decimal::from(-171).checked_div(third),
            Some(Decimal::from_str("-513.000000000000000513")?)
        );
        assert_eq!(
            Decimal::from(171).checked_div(Decimal::from_str("-0.333333333333333333")?),
            Some(Decimal::from_str("-513.000000000000000513")?)
        );
        assert_eq!(
            Decimal::from(-171).checked_div(Decimal::from_str("-0.333333333333333333")?),
            Some(Decimal::from_str("513.000000000000000513")?)
        );
        assert_eq!(
            Decimal::from(0).checked_div(Decimal::from_str("0.3")?),
            Some(Decimal::from(0))
        );
        assert_eq!(Decimal::from(0).checked_div(third), Some(Decimal::from(0)));
        assert_eq!(
            Decimal::STEP.checked_div(Decimal::from(10)),
            Some(Decimal::from(0))
        );
        Ok(())
    }

    #[test]
    fn div_overflow() -> Result<(), ParseDecimalError> {
        assert_eq!(Decimal::MAX.checked_div(Decimal::from_str("0.5")?), None);
        assert_eq!(Decimal::MIN.checked_div(Decimal::from_str("0.5")?), None);
        assert_eq!(Decimal::MAX.checked_div(Decimal::STEP), None);
        assert_eq!(Decimal::MIN.checked_div(Decimal::STEP), None);
        assert_eq!(Decimal::MIN.checked_div(Decimal::from(-1)), None);
        assert_eq!(
            Decimal::MAX.checked_div(Decimal::from(2)),
            Some(Decimal::from_str(
                "85070591730234615865.843651857942052863"
            )?)
        );
        assert_eq!(Decimal::MAX.checked_div(Decimal::from(0)), None);
        assert_eq!(Decimal::MIN.checked_div(Decimal::from(0)), None);
        Ok(())
    }

    #[test]
    fn rem() -> Result<(), ParseDecimalError> {
        assert_eq!(Decimal::from(10).checked_rem(3), Some(Decimal::from(1)));
        assert_eq!(Decimal::from(6).checked_rem(-2), Some(Decimal::from(0)));
        assert_eq!(
            Decimal::from_str("4.5")?.checked_rem(Decimal::from_str("1.2")?),
            Some(Decimal::from_str("0.9")?)
        );
        assert_eq!(Decimal::from(1).checked_rem(0), None);
        assert_eq!(
            Decimal::MAX.checked_rem(1),
            Some(Decimal::from_str("0.687303715884105727")?)
        );
        assert_eq!(
            Decimal::MIN.checked_rem(1),
            Some(Decimal::from_str("-0.687303715884105728")?)
        );
        assert_eq!(
            Decimal::MAX.checked_rem(Decimal::STEP),
            Some(Decimal::default())
        );
        assert_eq!(
            Decimal::MIN.checked_rem(Decimal::STEP),
            Some(Decimal::default())
        );
        assert_eq!(
            Decimal::MAX.checked_rem(Decimal::MAX),
            Some(Decimal::default())
        );
        assert_eq!(
            Decimal::MIN.checked_rem(Decimal::MIN),
            Some(Decimal::default())
        );
        Ok(())
    }

    #[test]
    fn round() -> Result<(), ParseDecimalError> {
        assert_eq!(Decimal::from(10).checked_round(), Some(Decimal::from(10)));
        assert_eq!(Decimal::from(-10).checked_round(), Some(Decimal::from(-10)));
        assert_eq!(
            Decimal::from(i64::MIN).checked_round(),
            Some(Decimal::from(i64::MIN))
        );
        assert_eq!(
            Decimal::from(i64::MAX).checked_round(),
            Some(Decimal::from(i64::MAX))
        );
        assert_eq!(
            Decimal::from_str("2.5")?.checked_round(),
            Some(Decimal::from(3))
        );
        assert_eq!(
            Decimal::from_str("2.4999")?.checked_round(),
            Some(Decimal::from(2))
        );
        assert_eq!(
            Decimal::from_str("-2.5")?.checked_round(),
            Some(Decimal::from(-2))
        );
        assert_eq!(
            Decimal::from_str("-2.4999")?.checked_round(),
            Some(Decimal::from(-2))
        );
        assert_eq!(
            Decimal::from_str("-2.5001")?.checked_round(),
            Some(Decimal::from(-3))
        );
        assert_eq!(Decimal::MAX.checked_round(), None);
        assert_eq!(
            Decimal::MAX
                .checked_sub(Decimal::from_str("0.5")?)
                .unwrap()
                .checked_round(),
            Some(Decimal::from_str("170141183460469231731")?)
        );
        assert_eq!(Decimal::MIN.checked_round(), None);
        assert_eq!(
            Decimal::MIN
                .checked_add(Decimal::from_str("0.5")?)
                .unwrap()
                .checked_round(),
            Some(Decimal::from_str("-170141183460469231731")?)
        );
        Ok(())
    }

    #[test]
    fn ceil() -> Result<(), ParseDecimalError> {
        assert_eq!(Decimal::from(10).checked_ceil(), Some(Decimal::from(10)));
        assert_eq!(Decimal::from(-10).checked_ceil(), Some(Decimal::from(-10)));
        assert_eq!(
            Decimal::from_str("10.5")?.checked_ceil(),
            Some(Decimal::from(11))
        );
        assert_eq!(
            Decimal::from_str("-10.5")?.checked_ceil(),
            Some(Decimal::from(-10))
        );
        assert_eq!(
            Decimal::from(i64::MIN).checked_ceil(),
            Some(Decimal::from(i64::MIN))
        );
        assert_eq!(
            Decimal::from(i64::MAX).checked_ceil(),
            Some(Decimal::from(i64::MAX))
        );
        assert_eq!(Decimal::MAX.checked_ceil(), None);
        assert_eq!(
            Decimal::MAX
                .checked_sub(Decimal::from(1))
                .unwrap()
                .checked_ceil(),
            Some(Decimal::from_str("170141183460469231731")?)
        );
        assert_eq!(
            Decimal::MIN.checked_ceil(),
            Some(Decimal::from_str("-170141183460469231731")?)
        );
        Ok(())
    }

    #[test]
    fn floor() -> Result<(), ParseDecimalError> {
        assert_eq!(Decimal::from(10).checked_floor(), Some(Decimal::from(10)));
        assert_eq!(Decimal::from(-10).checked_floor(), Some(Decimal::from(-10)));
        assert_eq!(
            Decimal::from_str("10.5")?.checked_floor(),
            Some(Decimal::from(10))
        );
        assert_eq!(
            Decimal::from_str("-10.5")?.checked_floor(),
            Some(Decimal::from(-11))
        );
        assert_eq!(
            Decimal::from(i64::MIN).checked_floor(),
            Some(Decimal::from(i64::MIN))
        );
        assert_eq!(
            Decimal::from(i64::MAX).checked_floor(),
            Some(Decimal::from(i64::MAX))
        );
        assert_eq!(
            Decimal::MAX.checked_floor(),
            Some(Decimal::from_str("170141183460469231731")?)
        );
        assert_eq!(Decimal::MIN.checked_floor(), None);
        assert_eq!(
            Decimal::MIN
                .checked_add(Decimal::from_str("1")?)
                .unwrap()
                .checked_floor(),
            Some(Decimal::from_str("-170141183460469231731")?)
        );
        Ok(())
    }

    #[test]
    fn to_be_bytes() -> Result<(), ParseDecimalError> {
        assert_eq!(
            Decimal::from_be_bytes(Decimal::MIN.to_be_bytes()),
            Decimal::MIN
        );
        assert_eq!(
            Decimal::from_be_bytes(Decimal::MAX.to_be_bytes()),
            Decimal::MAX
        );
        assert_eq!(
            Decimal::from_be_bytes(Decimal::from(i64::MIN).to_be_bytes()),
            Decimal::from(i64::MIN)
        );
        assert_eq!(
            Decimal::from_be_bytes(Decimal::from(i64::MAX).to_be_bytes()),
            Decimal::from(i64::MAX)
        );
        assert_eq!(
            Decimal::from_be_bytes(Decimal::from(0).to_be_bytes()),
            Decimal::from(0)
        );
        assert_eq!(
            Decimal::from_be_bytes(Decimal::from(0).to_be_bytes()),
            Decimal::from(0)
        );
        assert_eq!(
            Decimal::from_be_bytes(Decimal::from_str("0.01")?.to_be_bytes()),
            Decimal::from_str("0.01")?
        );
        Ok(())
    }

    #[test]
    fn from_bool() {
        assert_eq!(Decimal::from(false), Decimal::from(0_u8));
        assert_eq!(Decimal::from(true), Decimal::from(1_u8));
    }

    #[test]
    fn from_float() -> Result<(), ParseDecimalError> {
        assert_eq!(
            Decimal::try_from(Float::from(0.)).ok(),
            Some(Decimal::from(0))
        );
        assert_eq!(
            Decimal::try_from(Float::from(-0.)).ok(),
            Some(Decimal::from(0))
        );
        assert_eq!(
            Decimal::try_from(Float::from(-123.5)).ok(),
            Some(Decimal::from_str("-123.5")?)
        );
        Decimal::try_from(Float::from(f32::NAN)).unwrap_err();
        Decimal::try_from(Float::from(f32::INFINITY)).unwrap_err();
        Decimal::try_from(Float::from(f32::NEG_INFINITY)).unwrap_err();
        Decimal::try_from(Float::from(f32::MIN)).unwrap_err();
        Decimal::try_from(Float::from(f32::MAX)).unwrap_err();
        assert_eq!(
            Decimal::try_from(Float::from(1_672_507_300_000.))?,
            Decimal::from(1_672_507_293_696_i64)
        );
        Ok(())
    }

    #[test]
    fn from_double() -> Result<(), ParseDecimalError> {
        assert_eq!(
            Decimal::try_from(Double::from(0.)).ok(),
            Some(Decimal::from(0))
        );
        assert_eq!(
            Decimal::try_from(Double::from(-0.)).ok(),
            Some(Decimal::from(0))
        );
        assert_eq!(
            Decimal::try_from(Double::from(-123.1)).ok(),
            Some(Decimal::from_str("-123.099999999999994316")?)
        );
        assert_eq!(
            Decimal::try_from(Double::from(1_672_507_302_466.))?,
            Decimal::from(1_672_507_302_466_i64)
        );
        assert_eq!(
            Decimal::try_from(Double::from(1.0 / 524_288.0))?,
            Decimal::from_str("0.000001907348632812")?
        );
        assert_eq!(
            Decimal::try_from(Double::from(-1.0 / 524_288.0))?,
            Decimal::from_str("-0.000001907348632812")?
        );
        assert_eq!(Decimal::try_from(Double::from(7e-19))?, Decimal::STEP);
        assert_eq!(
            Decimal::try_from(Double::from(f64::MIN_POSITIVE))?,
            Decimal::default()
        );
        assert_eq!(
            Decimal::try_from(Double::from(f64::from_bits(1)))?,
            Decimal::default()
        );
        for sign in [-1., 1.] {
            let outside_range = 1.701_411_834_604_692_4e20_f64;
            let inside_range = f64::from_bits(outside_range.to_bits() - 1);
            Decimal::try_from(Double::from(sign * outside_range)).unwrap_err();
            assert_eq!(
                Decimal::try_from(Double::from(sign * inside_range))?,
                Decimal::from_str(if sign < 0. {
                    "-170141183460469211136"
                } else {
                    "170141183460469211136"
                })?
            );
        }
        Decimal::try_from(Double::from(f64::NAN)).unwrap_err();
        Decimal::try_from(Double::from(f64::INFINITY)).unwrap_err();
        Decimal::try_from(Double::from(f64::NEG_INFINITY)).unwrap_err();
        Decimal::try_from(Double::from(f64::MIN)).unwrap_err();
        Decimal::try_from(Double::from(f64::MAX)).unwrap_err();
        Ok(())
    }

    #[test]
    fn to_float() -> Result<(), ParseDecimalError> {
        assert_eq!(Float::from(Decimal::from(0)), Float::from(0.));
        assert_eq!(Float::from(Decimal::from(1)), Float::from(1.));
        assert_eq!(Float::from(Decimal::from(10)), Float::from(10.));
        assert_eq!(Float::from(Decimal::from_str("0.1")?), Float::from(0.1));
        assert!((Float::from(Decimal::MAX) - Float::from(1.701_412e20)).abs() < Float::from(1.));
        assert!((Float::from(Decimal::MIN) - Float::from(-1.701_412e20)).abs() < Float::from(1.));
        Ok(())
    }

    #[test]
    fn to_double() -> Result<(), ParseDecimalError> {
        assert_eq!(Double::from(Decimal::from(0)), Double::from(0.));
        assert_eq!(Double::from(Decimal::from(1)), Double::from(1.));
        assert_eq!(Double::from(Decimal::from(10)), Double::from(10.));
        assert!(
            Double::from(Decimal::from_str("0.1")?) - Double::from(0.1)
                < Double::from(f64::from(f32::EPSILON))
        );
        assert!(
            (Double::from(Decimal::MAX) - Double::from(1.701_411_834_604_692_4e20)).abs()
                < Double::from(1.)
        );
        assert!(
            (Double::from(Decimal::MIN) - Double::from(-1.701_411_834_604_692_4e20)).abs()
                < Double::from(1.)
        );
        Ok(())
    }

    #[test]
    fn minimally_conformant() -> Result<(), ParseDecimalError> {
        // All minimally conforming processors must support decimal values whose absolute value can be expressed as i / 10^k,
        // where i and k are nonnegative integers such that i < 10^16 and k ≤ 16 (i.e., those expressible with sixteen total digits).
        assert_eq!(
            Decimal::from_str("1234567890123456")?.to_string(),
            "1234567890123456"
        );
        assert_eq!(
            Decimal::from_str("-1234567890123456")?.to_string(),
            "-1234567890123456"
        );
        assert_eq!(
            Decimal::from_str("0.1234567890123456")?.to_string(),
            "0.1234567890123456"
        );
        assert_eq!(
            Decimal::from_str("-0.1234567890123456")?.to_string(),
            "-0.1234567890123456"
        );
        Ok(())
    }

    /// Arbitrary precision unsigned integers as little endian `u32` limbs, only used as a reference
    type Big = Vec<u32>;

    #[expect(clippy::cast_possible_truncation)]
    fn big_from(value: u128) -> Big {
        (0..4).map(|i| (value >> (32 * i)) as u32).collect()
    }

    #[expect(clippy::cast_possible_truncation)]
    fn big_mul(a: &Big, b: &Big) -> Big {
        let mut result = vec![0_u32; a.len() + b.len()];
        for (i, x) in a.iter().enumerate() {
            let mut carry = 0_u64;
            for (j, y) in b.iter().enumerate() {
                let t = u64::from(*x) * u64::from(*y) + u64::from(result[i + j]) + carry;
                result[i + j] = t as u32;
                carry = t >> 32;
            }
            result[i + b.len()] = carry as u32;
        }
        result
    }

    #[expect(clippy::cast_possible_truncation)]
    fn big_add(a: &Big, b: &Big) -> Big {
        let mut result = Vec::new();
        let mut carry = 0_u64;
        for i in 0..a.len().max(b.len()) {
            let t = u64::from(a.get(i).copied().unwrap_or(0))
                + u64::from(b.get(i).copied().unwrap_or(0))
                + carry;
            result.push(t as u32);
            carry = t >> 32;
        }
        result.push(carry as u32);
        result
    }

    fn big_cmp(a: &Big, b: &Big) -> std::cmp::Ordering {
        (0..a.len().max(b.len()))
            .rev()
            .map(|i| {
                a.get(i)
                    .copied()
                    .unwrap_or(0)
                    .cmp(&b.get(i).copied().unwrap_or(0))
            })
            .find(|o| o.is_ne())
            .unwrap_or(std::cmp::Ordering::Equal)
    }

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            // xorshift64*
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }

        fn raw_decimal(&mut self) -> i128 {
            match self.next() % 16 {
                0 => 0,
                1 => i128::MAX,
                2 => i128::MIN,
                3 => 1,
                4 => -1,
                5 => DECIMAL_PART_POW,
                6 => -DECIMAL_PART_POW,
                _ => {
                    let random = (i128::from(self.next()) << 64) | i128::from(self.next());
                    // We pick a random size and sometimes round to a multiple of a power of 10
                    let mut value = random >> (self.next() % 128);
                    if self.next().trailing_zeros() >= 2 {
                        let pow = 10_i128.pow((self.next() % 19) as u32);
                        value = value / pow * pow;
                    }
                    value
                }
            }
        }
    }

    fn assert_is_truncated_quotient(
        quotient: Option<Decimal>,
        negative: bool,
        numerator: &Big,
        denominator: &Big,
        context: &str,
    ) {
        // The quotient is numerator / denominator truncated toward zero
        let two_pow_127 = big_from(1 << 127);
        let max_abs = if negative {
            two_pow_127
        } else {
            big_from((1 << 127) - 1)
        };
        if let Some(quotient) = quotient {
            let abs = quotient.value.unsigned_abs();
            assert!(
                quotient.value == 0 || (quotient.value < 0) == negative,
                "{context}: wrong sign"
            );
            let lower = big_mul(&big_from(abs), denominator);
            let upper = big_add(&lower, denominator);
            assert!(
                big_cmp(&lower, numerator).is_le() && big_cmp(numerator, &upper).is_lt(),
                "{context}: {quotient:?} is not the truncated quotient"
            );
        } else {
            // The exact quotient does not fit
            let limit = big_mul(&big_add(&max_abs, &big_from(1)), denominator);
            assert!(
                big_cmp(numerator, &limit).is_ge(),
                "{context}: no value but the quotient fits"
            );
        }
    }

    #[test]
    fn mul_is_the_truncated_exact_product() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let scale = big_from(DECIMAL_PART_POW as u128);
        let mut some = 0;
        for _ in 0..50_000 {
            let (left, right) = (rng.raw_decimal(), rng.raw_decimal());
            let product = big_mul(
                &big_from(left.unsigned_abs()),
                &big_from(right.unsigned_abs()),
            );
            let result = Decimal { value: left }.checked_mul(Decimal { value: right });
            some += usize::from(result.is_some());
            assert_is_truncated_quotient(
                result,
                (left < 0) != (right < 0),
                &product,
                &scale,
                &format!("{left} * {right}"),
            );
        }
        assert!(some > 10_000, "Too few products in range: {some}");
    }

    #[test]
    fn div_is_the_truncated_exact_quotient() {
        let mut rng = Rng(0xD1B5_4A32_D192_ED03);
        let scale = big_from(DECIMAL_PART_POW as u128);
        let mut some = 0;
        for _ in 0..50_000 {
            let (left, right) = (rng.raw_decimal(), rng.raw_decimal());
            let result = Decimal { value: left }.checked_div(Decimal { value: right });
            if right == 0 {
                assert_eq!(result, None);
                continue;
            }
            some += usize::from(result.is_some());
            let numerator = big_mul(&big_from(left.unsigned_abs()), &scale);
            assert_is_truncated_quotient(
                result,
                (left < 0) != (right < 0),
                &numerator,
                &big_from(right.unsigned_abs()),
                &format!("{left} / {right}"),
            );
        }
        assert!(some > 10_000, "Too few quotients in range: {some}");
    }
}
