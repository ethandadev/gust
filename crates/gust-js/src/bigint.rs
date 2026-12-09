//! Arbitrary-precision integers for ECMAScript `BigInt`.
//!
//! A [`BigInt`] is a sign and a little-endian magnitude of 32-bit limbs with no trailing zero
//! limb; zero is the empty magnitude and is never negative. Operations that can grow a value
//! return `None` once the result would exceed [`MAX_BITS`], which the engine reports as a
//! `RangeError`: the cap keeps schoolbook multiplication and division fast enough that a hostile
//! script cannot stall the process with one expression.

use std::cmp::Ordering;
use std::fmt;

/// Largest magnitude, in bits, that any operation produces.
pub const MAX_BITS: usize = 1 << 18;

/// An arbitrary-precision integer.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct BigInt {
    negative: bool,
    magnitude: Vec<u32>,
}

fn trim(limbs: &mut Vec<u32>) {
    while limbs.last() == Some(&0) {
        limbs.pop();
    }
}

fn compare_magnitudes(a: &[u32], b: &[u32]) -> Ordering {
    a.len().cmp(&b.len()).then_with(|| {
        for (x, y) in a.iter().rev().zip(b.iter().rev()) {
            if x != y {
                return x.cmp(y);
            }
        }
        Ordering::Equal
    })
}

fn add_magnitudes(a: &[u32], b: &[u32]) -> Vec<u32> {
    let (long, short) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    let mut out = Vec::with_capacity(long.len() + 1);
    let mut carry = 0u64;
    for (index, limb) in long.iter().enumerate() {
        let sum = u64::from(*limb) + u64::from(short.get(index).copied().unwrap_or(0)) + carry;
        out.push(sum as u32);
        carry = sum >> 32;
    }
    if carry != 0 {
        out.push(carry as u32);
    }
    out
}

/// `a - b` where `a >= b`.
fn subtract_magnitudes(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(a.len());
    let mut borrow = 0i64;
    for (index, limb) in a.iter().enumerate() {
        let mut difference =
            i64::from(*limb) - i64::from(b.get(index).copied().unwrap_or(0)) - borrow;
        borrow = 0;
        if difference < 0 {
            difference += 1 << 32;
            borrow = 1;
        }
        out.push(difference as u32);
    }
    trim(&mut out);
    out
}

fn multiply_magnitudes(a: &[u32], b: &[u32]) -> Vec<u32> {
    if a.is_empty() || b.is_empty() {
        return Vec::new();
    }
    let mut out = vec![0u32; a.len() + b.len()];
    for (i, x) in a.iter().enumerate() {
        let mut carry = 0u64;
        for (j, y) in b.iter().enumerate() {
            let cell = u64::from(out[i + j]) + u64::from(*x) * u64::from(*y) + carry;
            out[i + j] = cell as u32;
            carry = cell >> 32;
        }
        out[i + b.len()] = carry as u32;
    }
    trim(&mut out);
    out
}

fn divide_small(a: &[u32], divisor: u32) -> (Vec<u32>, u32) {
    let mut out = vec![0u32; a.len()];
    let mut remainder = 0u64;
    for index in (0..a.len()).rev() {
        let current = (remainder << 32) | u64::from(a[index]);
        out[index] = (current / u64::from(divisor)) as u32;
        remainder = current % u64::from(divisor);
    }
    trim(&mut out);
    (out, remainder as u32)
}

