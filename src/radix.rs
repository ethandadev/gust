//! Exact shortest-roundtrip formatting of binary64 numbers in arbitrary bases.
//! All comparisons are integer comparisons; floating point logarithms only seed
//! an exponent estimate which is corrected exactly.
use std::cmp::Ordering;

#[derive(Clone, Eq, PartialEq, Debug)]
struct Nat(Vec<u32>);
impl Nat {
    fn zero() -> Self {
        Self(vec![])
    }
    fn one() -> Self {
        Self(vec![1])
    }
    fn from_u64(x: u64) -> Self {
        let mut v = Self(vec![x as u32, (x >> 32) as u32]);
        v.trim();
        v
    }
    fn trim(&mut self) {
        while self.0.last() == Some(&0) {
            self.0.pop();
        }
    }
    fn bits(&self) -> usize {
        self.0.last().map_or(0, |x| {
            (self.0.len() - 1) * 32 + 32 - x.leading_zeros() as usize
        })
    }
    fn shl(&self, n: usize) -> Self {
        if self.0.is_empty() {
            return Self::zero();
        }
        let mut v = vec![0; n / 32];
        let mut c = 0u64;
        for &a in &self.0 {
            let z = ((a as u64) << (n % 32)) | c;
            v.push(z as u32);
            c = z >> 32;
        }
        if c != 0 {
            v.push(c as u32)
        }
        Self(v)
    }
    fn shr1(&self) -> Self {
        let mut v = self.0.clone();
        let mut c = 0;
        for a in v.iter_mut().rev() {
            let n = *a & 1;
            *a = (*a >> 1) | (c << 31);
            c = n;
        }
        let mut z = Self(v);
        z.trim();
        z
    }
    fn add(&self, b: &Self) -> Self {
        let mut v = Vec::new();
        let mut c = 0u64;
        for i in 0..self.0.len().max(b.0.len()) {
            let z = self.0.get(i).copied().unwrap_or(0) as u64
                + b.0.get(i).copied().unwrap_or(0) as u64
                + c;
            v.push(z as u32);
            c = z >> 32;
        }
        if c != 0 {
            v.push(c as u32)
        }
        Self(v)
    }
    fn sub(&self, b: &Self) -> Self {
        debug_assert!(self >= b);
        let mut v = self.0.clone();
        let mut borrow = 0i64;
        for (i, a) in v.iter_mut().enumerate() {
            let z = *a as i64 - b.0.get(i).copied().unwrap_or(0) as i64 - borrow;
            *a = z as u32;
            borrow = (z < 0) as i64;
        }
        let mut z = Self(v);
        z.trim();
        z
    }
    fn mul_small(&self, b: u32) -> Self {
        let mut v = Vec::new();
        let mut c = 0u64;
        for &a in &self.0 {
            let z = a as u64 * b as u64 + c;
            v.push(z as u32);
            c = z >> 32;
        }
        if c != 0 {
            v.push(c as u32)
        }
        let mut z = Self(v);
        z.trim();
        z
    }
    fn mul(&self, b: &Self) -> Self {
        let mut out = Self::zero();
        for (i, &v) in b.0.iter().enumerate() {
            out = out.add(&self.mul_small(v).shl(i * 32));
        }
        out
    }
    fn pow(radix: u32, n: usize) -> Self {
        let mut x = Self::one();
        for _ in 0..n {
            x = x.mul_small(radix)
        }
        x
    }
    fn div_rem(&self, d: &Self) -> (Self, Self) {
        assert!(!d.0.is_empty());
        let mut rem = self.clone();
        let mut q = Self::zero();
        if rem < *d {
            return (q, rem);
        }
        let mut shift = rem.bits() - d.bits();
        let mut divisor = d.shl(shift);
        q.0.resize(shift / 32 + 1, 0);
        loop {
            if rem >= divisor {
                rem = rem.sub(&divisor);
                q.0[shift / 32] |= 1 << (shift % 32);
            }
            if shift == 0 {
                break;
            }
            shift -= 1;
            divisor = divisor.shr1();
        }
        q.trim();
        (q, rem)
    }
    fn div_small(&self, d: u32) -> (Self, u32) {
        let mut v = self.0.clone();
        let mut r = 0u64;
        for a in v.iter_mut().rev() {
            let n = (r << 32) | *a as u64;
            *a = (n / d as u64) as u32;
            r = n % d as u64;
        }
        let mut z = Self(v);
        z.trim();
        (z, r as u32)
    }
    fn digits(&self, r: u32) -> String {
        let mut n = self.clone();
        let mut b = Vec::new();
        while !n.0.is_empty() {
            let (q, d) = n.div_small(r);
            b.push(b"0123456789abcdefghijklmnopqrstuvwxyz"[d as usize]);
            n = q;
        }
        b.reverse();
        String::from_utf8(b).unwrap()
    }
}
impl Ord for Nat {
    fn cmp(&self, b: &Self) -> Ordering {
        self.0
            .len()
            .cmp(&b.0.len())
            .then_with(|| self.0.iter().rev().cmp(b.0.iter().rev()))
    }
}
impl PartialOrd for Nat {
    fn partial_cmp(&self, b: &Self) -> Option<Ordering> {
        Some(self.cmp(b))
    }
}

