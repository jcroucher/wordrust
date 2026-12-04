//! Money: integer minor units (cents) of one ISO 4217 currency. Decimal
//! strings convert exactly; arithmetic never goes through floats.

use serde::{Deserialize, Serialize};

/// An amount in minor units.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct Money(pub i64);

impl Money {
    pub const ZERO: Money = Money(0);

    /// `"19.95"` with 2 decimals → 1995. More decimals than the currency
    /// has round half away from zero; garbage is `None`.
    pub fn parse(s: &str, decimals: u32) -> Option<Money> {
        let s = s.trim();
        if s.is_empty() {
            return None;
        }
        let (neg, s) = match s.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, s),
        };
        let (int, frac) = s.split_once('.').unwrap_or((s, ""));
        if int.is_empty() && frac.is_empty()
            || !int.bytes().all(|b| b.is_ascii_digit())
            || !frac.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let scale = 10i64.checked_pow(decimals)?;
        let mut units = int.parse::<i64>().unwrap_or(0).checked_mul(scale)?;
        let digits: Vec<i64> = frac.bytes().map(|b| i64::from(b - b'0')).collect();
        for (i, d) in digits.iter().take(decimals as usize).enumerate() {
            units += d * 10i64.pow(decimals - 1 - i as u32);
        }
        if digits.get(decimals as usize).is_some_and(|d| *d >= 5) {
            units += 1;
        }
        Some(Money(if neg { -units } else { units }))
    }

    /// 1995 with 2 decimals → `"19.95"`.
    pub fn format(self, decimals: u32) -> String {
        let scale = 10i64.pow(decimals);
        let sign = if self.0 < 0 { "-" } else { "" };
        let a = self.0.unsigned_abs();
        if decimals == 0 {
            return format!("{sign}{a}");
        }
        format!(
            "{sign}{}.{:0width$}",
            a / scale as u64,
            a % scale as u64,
            width = decimals as usize
        )
    }
}

impl std::ops::Add for Money {
    type Output = Money;
    fn add(self, o: Money) -> Money {
        Money(self.0 + o.0)
    }
}

impl std::ops::Sub for Money {
    type Output = Money;
    fn sub(self, o: Money) -> Money {
        Money(self.0 - o.0)
    }
}

impl std::ops::AddAssign for Money {
    fn add_assign(&mut self, o: Money) {
        self.0 += o.0;
    }
}

impl std::iter::Sum for Money {
    fn sum<I: Iterator<Item = Money>>(it: I) -> Money {
        Money(it.map(|m| m.0).sum())
    }
}

/// `n / d` rounded half away from zero, in integers.
pub fn div_round(n: i128, d: i128) -> i128 {
    let q = n / d;
    let r = n % d;
    if (r.abs() * 2) >= d.abs() {
        q + if (n < 0) != (d < 0) { -1 } else { 1 }
    } else {
        q
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_format_round_trip() {
        assert_eq!(Money::parse("19.95", 2), Some(Money(1995)));
        assert_eq!(Money::parse("7.3", 2), Some(Money(730)));
        assert_eq!(Money::parse("100", 2), Some(Money(10000)));
        assert_eq!(Money::parse("0.125", 2), Some(Money(13)));
        assert_eq!(Money::parse("-2.50", 2), Some(Money(-250)));
        assert_eq!(Money::parse("1e3", 2), None);
        assert_eq!(Money(1995).format(2), "19.95");
        assert_eq!(Money(-5).format(2), "-0.05");
        assert_eq!(Money(7).format(0), "7");
        assert_eq!(div_round(5, 2), 3);
        assert_eq!(div_round(-5, 2), -3);
        assert_eq!(div_round(4, 3), 1);
    }
}