/// Knuth's algorithm D. `v` is non-empty.
fn divide_magnitudes(u: &[u32], v: &[u32]) -> (Vec<u32>, Vec<u32>) {
    if compare_magnitudes(u, v) == Ordering::Less {
        return (Vec::new(), u.to_vec());
    }
    if v.len() == 1 {
        let (quotient, remainder) = divide_small(u, v[0]);
        return (
            quotient,
            if remainder == 0 {
                Vec::new()
            } else {
                vec![remainder]
            },
        );
    }
    let n = v.len();
    let m = u.len() - n;
    let shift = v[n - 1].leading_zeros();
    let vn = shift_left_limbs(v, shift as usize, 0);
    let mut un = shift_left_limbs(u, shift as usize, 1);
    let mut q = vec![0u32; m + 1];
    let base = 1u64 << 32;
    for j in (0..=m).rev() {
        let numerator = (u64::from(un[j + n]) << 32) | u64::from(un[j + n - 1]);
        let mut qhat = numerator / u64::from(vn[n - 1]);
        let mut rhat = numerator % u64::from(vn[n - 1]);
        while qhat >= base
            || qhat * u64::from(vn[n - 2]) > ((rhat << 32) | u64::from(un[j + n - 2]))
        {
            qhat -= 1;
            rhat += u64::from(vn[n - 1]);
            if rhat >= base {
                break;
            }
        }
        let mut borrow = 0i64;
        for i in 0..n {
            let product = qhat * u64::from(vn[i]);
            let t = i64::from(un[i + j]) - borrow - (product & 0xFFFF_FFFF) as i64;
            un[i + j] = t as u32;
            borrow = (product >> 32) as i64 - (t >> 32);
        }
        let t = i64::from(un[j + n]) - borrow;
        un[j + n] = t as u32;
        q[j] = qhat as u32;
        if t < 0 {
            q[j] = q[j].wrapping_sub(1);
            let mut carry = 0u64;
            for i in 0..n {
                let sum = u64::from(un[i + j]) + u64::from(vn[i]) + carry;
                un[i + j] = sum as u32;
                carry = sum >> 32;
            }
            un[j + n] = un[j + n].wrapping_add(carry as u32);
        }
    }
    trim(&mut q);
    un.truncate(n);
    let mut remainder = shift_right_limbs(&un, shift as usize);
    trim(&mut remainder);
    (q, remainder)
}

/// `limbs << bits`, with `extra` limbs of headroom at the top.
fn shift_left_limbs(limbs: &[u32], bits: usize, extra: usize) -> Vec<u32> {
    let whole = bits / 32;
    let part = bits % 32;
    let mut out = vec![0u32; whole];
    if part == 0 {
        out.extend_from_slice(limbs);
        out.resize(out.len() + extra, 0);
        return out;
    }
    let mut carry = 0u32;
    for limb in limbs {
        out.push((limb << part) | carry);
        carry = limb >> (32 - part);
    }
    out.push(carry);
    while out.len() < whole + limbs.len() + extra {
        out.push(0);
    }
    if extra == 0 {
        trim(&mut out);
    }
    out
}

fn shift_right_limbs(limbs: &[u32], bits: usize) -> Vec<u32> {
    let whole = bits / 32;
    let part = bits % 32;
    if whole >= limbs.len() {
        return Vec::new();
    }
    let source = &limbs[whole..];
    let mut out = Vec::with_capacity(source.len());
    for (index, limb) in source.iter().enumerate() {
        let high = source.get(index + 1).copied().unwrap_or(0);
        out.push(if part == 0 {
            *limb
        } else {
            (limb >> part) | (high << (32 - part))
        });
    }
    trim(&mut out);
    out
}

/// Two's complement of `value` in exactly `len` limbs (`len` large enough for the sign).
fn to_twos_complement(value: &BigInt, len: usize) -> Vec<u32> {
    let mut limbs = value.magnitude.clone();
    limbs.resize(len, 0);
    if value.negative {
        let mut carry = 1u64;
        for limb in &mut limbs {
            let sum = u64::from(!*limb) + carry;
            *limb = sum as u32;
            carry = sum >> 32;
        }
    }
    limbs
}

fn from_twos_complement(mut limbs: Vec<u32>) -> BigInt {
    let negative = limbs.last().is_some_and(|limb| limb >> 31 == 1);
    if negative {
        let mut carry = 1u64;
        for limb in &mut limbs {
            let sum = u64::from(!*limb) + carry;
            *limb = sum as u32;
            carry = sum >> 32;
        }
    }
    trim(&mut limbs);
    BigInt::from_parts(negative, limbs)
}

impl BigInt {
    fn from_parts(negative: bool, magnitude: Vec<u32>) -> Self {
        let negative = negative && !magnitude.is_empty();
        Self {
            negative,
            magnitude,
        }
    }

    fn checked(self) -> Option<Self> {
        (self.bit_length() <= MAX_BITS).then_some(self)
    }

    pub fn zero() -> Self {
        Self::default()
    }

