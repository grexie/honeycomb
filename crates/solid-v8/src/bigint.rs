//! Pure-Rust arbitrary-precision signed `BigInt` (ES2020) for `solid-v8` (zero dependencies).
//! Supports 256-bit+ cryptography (secp256k1 / `@noble/curves`, keccak, EVM uint256, etc.).

use std::cmp::Ordering;

/// Arbitrary-precision signed integer stored as sign + little-endian base-2^32 limbs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsBigInt {
    pub neg: bool,
    pub limbs: Vec<u32>,
}

impl JsBigInt {
    pub fn zero() -> Self {
        Self { neg: false, limbs: Vec::new() }
    }

    pub fn from_i64(v: i64) -> Self {
        if v == 0 {
            return Self::zero();
        }
        let neg = v < 0;
        let mag = v.unsigned_abs();
        let mut limbs = vec![mag as u32];
        let hi = (mag >> 32) as u32;
        if hi != 0 {
            limbs.push(hi);
        }
        Self { neg, limbs }
    }

    pub fn from_u64(v: u64) -> Self {
        if v == 0 {
            return Self::zero();
        }
        let mut limbs = vec![v as u32];
        let hi = (v >> 32) as u32;
        if hi != 0 {
            limbs.push(hi);
        }
        Self { neg: false, limbs }
    }

