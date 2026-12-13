use crate::double::format_finite_float;
use crate::{Boolean, Double, Integer};
use std::cmp::Ordering;
use std::fmt;
use std::num::ParseFloatError;
use std::ops::{Add, Div, Mul, Neg, Sub};
use std::str::FromStr;

/// [XML Schema `float` datatype](https://www.w3.org/TR/xmlschema11-2/#float)
///
/// Uses internally a [`f32`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[repr(transparent)]
pub struct Float {
    value: f32,
}

impl Float {
    pub const INFINITY: Self = Self {
        value: f32::INFINITY,
    };
    pub const MAX: Self = Self { value: f32::MAX };
    pub const MIN: Self = Self { value: f32::MIN };
    pub const NAN: Self = Self { value: f32::NAN };
    pub const NEG_INFINITY: Self = Self {
        value: f32::NEG_INFINITY,
    };

    #[inline]
    #[must_use]
    pub fn from_be_bytes(bytes: [u8; 4]) -> Self {
        Self {
            value: f32::from_be_bytes(bytes),
        }
    }

    #[inline]
    #[must_use]
    pub fn to_be_bytes(self) -> [u8; 4] {
        self.value.to_be_bytes()
    }

    /// [fn:abs](https://www.w3.org/TR/xpath-functions-31/#func-abs)
    #[inline]
    #[must_use]
    pub fn abs(self) -> Self {
        self.value.abs().into()
    }

    /// [fn:ceiling](https://www.w3.org/TR/xpath-functions-31/#func-ceiling)
    #[inline]
    #[must_use]
    pub fn ceil(self) -> Self {
        self.value.ceil().into()
    }

    /// [fn:floor](https://www.w3.org/TR/xpath-functions-31/#func-floor)
    #[inline]
    #[must_use]
    pub fn floor(self) -> Self {
        self.value.floor().into()
    }

    /// [fn:round](https://www.w3.org/TR/xpath-functions-31/#func-round)
    #[inline]
    #[must_use]
    pub fn round(self) -> Self {
        let mut result = self.value.round();
        if self.value.fract() == -0.5 {
            result += 1.;
        }
        if result == 0. && self.value.is_sign_negative() {
            result = -0.;
        }
        result.into()
    }

    #[inline]
    #[must_use]
    pub fn is_nan(self) -> bool {
        self.value.is_nan()
    }

    #[inline]
    #[must_use]
    pub fn is_finite(self) -> bool {
        self.value.is_finite()
    }

    /// Checks if the two values are [identical](https://www.w3.org/TR/xmlschema11-2/#identity).
    #[inline]
    #[must_use]
    pub fn is_identical_with(self, other: Self) -> bool {
        self.value.to_bits() == other.value.to_bits()
    }
}

impl From<Float> for f32 {
    #[inline]
    fn from(value: Float) -> Self {
        value.value
    }
}

impl From<Float> for f64 {
    #[inline]
    fn from(value: Float) -> Self {
        value.value.into()
    }
}

impl From<f32> for Float {
    #[inline]
    fn from(value: f32) -> Self {
        Self { value }
    }
}

impl From<i8> for Float {
    #[inline]
    fn from(value: i8) -> Self {
        Self {
            value: value.into(),
        }
    }
}

impl From<i16> for Float {
    #[inline]
    fn from(value: i16) -> Self {
        Self {
            value: value.into(),
        }
    }
}

impl From<u8> for Float {
    #[inline]
    fn from(value: u8) -> Self {
        Self {
            value: value.into(),
        }
    }
}

impl From<u16> for Float {
    #[inline]
    fn from(value: u16) -> Self {
        Self {
            value: value.into(),
        }
    }
}

impl From<Boolean> for Float {
    #[inline]
    fn from(value: Boolean) -> Self {
        f32::from(bool::from(value)).into()
    }
}

impl From<Integer> for Float {
    #[inline]
    #[expect(clippy::cast_precision_loss)]
    fn from(value: Integer) -> Self {
        (i64::from(value) as f32).into()
    }
}

impl From<Double> for Float {
    #[inline]
    #[expect(clippy::cast_possible_truncation)]
    fn from(value: Double) -> Self {
        Self {
            value: f64::from(value) as f32,
        }
    }
}

impl FromStr for Float {
    type Err = ParseFloatError;

    #[inline]
    fn from_str(input: &str) -> Result<Self, Self::Err> {
        Ok(match input {
            "INF" | "+INF" => f32::INFINITY,
            "-INF" => f32::NEG_INFINITY,
            "NaN" => f32::NAN,
            // f32::from_str also accepts "inf", "infinity" and "nan" in any case and with a sign
            _ if matches!(
                input.trim_start_matches(['+', '-']).as_bytes().first(),
                Some(b'i' | b'I' | b'n' | b'N')
            ) =>
            {
                f32::from_str("!")?
            }
            _ => f32::from_str(input)?,
        }
        .into())
    }
}

impl fmt::Display for Float {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.value.is_infinite() {
            f.pad_integral(self.value.is_sign_positive(), "", "INF")
        } else if self.value.is_nan() {
            fmt::Display::fmt(&self.value, f)
        } else {
            format_finite_float(self.value, f)
        }
    }
}

impl PartialOrd for Float {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        self.value.partial_cmp(&other.value)
    }
}

impl Neg for Float {
    type Output = Self;

    #[inline]
    fn neg(self) -> Self {
        (-self.value).into()
    }
}

impl Add for Float {
    type Output = Self;

    #[inline]
    fn add(self, rhs: Self) -> Self {
        (self.value + rhs.value).into()
    }
}

impl Sub for Float {
    type Output = Self;

    #[inline]
    fn sub(self, rhs: Self) -> Self {
        (self.value - rhs.value).into()
    }
}