    pub fn from_u64(value: u64) -> Self {
        let mut magnitude = vec![value as u32, (value >> 32) as u32];
        trim(&mut magnitude);
        Self::from_parts(false, magnitude)
    }

    pub fn from_i64(value: i64) -> Self {
        let mut result = Self::from_u64(value.unsigned_abs());
        result.negative = value < 0;
        result
    }

    pub fn is_zero(&self) -> bool {
        self.magnitude.is_empty()
    }

    pub fn is_negative(&self) -> bool {
        self.negative
    }

    pub fn is_odd(&self) -> bool {
        self.magnitude.first().is_some_and(|limb| limb & 1 == 1)
    }

    pub fn bit_length(&self) -> usize {
        match self.magnitude.last() {
            None => 0,
            Some(top) => self.magnitude.len() * 32 - top.leading_zeros() as usize,
        }
    }

    /// The low 64 bits of the two's complement representation.
    pub fn to_u64_wrapping(&self) -> u64 {
        let low = u64::from(self.magnitude.first().copied().unwrap_or(0))
            | (u64::from(self.magnitude.get(1).copied().unwrap_or(0)) << 32);
        if self.negative {
            low.wrapping_neg()
        } else {
            low
        }
    }

    pub fn to_i64_wrapping(&self) -> i64 {
        self.to_u64_wrapping() as i64
    }

    /// The nearest `f64`, rounding half to even; infinite when out of range.
    pub fn to_f64(&self) -> f64 {
        let length = self.bit_length();
        let magnitude = if length <= 64 {
            self.to_unsigned_u64() as f64
        } else {
            let shift = length - 64;
            let top = shift_right_limbs(&self.magnitude, shift);
            let mut top = u64::from(top[0]) | (u64::from(top.get(1).copied().unwrap_or(0)) << 32);
            let whole = shift / 32;
            let part = shift % 32;
            let sticky = self.magnitude[..whole].iter().any(|limb| *limb != 0)
                || (part != 0 && self.magnitude[whole] & ((1u32 << part) - 1) != 0);
            if sticky {
                top |= 1;
            }
            let mut result = top as f64;
            let mut remaining = shift as i32;
            while remaining > 0 {
                let step = remaining.min(1000);
                result *= 2f64.powi(step);
                remaining -= step;
            }
            result
        };
        if self.negative {
            -magnitude
        } else {
            magnitude
        }
    }

    fn to_unsigned_u64(&self) -> u64 {
        u64::from(self.magnitude.first().copied().unwrap_or(0))
            | (u64::from(self.magnitude.get(1).copied().unwrap_or(0)) << 32)
    }

    /// The exact integer value of a finite, integral `f64`.
    pub fn from_f64(value: f64) -> Option<Self> {
        if !value.is_finite() || value.fract() != 0.0 {
            return None;
        }
        let bits = value.to_bits();
        let exponent = ((bits >> 52) & 0x7ff) as i32;
        let fraction = bits & ((1u64 << 52) - 1);
        let (mantissa, exponent) = if exponent == 0 {
            (fraction, -1074)
        } else {
            (fraction | (1 << 52), exponent - 1075)
        };
        let base = Self::from_u64(mantissa);
        let magnitude = if exponent >= 0 {
            shift_left_limbs(&base.magnitude, exponent as usize, 0)
        } else {
            shift_right_limbs(&base.magnitude, (-exponent) as usize)
        };
        Some(Self::from_parts(value < 0.0, magnitude))
    }

    /// Exact comparison with a number; `None` for NaN.
    pub fn compare_number(&self, number: f64) -> Option<Ordering> {
        if number.is_nan() {
            return None;
        }
        if number == f64::INFINITY {
            return Some(Ordering::Less);
        }
        if number == f64::NEG_INFINITY {
            return Some(Ordering::Greater);
        }
        let whole = number.trunc();
        let integer = Self::from_f64(whole)?;
        Some(self.cmp(&integer).then(if number > whole {
            Ordering::Less
        } else if number < whole {
            Ordering::Greater
        } else {
            Ordering::Equal
        }))
    }

    pub fn negate(&self) -> Self {
        Self::from_parts(!self.negative, self.magnitude.clone())
    }

