use std::fmt;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// An amount in euro cents. Integers avoid the rounding errors of floats,
/// which would otherwise show up as price changes that never happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Price(u64);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PriceError {
    #[error("not a valid price: {0:?}")]
    Invalid(String),
}

impl Price {
    pub const fn from_cents(cents: u64) -> Self {
        Self(cents)
    }

    pub const fn cents(self) -> u64 {
        self.0
    }

    /// Parses a price as displayed to shoppers: `1.299,00 €`, `1.299 €`, `49,99€`.
    ///
    /// A single separator followed by exactly three digits groups thousands,
    /// since stores never display tenths of a cent.
    pub fn parse_display(text: &str) -> Result<Self, PriceError> {
        let invalid = || PriceError::Invalid(text.trim().to_owned());
        let amount: String = text
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '€')
            .collect();

        let (whole, fraction) = match amount.rfind(['.', ',']) {
            Some(i) if amount.len() - i - 1 != 3 => (&amount[..i], &amount[i + 1..]),
            _ => (amount.as_str(), ""),
        };
        let whole = strip_thousands(whole).ok_or_else(invalid)?;
        Self::from_parts(&whole, fraction).ok_or_else(invalid)
    }

    /// Parses a machine-readable decimal such as `1198.9`, where `.` is always
    /// the decimal point. Extra decimals are accepted only if they are zeros.
    pub fn parse_decimal(text: &str) -> Result<Self, PriceError> {
        let text = text.trim();
        let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
        let (fraction, extra) = fraction.split_at_checked(2).unwrap_or((fraction, ""));
        if extra.bytes().any(|b| b != b'0') {
            return Err(PriceError::Invalid(text.to_owned()));
        }
        Self::from_parts(whole, fraction).ok_or_else(|| PriceError::Invalid(text.to_owned()))
    }

    /// Builds a price from its digits. Zero is rejected: no store sells for
    /// nothing, so it always means the page was misread.
    fn from_parts(whole: &str, fraction: &str) -> Option<Self> {
        let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
        if whole.is_empty() || fraction.len() > 2 || !digits(whole) || !digits(fraction) {
            return None;
        }
        let cents: u64 = format!("{fraction:0<2}").parse().ok()?;
        let total = whole
            .parse::<u64>()
            .ok()?
            .checked_mul(100)?
            .checked_add(cents)?;
        (total > 0).then_some(Self(total))
    }
}

/// Removes thousands separators, checking that every group has three digits.
fn strip_thousands(whole: &str) -> Option<String> {
    let mut groups = whole.split(['.', ',']);
    let first = groups.next()?;
    let mut out = first.to_owned();
    for group in groups {
        if group.len() != 3 || !(1..=3).contains(&first.len()) {
            return None;
        }
        out.push_str(group);
    }
    Some(out)
}

impl fmt::Display for Price {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{},{:02} €", self.0 / 100, self.0 % 100)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_displayed_prices() {
        for (text, cents) in [
            ("49,99€", 4_999),
            ("11,72\u{a0}€", 1_172),
            ("1.299,00 €", 129_900),
            ("1.299 €", 129_900),
            ("1.299.000 €", 129_900_000),
            ("1,299.50", 129_950),
            ("1299", 129_900),
            ("5,5", 550),
            ("12,", 1_200),
        ] {
            assert_eq!(
                Price::parse_display(text),
                Ok(Price::from_cents(cents)),
                "{text}"
            );
        }
    }

    #[test]
    fn rejects_invalid_displayed_prices() {
        for text in [
            "",
            "€",
            "gratis",
            "0,00 €",
            "-5,00 €",
            "1.29.99",
            ",99",
            "1,2345",
            "1234.567,00",
            "10,00 € - 20,00 €",
            "99999999999999999999",
        ] {
            assert!(Price::parse_display(text).is_err(), "{text}");
        }
    }

    #[test]
    fn parses_decimal_prices() {
        for (text, cents) in [
            ("119", 11_900),
            ("1198.9", 119_890),
            ("264.95", 26_495),
            ("1.500", 150),
        ] {
            assert_eq!(
                Price::parse_decimal(text),
                Ok(Price::from_cents(cents)),
                "{text}"
            );
        }
        for text in ["", "0", "-1", "1,50", "1e3", "1.999"] {
            assert!(Price::parse_decimal(text).is_err(), "{text}");
        }
    }

    #[test]
    fn displays_in_spanish_format() {
        assert_eq!(Price::from_cents(129_905).to_string(), "1299,05 €");
    }
}
