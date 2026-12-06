//! 10 進数と 2 進数の変換に使う最小限の多倍長の符号無し整数。
//!
//! 80 ビットの long double の正確な 10 進表記 (最大で 1 万 6 千ビット程度) と、
//! 10 進数の文字列から long double への正確な丸めに使う。速さよりも単純さを優先する
//! (よく使う範囲は呼び出し側が `u64` / `u128` で処理する)。

use std::cmp::Ordering;

/// 32 ビットの語の並び (下位が先)。上位の 0 の語は持たない (0 は空)。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BigUint(Vec<u32>);

impl BigUint {
    pub fn from_u128(v: u128) -> Self {
        let mut n = BigUint((0..4).map(|i| (v >> (32 * i)) as u32).collect());
        n.trim();
        n
    }

    /// ASCII の 10 進数字の列から作る。
    pub fn from_digits(digits: &[u8]) -> Self {
        let mut n = BigUint(Vec::with_capacity(digits.len() / 9 + 1));
        for chunk in digits.chunks(9) {
            let mut v = 0u32;
            for &d in chunk {
                v = v * 10 + u32::from(d - b'0');
            }
            n.mul_add_small(10u32.pow(chunk.len() as u32), v);
        }
        n
    }

    fn trim(&mut self) {
        while self.0.last() == Some(&0) {
            self.0.pop();
        }
    }

    pub fn is_zero(&self) -> bool {
        self.0.is_empty()
    }

    /// ビット長 (0 なら 0)。
    pub fn bit_len(&self) -> u64 {
        match self.0.last() {
            Some(&top) => self.0.len() as u64 * 32 - u64::from(top.leading_zeros()),
            None => 0,
        }
    }

    /// `bit` 番目より下 (`bit` 番目を含まない) に立っているビットがあるか。
    pub fn any_below(&self, bit: u64) -> bool {
        let word = (bit / 32) as usize;
        let full = word.min(self.0.len());
        if self.0[..full].iter().any(|&w| w != 0) {
            return true;
        }
        let rem = bit % 32;
        rem != 0 && self.0.get(word).is_some_and(|&w| w & ((1 << rem) - 1) != 0)
    }

    /// `self × k + add`。
    pub fn mul_add_small(&mut self, k: u32, add: u32) {
        let mut carry = u64::from(add);
        for w in &mut self.0 {
            let v = u64::from(*w) * u64::from(k) + carry;
            *w = v as u32;
            carry = v >> 32;
        }
        if carry != 0 {
            self.0.push(carry as u32);
        }
    }

    /// `self × 10^n`。
    pub fn mul_pow10(&mut self, mut n: u64) {
        while n >= 9 {
            self.mul_add_small(1_000_000_000, 0);
            n -= 9;
        }
        self.mul_add_small(10u32.pow(n as u32), 0);
    }

    /// `self × 2^bits`。
    pub fn shl(&mut self, bits: u64) {
        if self.is_zero() {
            return;
        }
        let words = (bits / 32) as usize;
        let bits = (bits % 32) as u32;
        if bits != 0 {
            let mut carry = 0;
            for w in &mut self.0 {
                let v = *w;
                *w = v << bits | carry;
                carry = v >> (32 - bits);
            }
            if carry != 0 {
                self.0.push(carry);
            }
        }
        self.0.splice(0..0, std::iter::repeat_n(0, words));
    }

    /// `self ÷ 2^bits` (切り捨て)。
    pub fn shr(&mut self, bits: u64) {
        let words = (bits / 32) as usize;
        if words >= self.0.len() {
            self.0.clear();
            return;
        }
        self.0.drain(..words);
        let bits = (bits % 32) as u32;
        if bits != 0 {
            let mut carry = 0;
            for w in self.0.iter_mut().rev() {
                let v = *w;
                *w = v >> bits | carry;
                carry = v << (32 - bits);
            }
        }
        self.trim();
    }

    /// 上位 128 ビットと、その位置 (`self ≈ 戻り値 × 2^shift`)、
    /// それより下に立っているビットがあるか。
    pub fn top_u128(&self) -> (u128, i64, bool) {
        let shift = self.bit_len().saturating_sub(128);
        let mut t = self.clone();
        t.shr(shift);
        let v =
            t.0.iter()
                .enumerate()
                .fold(0u128, |v, (i, &w)| v | u128::from(w) << (32 * i));
        (v, shift as i64, self.any_below(shift))
    }

    /// `self -= other` (`self >= other` であること)。
    pub fn sub_assign(&mut self, other: &Self) {
        let mut borrow = 0i64;
        for (i, w) in self.0.iter_mut().enumerate() {
            let v = i64::from(*w) - i64::from(other.0.get(i).copied().unwrap_or(0)) - borrow;
            *w = v as u32;
            borrow = i64::from(v < 0);
        }
        debug_assert_eq!(borrow, 0);
        self.trim();
    }
}

impl PartialOrd for BigUint {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for BigUint {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0
            .len()
            .cmp(&other.0.len())
            .then_with(|| self.0.iter().rev().cmp(other.0.iter().rev()))
    }
}

/// `num ÷ den` の商 (2^128 未満であること) と、余りが 0 でないか。
pub fn div_u128(mut num: BigUint, den: &BigUint) -> (u128, bool) {
    let mut q = 0u128;
    let mut shifted = den.clone();
    shifted.shl(127);
    for i in (0..128).rev() {
        if num >= shifted {
            num.sub_assign(&shifted);
            q |= 1 << i;
        }
        shifted.shr(1);
    }
    (q, !num.is_zero())
}