// Integer X such that the finite nonnegative float equals X * 2^-1075.
fn scaled(bits: u64) -> Nat {
    let e = ((bits >> 52) & 2047) as usize;
    let fraction = bits & ((1u64 << 52) - 1);
    if e == 0 {
        Nat::from_u64(fraction).shl(1)
    } else {
        Nat::from_u64(fraction | (1u64 << 52)).shl(e)
    }
}
fn cmp_power(x: &Nat, radix: u32, p: i32) -> Ordering {
    let unit = Nat::one().shl(1075);
    if p >= 0 {
        x.cmp(&unit.mul(&Nat::pow(radix, p as usize)))
    } else {
        x.mul(&Nat::pow(radix, (-p) as usize)).cmp(&unit)
    }
}

/// Return the ECMAScript shortest representation in the given radix.
pub(crate) fn number_to_radix(value: f64, radix: u32) -> String {
    assert!((2..=36).contains(&radix));
    if value.is_nan() {
        return "NaN".into();
    }
    if value == f64::INFINITY {
        return "Infinity".into();
    }
    if value == f64::NEG_INFINITY {
        return "-Infinity".into();
    }
    if value == 0.0 {
        return "0".into();
    }
    let negative = value.is_sign_negative();
    let x = value.abs();
    let bits = x.to_bits();
    let v = scaled(bits);
    let lo = v.add(&scaled(bits - 1)).shr1();
    let next = if bits == 0x7fefffffffffffff {
        Nat::one().shl(2099)
    } else {
        scaled(bits + 1)
    };
    let hi = v.add(&next).shr1();
    let inclusive = bits & 1 == 0;
    let unit = Nat::one().shl(1075);
    let mut n = (x.log(radix as f64).floor() as i32) + 1;
    while cmp_power(&v, radix, n - 1) == Ordering::Less {
        n -= 1
    }
    while cmp_power(&v, radix, n) != Ordering::Less {
        n += 1
    }
    let mut lower = Nat::one();
    for k in 1usize.. {
        let upper = lower.mul_small(radix).sub(&Nat::one());
        // (significand, radix point position, error numerator, error denominator)
        let mut best: Option<(Nat, i32, Nat, Nat)> = None;
        for exponent in (n - 1)..=(n + 1) {
            let q = exponent - k as i32;
            let power = Nat::pow(radix, q.unsigned_abs() as usize);
            let (numerator, denominator) = if q >= 0 {
                (v.clone(), unit.mul(&power))
            } else {
                (v.mul(&power), unit.clone())
            };
            let (floor, _) = numerator.div_rem(&denominator);
            for mut s in [floor.clone(), floor.add(&Nat::one())] {
                if s < lower {
                    s = lower.clone()
                }
                if s > upper {
                    s = upper.clone()
                }
                let (candidate, low, high, den) = if q >= 0 {
                    (s.mul(&power).mul(&unit), lo.clone(), hi.clone(), Nat::one())
                } else {
                    (s.mul(&unit), lo.mul(&power), hi.mul(&power), power.clone())
                };
                let l = candidate.cmp(&low);
                let h = candidate.cmp(&high);
                if l == Ordering::Less
                    || h == Ordering::Greater
                    || (!inclusive && (l == Ordering::Equal || h == Ordering::Equal))
                {
                    continue;
                }
                let target = v.mul(&den);
                let err = if candidate >= target {
                    candidate.sub(&target)
                } else {
                    target.sub(&candidate)
                };
                let replace = match &best {
                    None => true,
                    Some((old, _, e, d)) => {
                        let a = err.mul(d);
                        let b = e.mul(&den);
                        a < b
                            || (a == b
                                && s.0.first().copied().unwrap_or(0) % 2 == 0
                                && old.0.first().copied().unwrap_or(0) % 2 != 0)
                    }
                };
                if replace {
                    best = Some((s, exponent, err, den));
                }
            }
        }
        if let Some((s, exponent, _, _)) = best {
            let digits = s.digits(radix);
            let mut out = if radix == 10 && (exponent > 21 || exponent <= -6) {
                let mut v = digits[..1].to_owned();
                if digits.len() > 1 {
                    v.push('.');
                    v.push_str(&digits[1..]);
                }
                v.push('e');
                let e = exponent - 1;
                if e >= 0 {
                    v.push('+');
                }
                v.push_str(&e.to_string());
                v
            } else if exponent <= 0 {
                format!("0.{}{}", "0".repeat((-exponent) as usize), digits)
            } else if exponent as usize >= digits.len() {
                format!("{}{}", digits, "0".repeat(exponent as usize - digits.len()))
            } else {
                format!(
                    "{}.{}",
                    &digits[..exponent as usize],
                    &digits[exponent as usize..]
                )
            };
            if negative {
                out.insert(0, '-');
            }
            return out;
        }
        lower = lower.mul_small(radix);
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::number_to_radix as f;
    #[test]
    fn basic() {
        assert_eq!(f(255.0, 16), "ff");
        assert_eq!(f(0.5, 2), "0.1");
        assert_eq!(f(0.1, 10), "0.1");
        assert_eq!(f(1e21, 10), "1e+21");
        assert_eq!(f(1e-7, 10), "1e-7");
        assert_eq!(f(-0.0, 2), "0");
        assert_eq!(f(f64::INFINITY, 36), "Infinity");
    }
    #[test]
    fn extremes() {
        assert_eq!(f(f64::from_bits(1), 2), format!("0.{}1", "0".repeat(1073)));
        assert_eq!(
            f(f64::MAX, 2),
            format!("{}{}", "1".repeat(53), "0".repeat(971))
        );
        assert_eq!(f(f64::from_bits(1), 10), "5e-324");
    }
}
