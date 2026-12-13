use crate::{Boolean, Float, Integer};
use std::cmp::Ordering;
use std::fmt;
use std::io::Write as _;
use std::num::ParseFloatError;
use std::ops::{Add, Div, Mul, Neg, Sub};
use std::str::FromStr;

/// [XML Schema `double` datatype](https://www.w3.org/TR/xmlschema11-2/#double)
///
/// Uses internally a [`f64`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[repr(transparent)]
pub struct Double {
    value: f64,
}

impl Double {
    pub const INFINITY: Self = Self {
        value: f64::INFINITY,
    };
    pub const MAX: Self = Self { value: f64::MAX };
    pub const MIN: Self = Self { value: f64::MIN };
    pub const NAN: Self = Self { value: f64::NAN };
    pub const NEG_INFINITY: Self = Self {
        value: f64::NEG_INFINITY,
    };

    #[inline]
    #[must_use]
    pub fn from_be_bytes(bytes: [u8; 8]) -> Self {
        Self {
            value: f64::from_be_bytes(bytes),
        }
    }

    #[inline]
    #[must_use]
    pub fn to_be_bytes(self) -> [u8; 8] {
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

impl From<Double> for f64 {
    #[inline]
    fn from(value: Double) -> Self {
        value.value
    }
}

impl From<f64> for Double {
    #[inline]
    fn from(value: f64) -> Self {
        Self { value }
    }
}

impl From<i8> for Double {
    #[inline]
    fn from(value: i8) -> Self {
        Self {
            value: value.into(),
        }
    }
}

impl From<i16> for Double {
    #[inline]
    fn from(value: i16) -> Self {
        Self {
            value: value.into(),
        }
    }
}

impl From<i32> for Double {
    #[inline]
    fn from(value: i32) -> Self {
        Self {
            value: value.into(),
        }
    }
}

impl From<u8> for Double {
    #[inline]
    fn from(value: u8) -> Self {
        Self {
            value: value.into(),
        }
    }
}

impl From<u16> for Double {
    #[inline]
    fn from(value: u16) -> Self {
        Self {
            value: value.into(),
        }
    }
}

impl From<u32> for Double {
    #[inline]
    fn from(value: u32) -> Self {
        Self {
            value: value.into(),
        }
    }
}

impl From<Float> for Double {
    #[inline]
    fn from(value: Float) -> Self {
        Self {
            value: value.into(),
        }
    }
}

impl From<Boolean> for Double {
    #[inline]
    fn from(value: Boolean) -> Self {
        f64::from(bool::from(value)).into()
    }
}

impl From<Integer> for Double {
    #[inline]
    #[expect(clippy::cast_precision_loss)]
    fn from(value: Integer) -> Self {
        (i64::from(value) as f64).into()
    }
}

impl FromStr for Double {
    type Err = ParseFloatError;

    #[inline]
    fn from_str(input: &str) -> Result<Self, Self::Err> {
        Ok(match input {
            "INF" | "+INF" => f64::INFINITY,
            "-INF" => f64::NEG_INFINITY,
            "NaN" => f64::NAN,
            // f64::from_str also accepts "inf", "infinity" and "nan" in any case and with a sign
            _ if matches!(
                input.trim_start_matches(['+', '-']).as_bytes().first(),
                Some(b'i' | b'I' | b'n' | b'N')
            ) =>
            {
                f64::from_str("!")?
            }
            _ => f64::from_str(input)?,
        }
        .into())
    }
}

impl fmt::Display for Double {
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

impl PartialOrd for Double {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        self.value.partial_cmp(&other.value)
    }
}

impl Neg for Double {
    type Output = Self;

    #[inline]
    fn neg(self) -> Self {
        (-self.value).into()
    }
}

impl Add for Double {
    type Output = Self;

    #[inline]
    fn add(self, rhs: Self) -> Self {
        (self.value + rhs.value).into()
    }
}

impl Sub for Double {
    type Output = Self;

    #[inline]
    fn sub(self, rhs: Self) -> Self {
        (self.value - rhs.value).into()
    }
}

impl Mul for Double {
    type Output = Self;

    #[inline]
    fn mul(self, rhs: Self) -> Self {
        (self.value * rhs.value).into()
    }
}

impl Div for Double {
    type Output = Self;

    #[inline]
    fn div(self, rhs: Self) -> Self {
        (self.value / rhs.value).into()
    }
}

pub(super) fn format_finite_float(
    value: impl fmt::UpperExp,
    f: &mut fmt::Formatter<'_>,
) -> fmt::Result {
    // A f64 needs at most 17 significant digits, a decimal point, two signs, E,
    // and three exponent digits in scientific notation.
    let mut buffer = [0; 24];
    let mut remaining = buffer.as_mut_slice();
    write!(remaining, "{value:E}").map_err(|_| fmt::Error)?;
    let unused = remaining.len();
    let mut len = buffer.len() - unused;
    let positive = buffer[0] != b'-';
    let start = usize::from(!positive);
    // Scientific notation has one leading digit. XSD also requires a fractional digit.
    let separator = start + 1;
    if buffer[separator] == b'E' {
        buffer.copy_within(separator..len, separator + 2);
        buffer[separator..separator + 2].copy_from_slice(b".0");
        len += 2;
    }
    f.pad_integral(
        positive,
        "",
        str::from_utf8(&buffer[start..len]).map_err(|_| fmt::Error)?,
    )
}

#[cfg(test)]
#[expect(clippy::panic_in_result_fn)]
mod tests {
    use super::*;

    #[test]
    fn eq() {
        assert_eq!(Double::from(0_f64), Double::from(0_f64));
        assert_ne!(Double::NAN, Double::NAN);
        assert_eq!(Double::from(-0.), Double::from(0.));
    }

    #[test]
    fn cmp() {
        assert_eq!(
            Double::from(0.).partial_cmp(&Double::from(0.)),
            Some(Ordering::Equal)
        );
        assert_eq!(
            Double::INFINITY.partial_cmp(&Double::MAX),
            Some(Ordering::Greater)
        );
        assert_eq!(
            Double::NEG_INFINITY.partial_cmp(&Double::MIN),
            Some(Ordering::Less)
        );
        assert_eq!(Double::NAN.partial_cmp(&Double::from(0.)), None);
        assert_eq!(Double::NAN.partial_cmp(&Double::NAN), None);
        assert_eq!(
            Double::from(0.).partial_cmp(&Double::from(-0.)),
            Some(Ordering::Equal)
        );
    }

    #[test]
    fn is_identical_with() {
        assert!(Double::from(0.).is_identical_with(Double::from(0.)));
        assert!(Double::NAN.is_identical_with(Double::NAN));
        assert!(!Double::from(-0.).is_identical_with(Double::from(0.)));
    }

    #[test]
    fn round() {
        assert_eq!(Double::from(2.5).round(), Double::from(3.));
        assert_eq!(Double::from(2.499_999).round(), Double::from(2.));
        assert_eq!(Double::from(-2.5).round(), Double::from(-2.));
        assert_eq!(Double::from(-1.5).round(), Double::from(-1.));
        assert!(
            Double::from(-0.5)
                .round()
                .is_identical_with(Double::from(-0.))
        );
        assert!(
            Double::from(-0.1)
                .round()
                .is_identical_with(Double::from(-0.))
        );
        assert!(
            Double::from(-0.)
                .round()
                .is_identical_with(Double::from(-0.))
        );
        assert!(Double::from(0.).round().is_identical_with(Double::from(0.)));
    }

    #[test]
    fn from_str() -> Result<(), ParseFloatError> {
        assert_eq!(Double::from_str("NaN")?.to_string(), "NaN");
        assert_eq!(Double::from_str("INF")?.to_string(), "INF");
        assert_eq!(Double::from_str("+INF")?.to_string(), "INF");
        assert_eq!(Double::from_str("-INF")?.to_string(), "-INF");
        assert_eq!(Double::from_str("0.0E0")?.to_string(), "0.0E0");
        assert_eq!(Double::from_str("-0.0E0")?.to_string(), "-0.0E0");
        assert_eq!(Double::from_str("0.1")?.to_string(), "1.0E-1");
        assert_eq!(Double::from_str("0.1e1")?.to_string(), "1.0E0");
        assert_eq!(Double::from_str("-0.1e1")?.to_string(), "-1.0E0");
        assert_eq!(Double::from_str("1.e1")?.to_string(), "1.0E1");
        assert_eq!(Double::from_str("-1.e1")?.to_string(), "-1.0E1");
        assert_eq!(Double::from_str("12")?.to_string(), "1.2E1");
        assert_eq!(Double::from_str("0.1")?.to_string(), "1.0E-1");
        assert_eq!(Double::from_str("0.01")?.to_string(), "1.0E-2");
        assert_eq!(Double::from_str("1")?.to_string(), "1.0E0");
        assert_eq!(Double::from_str("-1")?.to_string(), "-1.0E0");
        assert_eq!(Double::from_str("1.")?.to_string(), "1.0E0");
        assert_eq!(Double::from_str("-1.")?.to_string(), "-1.0E0");
        assert_eq!(Double::from_str("+1e20")?.to_string(), "1.0E20");
        assert_eq!(Double::from_str(&f64::MIN.to_string())?, Double::MIN);
        assert_eq!(Double::from_str(&f64::MAX.to_string())?, Double::MAX);
        for invalid in [
            "inf", "+inf", "-Inf", "infinity", "Infinity", "nan", "NAN", "+NaN", "-NaN",
        ] {
            assert!(
                Double::from_str(invalid).is_err(),
                "{invalid} should be invalid"
            );
        }
        Ok(())
    }

    #[test]
    fn format() {
        assert_eq!(Double::from(f64::INFINITY).to_string(), "INF");
        assert_eq!(Double::from(f64::NEG_INFINITY).to_string(), "-INF");
        assert_eq!(Double::from(f64::NAN).to_string(), "NaN");
        assert_eq!(
            Double::from(f64::MIN).to_string(),
            "-1.7976931348623157E308"
        );
        assert_eq!(Double::from(f64::MAX).to_string(), "1.7976931348623157E308");
        assert_eq!(
            Double::from(f64::EPSILON).to_string(),
            "2.220446049250313E-16"
        );
        assert_eq!(Double::from(f64::from_bits(1)).to_string(), "5.0E-324");
        assert_eq!(Double::from(-f64::from_bits(1)).to_string(), "-5.0E-324");
        assert_eq!(format!("{:+05}", Double::from(12.)), "+1.2E1");
        assert_eq!(format!("{:*>9}", Double::from(12.)), "****1.2E1");
        assert_eq!(format!("{:*^9}", Double::from(-12.)), "*-1.2E1**");
        assert_eq!(format!("{:08}", Double::from(-0.)), "-000.0E0");
        assert_eq!(format!("{:.2}", Double::from(1.234_567)), "1.234567E0");
        assert_eq!(format!("{:+08}", Double::INFINITY), "+0000INF");
        assert_eq!(format!("{:+}", Double::NAN), "NaN");
        assert_eq!(format!("{:*>8.1}", Double::NAN), "*****NaN");
    }
}