    pub fn add(&self, other: &Self) -> Option<Self> {
        let result = if self.negative == other.negative {
            Self::from_parts(
                self.negative,
                add_magnitudes(&self.magnitude, &other.magnitude),
            )
        } else {
            match compare_magnitudes(&self.magnitude, &other.magnitude) {
                Ordering::Equal => Self::zero(),
                Ordering::Greater => Self::from_parts(
                    self.negative,
                    subtract_magnitudes(&self.magnitude, &other.magnitude),
                ),
                Ordering::Less => Self::from_parts(
                    other.negative,
                    subtract_magnitudes(&other.magnitude, &self.magnitude),
                ),
            }
        };
        result.checked()
    }

    pub fn subtract(&self, other: &Self) -> Option<Self> {
        self.add(&other.negate())
    }

    pub fn multiply(&self, other: &Self) -> Option<Self> {
        if self.bit_length() + other.bit_length() > MAX_BITS + 1 {
            return None;
        }
        Self::from_parts(
            self.negative != other.negative,
            multiply_magnitudes(&self.magnitude, &other.magnitude),
        )
        .checked()
    }

    /// Truncating division and remainder (the remainder has the dividend's sign); `None`
    /// for a zero divisor.
    pub fn divide(&self, other: &Self) -> Option<(Self, Self)> {
        if other.is_zero() {
            return None;
        }
        let (quotient, remainder) = divide_magnitudes(&self.magnitude, &other.magnitude);
        Some((
            Self::from_parts(self.negative != other.negative, quotient),
            Self::from_parts(self.negative, remainder),
        ))
    }

    /// `self ** exponent`; `None` when the result is too large.
    pub fn power(&self, exponent: u32) -> Option<Self> {
        if exponent == 0 {
            return Some(Self::from_u64(1));
        }
        if self.is_zero() || self.magnitude == [1] {
            let negative = self.negative && exponent % 2 == 1;
            return Some(Self::from_parts(negative, self.magnitude.clone()));
        }
        if (self.bit_length() - 1) as u64 * u64::from(exponent) > MAX_BITS as u64 {
            return None;
        }
        let mut result = Self::from_u64(1);
        let mut base = self.clone();
        let mut remaining = exponent;
        while remaining > 0 {
            if remaining & 1 == 1 {
                result = result.multiply(&base)?;
            }
            remaining >>= 1;
            if remaining > 0 {
                base = base.multiply(&base)?;
            }
        }
        Some(result)
    }

    /// `self << bits` (a negative count shifts right, rounding toward negative infinity).
    pub fn shift_left(&self, bits: i64) -> Option<Self> {
        if bits >= 0 {
            if self.is_zero() {
                return Some(Self::zero());
            }
            if bits as u64 > MAX_BITS as u64 {
                return None;
            }
            return Self::from_parts(
                self.negative,
                shift_left_limbs(&self.magnitude, bits as usize, 0),
            )
            .checked();
        }
        let bits = bits.unsigned_abs();
        if bits > MAX_BITS as u64 + 64 {
            return Some(if self.negative {
                Self::from_i64(-1)
            } else {
                Self::zero()
            });
        }
        let bits = bits as usize;
        let shifted = shift_right_limbs(&self.magnitude, bits);
        let mut result = Self::from_parts(self.negative, shifted);
        if self.negative {
            // Floor division: round the magnitude up when any discarded bit was set.
            let whole = bits / 32;
            let part = bits % 32;
            let lost = self.magnitude.iter().take(whole).any(|limb| *limb != 0)
                || (part != 0
                    && self
                        .magnitude
                        .get(whole)
                        .is_some_and(|limb| limb & ((1u32 << part) - 1) != 0));
            if lost {
                result = result.subtract(&Self::from_u64(1))?;
            }
        }
        Some(result)
    }

    fn bitwise(&self, other: &Self, op: impl Fn(u32, u32) -> u32) -> Self {
        let len = self.magnitude.len().max(other.magnitude.len()) + 1;
        let a = to_twos_complement(self, len);
        let b = to_twos_complement(other, len);
        from_twos_complement(a.iter().zip(&b).map(|(x, y)| op(*x, *y)).collect())
    }

    pub fn bit_and(&self, other: &Self) -> Self {
        self.bitwise(other, |a, b| a & b)
    }