    pub fn from_f64(n: f64) -> Self {
        if !n.is_finite() || n == 0.0 {
            return Self::zero();
        }
        let t = n.trunc();
        if t >= (i64::MIN as f64) && t < (i64::MAX as f64) {
            return Self::from_i64(t as i64);
        }
        Self::parse(&format!("{t:.0}")).unwrap_or_else(Self::zero)
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let mut s = raw.trim().trim_end_matches('n');
        let mut neg = false;
        if let Some(rest) = s.strip_prefix('-') {
            neg = true;
            s = rest.trim();
        } else if let Some(rest) = s.strip_prefix('+') {
            s = rest.trim();
        }
        let (radix, digits) = if let Some(r) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
            (16u32, r)
        } else if let Some(r) = s.strip_prefix("0b").or_else(|| s.strip_prefix("0B")) {
            (2u32, r)
        } else if let Some(r) = s.strip_prefix("0o").or_else(|| s.strip_prefix("0O")) {
            (8u32, r)
        } else {
            (10u32, s)
        };
        if digits.is_empty() {
            return Some(Self::zero());
        }
        let mut acc = Self::zero();
        for ch in digits.chars() {
            if ch == '_' {
                continue;
            }
            let d = ch.to_digit(radix)?;
            acc.mul_u32_in_place(radix);
            acc.add_u32_in_place(d);
        }
        acc.neg = neg && !acc.is_zero();
        acc.normalize();
        Some(acc)
    }

    #[inline]
    pub fn is_zero(&self) -> bool {
        self.limbs.is_empty()
    }

    fn normalize(&mut self) {
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
        if self.limbs.is_empty() {
            self.neg = false;
        }
    }

    fn mul_u32_in_place(&mut self, m: u32) {
        if self.is_zero() || m == 1 {
            return;
        }
        if m == 0 {
            self.limbs.clear();
            self.neg = false;
            return;
        }
        let mut carry = 0u64;
        for limb in &mut self.limbs {
            let prod = (*limb as u64) * (m as u64) + carry;
            *limb = prod as u32;
            carry = prod >> 32;
        }
        if carry != 0 {
            self.limbs.push(carry as u32);
        }
    }

    fn add_u32_in_place(&mut self, a: u32) {
        if a == 0 {
            return;
        }
        let mut carry = a as u64;
        for limb in &mut self.limbs {
            let sum = (*limb as u64) + carry;
            *limb = sum as u32;
            carry = sum >> 32;
            if carry == 0 {
                break;
            }
        }
        if carry != 0 {
            self.limbs.push(carry as u32);
        }
    }

    fn cmp_mag(a: &[u32], b: &[u32]) -> Ordering {
        if a.len() != b.len() {
            return a.len().cmp(&b.len());
        }
        for i in (0..a.len()).rev() {
            if a[i] != b[i] {
                return a[i].cmp(&b[i]);
            }
        }
        Ordering::Equal
    }

    fn add_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
        let n = a.len().max(b.len());
        let mut out = Vec::with_capacity(n + 1);
        let mut carry = 0u64;
        for i in 0..n {
            let av = *a.get(i).unwrap_or(&0) as u64;
            let bv = *b.get(i).unwrap_or(&0) as u64;
            let s = av + bv + carry;
            out.push(s as u32);
            carry = s >> 32;
        }
        if carry != 0 {
            out.push(carry as u32);
        }
        out
    }

    /// Requires `|a| >= |b|`.
    fn sub_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
        let mut out = Vec::with_capacity(a.len());
        let mut borrow = 0i64;
        for i in 0..a.len() {
            let av = a[i] as i64;
            let bv = *b.get(i).unwrap_or(&0) as i64;
            let mut diff = av - bv - borrow;
            if diff < 0 {
                diff += 1i64 << 32;
                borrow = 1;
            } else {
                borrow = 0;
            }
            out.push(diff as u32);
        }
        while out.last() == Some(&0) {
            out.pop();
        }
        out
    }

    pub fn neg(&self) -> Self {
        if self.is_zero() {
            Self::zero()
        } else {
            Self {
                neg: !self.neg,
                limbs: self.limbs.clone(),
            }
        }
    }

    pub fn add(&self, rhs: &Self) -> Self {
        if self.neg == rhs.neg {
            let mut r = Self {
                neg: self.neg,
                limbs: Self::add_mag(&self.limbs, &rhs.limbs),
            };
            r.normalize();
            r
        } else {
            match Self::cmp_mag(&self.limbs, &rhs.limbs) {
                Ordering::Equal => Self::zero(),
                Ordering::Greater => {
                    let mut r = Self {
                        neg: self.neg,
                        limbs: Self::sub_mag(&self.limbs, &rhs.limbs),
                    };
                    r.normalize();
                    r
                }
                Ordering::Less => {
                    let mut r = Self {
                        neg: rhs.neg,
                        limbs: Self::sub_mag(&rhs.limbs, &self.limbs),
                    };
                    r.normalize();
                    r
                }
            }
        }
    }

    pub fn sub(&self, rhs: &Self) -> Self {
        self.add(&rhs.neg())
    }

    pub fn mul(&self, rhs: &Self) -> Self {
        if self.is_zero() || rhs.is_zero() {
            return Self::zero();
        }
        let mut out = vec![0u32; self.limbs.len() + rhs.limbs.len()];
        for (i, &a) in self.limbs.iter().enumerate() {
            let mut carry = 0u64;
            for (j, &b) in rhs.limbs.iter().enumerate() {
                let prod = (a as u64) * (b as u64) + (out[i + j] as u64) + carry;
                out[i + j] = prod as u32;
                carry = prod >> 32;
            }
            if carry != 0 {
                out[i + rhs.limbs.len()] = carry as u32;
            }
        }
        let mut r = Self {
            neg: self.neg ^ rhs.neg,
            limbs: out,
        };
        r.normalize();
        r
    }

    pub fn bit_len(&self) -> usize {
        match self.limbs.last() {
            None => 0,
            Some(&top) => (self.limbs.len() - 1) * 32 + (32 - top.leading_zeros() as usize),
        }
    }

    fn get_bit(&self, bit: usize) -> bool {
        let limb = bit / 32;
        let off = bit % 32;
        self.limbs.get(limb).map(|&v| ((v >> off) & 1) != 0).unwrap_or(false)
    }

    fn set_bit(&mut self, bit: usize) {
        let limb = bit / 32;
        let off = bit % 32;
        if limb >= self.limbs.len() {
            self.limbs.resize(limb + 1, 0);
        }
        self.limbs[limb] |= 1u32 << off;
    }

    pub fn div_rem(&self, rhs: &Self) -> Option<(Self, Self)> {
        if rhs.is_zero() {
            return None;
        }
        if self.is_zero() {
            return Some((Self::zero(), Self::zero()));
        }
        let abs_rhs = Self {
            neg: false,
            limbs: rhs.limbs.clone(),
        };
        if Self::cmp_mag(&self.limbs, &rhs.limbs) == Ordering::Less {
            return Some((Self::zero(), self.clone()));
        }
        let mut q = Self::zero();
        let mut rem = Self::zero();
        for bit in (0..self.bit_len()).rev() {
            rem = rem.shl_usize(1);
            if self.get_bit(bit) {
                rem.set_bit(0);
            }
            if Self::cmp_mag(&rem.limbs, &abs_rhs.limbs) != Ordering::Less {
                rem.limbs = Self::sub_mag(&rem.limbs, &abs_rhs.limbs);
                rem.normalize();
                q.set_bit(bit);
            }
        }
        q.neg = (self.neg ^ rhs.neg) && !q.is_zero();
        q.normalize();
        rem.neg = self.neg && !rem.is_zero();
        rem.normalize();
        Some((q, rem))
    }

    pub fn pow(&self, exp: &Self) -> Self {
        if exp.neg || exp.is_zero() {
            return Self::from_i64(1);
        }
        let mut result = Self::from_i64(1);
        let mut base = self.clone();
        let bits = exp.bit_len().min(65536);
        for bit in 0..bits {
            if exp.get_bit(bit) {
                result = result.mul(&base);
            }
            if bit + 1 < bits {
                base = base.mul(&base);
            }
        }
        result
    }

    fn shl_usize(&self, bits: usize) -> Self {
        if self.is_zero() || bits == 0 {
            return self.clone();
        }
        let word_shift = bits / 32;
        let bit_shift = bits % 32;
        let mut out = vec![0u32; word_shift + self.limbs.len() + 1];
        if bit_shift == 0 {
            for (i, &v) in self.limbs.iter().enumerate() {
                out[i + word_shift] = v;
            }
        } else {
            let mut carry = 0u32;
            for (i, &v) in self.limbs.iter().enumerate() {
                out[i + word_shift] = (v << bit_shift) | carry;
                carry = v >> (32 - bit_shift);
            }
            if carry != 0 {
                out[self.limbs.len() + word_shift] = carry;
            }
        }
        let mut r = Self {
            neg: self.neg,
            limbs: out,
        };
        r.normalize();
        r
    }

    fn shr_usize(&self, bits: usize) -> Self {
        if self.is_zero() || bits == 0 {
            return self.clone();
        }
        let word_shift = bits / 32;
        let bit_shift = bits % 32;
        if word_shift >= self.limbs.len() {
            return if self.neg { Self::from_i64(-1) } else { Self::zero() };
        }
        let mut had_dropped_bits = false;
        if self.neg {
            for &w in &self.limbs[..word_shift] {
                if w != 0 {
                    had_dropped_bits = true;
                    break;
                }
            }
            if bit_shift > 0 && (self.limbs[word_shift] & ((1u32 << bit_shift) - 1)) != 0 {
                had_dropped_bits = true;
            }
        }
        let new_len = self.limbs.len() - word_shift;
        let mut out = vec![0u32; new_len];
        if bit_shift == 0 {
            out.copy_from_slice(&self.limbs[word_shift..]);
        } else {
            for i in 0..new_len {
                let lo = self.limbs[i + word_shift] >> bit_shift;
                let hi = self
                    .limbs
                    .get(i + word_shift + 1)
                    .map(|&v| v << (32 - bit_shift))
                    .unwrap_or(0);
                out[i] = lo | hi;
            }
        }
        let mut r = Self {
            neg: self.neg,
            limbs: out,
        };
        r.normalize();
        if self.neg && had_dropped_bits {
            r = r.sub(&Self::from_i64(1));
        }
        r
    }

    pub fn shl(&self, rhs: &Self) -> Self {
        let n = rhs.to_i64_saturating();
        if n >= 0 {
            self.shl_usize((n as usize).min(65536))
        } else {
            self.shr_usize((n.unsigned_abs() as usize).min(65536))
        }
    }

    pub fn shr(&self, rhs: &Self) -> Self {
        let n = rhs.to_i64_saturating();
        if n >= 0 {
            self.shr_usize((n as usize).min(65536))
        } else {
            self.shl_usize((n.unsigned_abs() as usize).min(65536))
        }
    }

    /// Two's complement representation of length `len` limbs (sign-extended).
    fn to_twos_complement(&self, len: usize) -> Vec<u32> {
        let mut out = vec![0u32; len];
        for i in 0..len {
            out[i] = *self.limbs.get(i).unwrap_or(&0);
        }
        if self.neg {
            let mut carry = 1u64;
            for v in &mut out {
                let inv = (!*v) as u64 + carry;
                *v = inv as u32;
                carry = inv >> 32;
            }
        }
        out
    }

    fn from_twos_complement(mut words: Vec<u32>, neg: bool) -> Self {
        if neg {
            let mut carry = 1u64;
            for v in &mut words {
                let inv = (!*v) as u64 + carry;
                *v = inv as u32;
                carry = inv >> 32;
            }
        }
        let mut r = Self { neg, limbs: words };
        r.normalize();
        r
    }

    pub fn bitand(&self, rhs: &Self) -> Self {
        let len = self.limbs.len().max(rhs.limbs.len()) + 1;
        let a = self.to_twos_complement(len);
        let b = rhs.to_twos_complement(len);
        let out: Vec<u32> = a.iter().zip(&b).map(|(x, y)| x & y).collect();
        Self::from_twos_complement(out, self.neg && rhs.neg)
    }

    pub fn bitor(&self, rhs: &Self) -> Self {
        let len = self.limbs.len().max(rhs.limbs.len()) + 1;
        let a = self.to_twos_complement(len);
        let b = rhs.to_twos_complement(len);
        let out: Vec<u32> = a.iter().zip(&b).map(|(x, y)| x | y).collect();
        Self::from_twos_complement(out, self.neg || rhs.neg)
    }

    pub fn bitxor(&self, rhs: &Self) -> Self {
        let len = self.limbs.len().max(rhs.limbs.len()) + 1;
        let a = self.to_twos_complement(len);
        let b = rhs.to_twos_complement(len);
        let out: Vec<u32> = a.iter().zip(&b).map(|(x, y)| x ^ y).collect();
        Self::from_twos_complement(out, self.neg ^ rhs.neg)
    }

    pub fn bitnot(&self) -> Self {
        // ~x === -(x + 1)
        self.add(&Self::from_i64(1)).neg()
    }

    pub fn as_uint_n(&self, bits: usize) -> Self {
        if bits == 0 {
            return Self::zero();
        }
        let words_needed = (bits + 31) / 32;
        let mut w = self.to_twos_complement(words_needed);
        let rem = bits % 32;
        if rem != 0 {
            if let Some(last) = w.last_mut() {
                *last &= (1u32 << rem) - 1;
            }
        }
        let mut r = Self { neg: false, limbs: w };
        r.normalize();
        r
    }

    pub fn as_int_n(&self, bits: usize) -> Self {
        if bits == 0 {
            return Self::zero();
        }
        let u = self.as_uint_n(bits);
        if u.get_bit(bits - 1) {
            let pow2 = Self::from_i64(1).shl_usize(bits);
            u.sub(&pow2)
        } else {
            u
        }
    }

    pub fn to_i64_saturating(&self) -> i64 {
        let lo = *self.limbs.first().unwrap_or(&0) as u64;
        let hi = *self.limbs.get(1).unwrap_or(&0) as u64;
        let mag = lo | (hi << 32);
        if self.limbs.len() > 2 || mag > i64::MAX as u64 {
            if self.neg { i64::MIN } else { i64::MAX }
        } else if self.neg {
            -(mag as i64)
        } else {
            mag as i64
        }
    }

    pub fn to_f64(&self) -> f64 {
        if self.is_zero() {
            return 0.0;
        }
        let mut v = 0.0f64;
        for &limb in self.limbs.iter().rev() {
            v = v * 4294967296.0 + (limb as f64);
        }
        if self.neg { -v } else { v }
    }

    pub fn to_string_radix(&self, radix: u32) -> String {
        if self.is_zero() {
            return "0".to_string();
        }
        let r = radix.clamp(2, 36);
        let mut tmp = self.limbs.clone();
        let mut digits = Vec::new();
        while !tmp.is_empty() {
            let mut rem = 0u64;
            for limb in tmp.iter_mut().rev() {
                let cur = (rem << 32) | (*limb as u64);
                *limb = (cur / r as u64) as u32;
                rem = cur % r as u64;
            }
            while tmp.last() == Some(&0) {
                tmp.pop();
            }
            let d = rem as u8;
            digits.push(if d < 10 { (b'0' + d) as char } else { (b'a' + d - 10) as char });
        }
        if self.neg {
            digits.push('-');
        }
        digits.into_iter().rev().collect()
    }
}

impl Ord for JsBigInt {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self.neg, other.neg) {
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => Self::cmp_mag(&self.limbs, &other.limbs),
            (true, true) => Self::cmp_mag(&other.limbs, &self.limbs),
        }
    }
}

impl PartialOrd for JsBigInt {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