impl Mul for Float {
    type Output = Self;

    #[inline]
    fn mul(self, rhs: Self) -> Self {
        (self.value * rhs.value).into()
    }
}

impl Div for Float {
    type Output = Self;

    #[inline]
    fn div(self, rhs: Self) -> Self {
        (self.value / rhs.value).into()
    }
}

#[cfg(test)]
#[expect(clippy::panic_in_result_fn)]
mod tests {
    use super::*;

    #[test]
    fn eq() {
        assert_eq!(Float::from(0.), Float::from(0.));
        assert_ne!(Float::NAN, Float::NAN);
        assert_eq!(Float::from(-0.), Float::from(0.));
    }

    #[test]
    fn cmp() {
        assert_eq!(
            Float::from(0.).partial_cmp(&Float::from(0.)),
            Some(Ordering::Equal)
        );
        assert_eq!(
            Float::INFINITY.partial_cmp(&Float::MAX),
            Some(Ordering::Greater)
        );
        assert_eq!(
            Float::NEG_INFINITY.partial_cmp(&Float::MIN),
            Some(Ordering::Less)
        );
        assert_eq!(Float::NAN.partial_cmp(&Float::from(0.)), None);
        assert_eq!(Float::NAN.partial_cmp(&Float::NAN), None);
        assert_eq!(
            Float::from(0.).partial_cmp(&Float::from(-0.)),
            Some(Ordering::Equal)
        );
    }

    #[test]
    fn is_identical_with() {
        assert!(Float::from(0.).is_identical_with(Float::from(0.)));
        assert!(Float::NAN.is_identical_with(Float::NAN));
        assert!(!Float::from(-0.).is_identical_with(Float::from(0.)));
    }

    #[test]
    fn round() {
        assert_eq!(Float::from(2.5).round(), Float::from(3.));
        assert_eq!(Float::from(2.499_999).round(), Float::from(2.));
        assert_eq!(Float::from(-2.5).round(), Float::from(-2.));
        assert_eq!(Float::from(-1.5).round(), Float::from(-1.));
        assert!(
            Float::from(-0.5)
                .round()
                .is_identical_with(Float::from(-0.))
        );
        assert!(
            Float::from(-0.1)
                .round()
                .is_identical_with(Float::from(-0.))
        );
        assert!(Float::from(-0.).round().is_identical_with(Float::from(-0.)));
        assert!(Float::from(0.).round().is_identical_with(Float::from(0.)));
    }

    #[test]
    fn from_str() -> Result<(), ParseFloatError> {
        assert_eq!(Float::from_str("NaN")?.to_string(), "NaN");
        assert_eq!(Float::from_str("INF")?.to_string(), "INF");
        assert_eq!(Float::from_str("+INF")?.to_string(), "INF");
        assert_eq!(Float::from_str("-INF")?.to_string(), "-INF");
        assert_eq!(Float::from_str("0.0E0")?.to_string(), "0.0E0");
        assert_eq!(Float::from_str("-0.0E0")?.to_string(), "-0.0E0");
        assert_eq!(Float::from_str("0.1")?.to_string(), "1.0E-1");
        assert_eq!(Float::from_str("0.1e1")?.to_string(), "1.0E0");
        assert_eq!(Float::from_str("-0.1e1")?.to_string(), "-1.0E0");
        assert_eq!(Float::from_str("1.e1")?.to_string(), "1.0E1");
        assert_eq!(Float::from_str("-1.e1")?.to_string(), "-1.0E1");
        assert_eq!(Float::from_str("12")?.to_string(), "1.2E1");
        assert_eq!(Float::from_str("0.1")?.to_string(), "1.0E-1");
        assert_eq!(Float::from_str("0.01")?.to_string(), "1.0E-2");
        assert_eq!(Float::from_str("1")?.to_string(), "1.0E0");
        assert_eq!(Float::from_str("-1")?.to_string(), "-1.0E0");
        assert_eq!(Float::from_str("1.")?.to_string(), "1.0E0");
        assert_eq!(Float::from_str("-1.")?.to_string(), "-1.0E0");
        assert_eq!(Float::from_str("+1e20")?.to_string(), "1.0E20");
        assert_eq!(Float::from_str(&f32::MIN.to_string())?, Float::MIN);
        assert_eq!(Float::from_str(&f32::MAX.to_string())?, Float::MAX);
        for invalid in [
            "inf", "+inf", "-Inf", "infinity", "Infinity", "nan", "NAN", "+NaN", "-NaN",
        ] {
            assert!(
                Float::from_str(invalid).is_err(),
                "{invalid} should be invalid"
            );
        }
        Ok(())
    }

    #[test]
    fn format() {
        assert_eq!(Float::from(f32::INFINITY).to_string(), "INF");
        assert_eq!(Float::from(f32::NEG_INFINITY).to_string(), "-INF");
        assert_eq!(Float::from(f32::NAN).to_string(), "NaN");
        assert_eq!(Float::from(f32::MIN).to_string(), "-3.4028235E38");
        assert_eq!(Float::from(f32::MAX).to_string(), "3.4028235E38");
        assert_eq!(Float::from(f32::EPSILON).to_string(), "1.1920929E-7");
        assert_eq!(Float::from(f32::from_bits(1)).to_string(), "1.0E-45");
        assert_eq!(Float::from(-f32::from_bits(1)).to_string(), "-1.0E-45");
        assert_eq!(format!("{:+09}", Float::from(12.)), "+0001.2E1");
        assert_eq!(format!("{:.0}", Float::from(1.25)), "1.25E0");
        assert_eq!(format!("{:+}", Float::NAN), "NaN");
        assert_eq!(format!("{:*>8}", Float::NEG_INFINITY), "****-INF");
    }
}