    pub fn bit_or(&self, other: &Self) -> Self {
        self.bitwise(other, |a, b| a | b)
    }

    pub fn bit_xor(&self, other: &Self) -> Self {
        self.bitwise(other, |a, b| a ^ b)
    }

    /// `~self`, which is `-self - 1`.
    pub fn bit_not(&self) -> Self {
        self.negate()
            .subtract(&Self::from_u64(1))
            .expect("negation never overflows the cap")
    }

    /// `self` modulo 2^`bits`, as a non-negative value (`BigInt.asUintN`).
    pub fn as_uint_n(&self, bits: u64) -> Option<Self> {
        if bits == 0 {
            return Some(Self::zero());
        }
        if bits > MAX_BITS as u64 {
            return if self.negative {
                None
            } else {
                Some(self.clone())
            };
        }
        let bits = bits as usize;
        let limbs = bits.div_ceil(32);
        let mut low: Vec<u32> = self.magnitude.iter().copied().take(limbs).collect();
        if !bits.is_multiple_of(32) {
            if let Some(last) = low.get_mut(limbs - 1) {
                *last &= (1u32 << (bits % 32)) - 1;
            }
        }
        trim(&mut low);
        let low = Self::from_parts(false, low);
        if self.negative && !low.is_zero() {
            Self::from_u64(1).shift_left(bits as i64)?.subtract(&low)
        } else {
            Some(low)
        }
    }

    /// `self` wrapped into the signed `bits`-bit range (`BigInt.asIntN`).
    pub fn as_int_n(&self, bits: u64) -> Option<Self> {
        if bits == 0 {
            return Some(Self::zero());
        }
        if bits > MAX_BITS as u64 + 1 {
            return Some(self.clone());
        }
        let unsigned = self.as_uint_n(bits)?;
        let half = Self::from_u64(1).shift_left(bits as i64 - 1)?;
        if unsigned >= half {
            unsigned.subtract(&Self::from_u64(1).shift_left(bits as i64)?)
        } else {
            Some(unsigned)
        }
    }

    /// Parses digits of `radix` (2 to 36) with no sign, separators or prefix.
    pub fn parse_digits(digits: &str, radix: u32) -> Option<Self> {
        if digits.is_empty() {
            return None;
        }
        let mut magnitude: Vec<u32> = Vec::new();
        for ch in digits.chars() {
            let digit = ch.to_digit(radix)?;
            let mut carry = u64::from(digit);
            for limb in &mut magnitude {
                let cell = u64::from(*limb) * u64::from(radix) + carry;
                *limb = cell as u32;
                carry = cell >> 32;
            }
            if carry != 0 {
                magnitude.push(carry as u32);
            }
            if magnitude.len() > MAX_BITS / 32 + 1 {
                return None;
            }
        }
        trim(&mut magnitude);
        Self::from_parts(false, magnitude).checked()
    }

    /// `StringToBigInt`: optional whitespace, then a decimal integer with an optional sign or
    /// a `0x`/`0o`/`0b` literal. The empty string is zero.
    pub fn parse_string(text: &str) -> Option<Self> {
        let text = text.trim_matches(|ch: char| ch.is_whitespace() || ch == '\u{feff}');
        if text.is_empty() {
            return Some(Self::zero());
        }
        let lower = text.as_bytes();
        if lower.len() > 2 && lower[0] == b'0' {
            let radix = match lower[1] {
                b'x' | b'X' => Some(16),
                b'o' | b'O' => Some(8),
                b'b' | b'B' => Some(2),
                _ => None,
            };
            if let Some(radix) = radix {
                return Self::parse_digits(&text[2..], radix);
            }
        }
        let (negative, digits) = match text.as_bytes()[0] {
            b'-' => (true, &text[1..]),
            b'+' => (false, &text[1..]),
            _ => (false, text),
        };
        let value = Self::parse_digits(digits, 10)?;
        Some(if negative { value.negate() } else { value })
    }

    pub fn to_string_radix(&self, radix: u32) -> String {
        if self.is_zero() {
            return "0".into();
        }
        // The largest power of the radix that fits a limb, to peel several digits at a time.
        let mut chunk = radix;
        let mut chunk_digits = 1;
        while let Some(next) = chunk.checked_mul(radix) {
            chunk = next;
            chunk_digits += 1;
        }
        let mut digits = Vec::new();
        let mut rest = self.magnitude.clone();
        while !rest.is_empty() {
            let (quotient, mut remainder) = divide_small(&rest, chunk);
            rest = quotient;
            for _ in 0..chunk_digits {
                if rest.is_empty() && remainder == 0 {
                    break;
                }
                digits.push(char::from_digit(remainder % radix, radix).expect("digit"));
                remainder /= radix;
            }
        }
        if self.negative {
            digits.push('-');
        }
        digits.iter().rev().collect()
    }
}

impl PartialOrd for BigInt {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for BigInt {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self.negative, other.negative) {
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (false, false) => compare_magnitudes(&self.magnitude, &other.magnitude),
            (true, true) => compare_magnitudes(&other.magnitude, &self.magnitude),
        }
    }
}

impl fmt::Display for BigInt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_string_radix(10))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn big(text: &str) -> BigInt {
        BigInt::parse_string(text).expect("valid literal")
    }

    #[test]
    fn parses_and_prints_in_every_radix() {
        let text = "123456789012345678901234567890123456789";
        assert_eq!(big(text).to_string(), text);
        assert_eq!(big("-0").to_string(), "0");
        assert_eq!(big("0xff").to_string(), "255");
        assert_eq!(big("0b101").to_string(), "5");
        assert_eq!(big("0o17").to_string(), "15");
        assert_eq!(big("  42  ").to_string(), "42");
        assert_eq!(big("").to_string(), "0");
        assert_eq!(big("-255").to_string_radix(16), "-ff");
        assert_eq!(
            big("4294967296").to_string_radix(2),
            format!("1{}", "0".repeat(32))
        );
        assert_eq!(big("1000000000").to_string_radix(10), "1000000000");
        assert!(BigInt::parse_string("1.5").is_none());
        assert!(BigInt::parse_string("12n").is_none());
        assert!(BigInt::parse_string("0x").is_none());
        assert!(BigInt::parse_string("--1").is_none());
        assert!(BigInt::parse_string("1_000").is_none());
    }

    #[test]
    fn arithmetic_matches_u128_and_i128() {
        let values: [i128; 9] = [
            0,
            1,
            -1,
            4_294_967_295,
            4_294_967_296,
            -18_446_744_073_709_551_616,
            123_456_789_012_345_678_901,
            -98_765_432_109_876_543_210,
            u64::MAX as i128,
        ];
        let make = |value: i128| BigInt::parse_string(&value.to_string()).unwrap();
        for &a in &values {
            for &b in &values {
                assert_eq!(
                    make(a).add(&make(b)).unwrap().to_string(),
                    (a + b).to_string()
                );
                assert_eq!(
                    make(a).subtract(&make(b)).unwrap().to_string(),
                    (a - b).to_string()
                );
                if a.unsigned_abs() < 1 << 63 && b.unsigned_abs() < 1 << 63 {
                    assert_eq!(
                        make(a).multiply(&make(b)).unwrap().to_string(),
                        (a * b).to_string()
                    );
                }
                if b != 0 {
                    let (q, r) = make(a).divide(&make(b)).unwrap();
                    assert_eq!(q.to_string(), (a / b).to_string(), "{a} / {b}");
                    assert_eq!(r.to_string(), (a % b).to_string(), "{a} % {b}");
                }
                assert_eq!(make(a).cmp(&make(b)), a.cmp(&b));
            }
        }
    }

    #[test]
    fn long_division_round_trips() {
        let a = big("340282366920938463463374607431768211457123456789123456789");
        let b = big("18446744073709551629123456789");
        let (q, r) = a.divide(&b).unwrap();
        assert!(r < b);
        assert_eq!(q.multiply(&b).unwrap().add(&r).unwrap(), a);
        let huge = BigInt::from_u64(7).power(300).unwrap();
        let divisor = BigInt::from_u64(3).power(150).unwrap();
        let (q, r) = huge.divide(&divisor).unwrap();
        assert_eq!(q.multiply(&divisor).unwrap().add(&r).unwrap(), huge);
    }

    #[test]
    fn powers_shifts_and_the_size_cap() {
        assert_eq!(
            BigInt::from_u64(2).power(100).unwrap().to_string(),
            "1267650600228229401496703205376"
        );
        assert_eq!(big("-3").power(3).unwrap().to_string(), "-27");
        assert_eq!(big("-1").power(1_000_001).unwrap().to_string(), "-1");
        assert!(BigInt::from_u64(2).power(MAX_BITS as u32 + 5).is_none());
        assert!(BigInt::from_u64(3).power(u32::MAX).is_none());
        assert_eq!(
            BigInt::from_u64(1).shift_left(70).unwrap().to_string(),
            "1180591620717411303424"
        );
        assert_eq!(big("-5").shift_left(-1).unwrap().to_string(), "-3");
        assert_eq!(big("5").shift_left(-1).unwrap().to_string(), "2");
        assert_eq!(big("-1").shift_left(-1000).unwrap().to_string(), "-1");
        assert!(BigInt::from_u64(1)
            .shift_left(MAX_BITS as i64 * 2)
            .is_none());
    }

    #[test]
    fn bitwise_operations_use_twos_complement() {
        assert_eq!(big("-6").bit_and(&big("3")).to_string(), "2");
        assert_eq!(big("-6").bit_and(&big("-3")).to_string(), "-8");
        assert_eq!(big("-6").bit_or(&big("3")).to_string(), "-5");
        assert_eq!(big("-6").bit_xor(&big("3")).to_string(), "-7");
        assert_eq!(big("5").bit_not().to_string(), "-6");
        assert_eq!(big("-1").bit_not().to_string(), "0");
        let wide = big("18446744073709551616");
        assert_eq!(wide.bit_and(&big("-1")), wide);
    }

    #[test]
    fn as_int_n_and_as_uint_n_wrap() {
        assert_eq!(big("-1").as_uint_n(8).unwrap().to_string(), "255");
        assert_eq!(big("256").as_uint_n(8).unwrap().to_string(), "0");
        assert_eq!(big("255").as_int_n(8).unwrap().to_string(), "-1");
        assert_eq!(big("128").as_int_n(8).unwrap().to_string(), "-128");
        assert_eq!(big("127").as_int_n(8).unwrap().to_string(), "127");
        assert_eq!(big("-129").as_int_n(8).unwrap().to_string(), "127");
        assert_eq!(
            big("18446744073709551615")
                .as_int_n(64)
                .unwrap()
                .to_string(),
            "-1"
        );
        assert_eq!(big("5").as_uint_n(0).unwrap().to_string(), "0");
        assert_eq!(big("-1").as_uint_n(64).unwrap().to_u64_wrapping(), u64::MAX);
        assert_eq!(big("-2").to_i64_wrapping(), -2);
    }

    #[test]
    fn float_conversions_round_correctly() {
        assert_eq!(big("9007199254740993").to_f64(), 9_007_199_254_740_992.0);
        assert_eq!(big("9007199254740995").to_f64(), 9_007_199_254_740_996.0);
        assert_eq!(
            BigInt::from_u64(1).shift_left(200).unwrap().to_f64(),
            2f64.powi(200)
        );
        assert_eq!(
            BigInt::from_u64(1).shift_left(2000).unwrap().to_f64(),
            f64::INFINITY
        );
        assert_eq!(big("-12").to_f64(), -12.0);
        assert_eq!(
            BigInt::from_f64(1e21).unwrap().to_string(),
            "1000000000000000000000"
        );
        assert_eq!(BigInt::from_f64(-0.0).unwrap().to_string(), "0");
        assert!(BigInt::from_f64(1.5).is_none());
        assert!(BigInt::from_f64(f64::NAN).is_none());
        assert_eq!(big("3").compare_number(3.5), Some(Ordering::Less));
        assert_eq!(big("4").compare_number(3.5), Some(Ordering::Greater));
        assert_eq!(big("-4").compare_number(-3.5), Some(Ordering::Less));
        assert_eq!(big("3").compare_number(3.0), Some(Ordering::Equal));
        assert_eq!(big("3").compare_number(f64::NAN), None);
        assert_eq!(big("3").compare_number(f64::INFINITY), Some(Ordering::Less));
    }
}
