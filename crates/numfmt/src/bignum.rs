//! seq の bignum.rs の複製 (numfmt で使う部分だけ。共通化の候補)。
//!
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

    /// `bit` 番目のビットが立っているか。
    pub fn bit(&self, bit: u64) -> bool {
        let word = (bit / 32) as usize;
        self.0.get(word).is_some_and(|w| w >> (bit % 32) & 1 == 1)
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

    /// 下位 `bits` ビットだけを残す (`self mod 2^bits`)。
    pub fn truncate_bits(&mut self, bits: u64) {
        let words = (bits / 32) as usize;
        let rem = (bits % 32) as u32;
        if words >= self.0.len() {
            return;
        }
        self.0.truncate(words + 1);
        if rem == 0 {
            self.0.pop();
        } else {
            self.0[words] &= (1 << rem) - 1;
        }
        self.trim();
    }

    /// `bits` ビット目から上 (`self >> bits`) の下位 64 ビット。
    pub fn high_u64(&self, bits: u64) -> u64 {
        let word = (bits / 32) as usize;
        let get = |i: usize| u128::from(self.0.get(word + i).copied().unwrap_or(0));
        let v = get(0) | get(1) << 32 | get(2) << 64;
        (v >> (bits % 32)) as u64
    }

    /// `self ÷ k` (余りを返す)。
    pub fn div_small(&mut self, k: u32) -> u32 {
        let mut rem = 0u64;
        for w in self.0.iter_mut().rev() {
            let v = rem << 32 | u64::from(*w);
            *w = (v / u64::from(k)) as u32;
            rem = v % u64::from(k);
        }
        self.trim();
        rem as u32
    }

    /// 10 進数字 (ASCII) の列にして `out` に追加する。0 なら "0"。
    pub fn push_decimal(&self, out: &mut Vec<u8>) {
        if self.is_zero() {
            out.push(b'0');
            return;
        }
        let mut n = self.clone();
        let mut chunks = Vec::with_capacity(self.0.len() * 32 / 29 + 1);
        while !n.is_zero() {
            chunks.push(n.div_small(1_000_000_000));
        }
        let mut first = true;
        for &c in chunks.iter().rev() {
            if first {
                out.extend_from_slice(c.to_string().as_bytes());
                first = false;
            } else {
                push_9digits(out, c);
            }
        }
    }
}

/// 9 桁 (先頭の 0 を含む) の 10 進数を追加する。
pub fn push_9digits(out: &mut Vec<u8>, mut v: u32) {
    let mut buf = [b'0'; 9];
    for b in buf.iter_mut().rev() {
        *b = b'0' + (v % 10) as u8;
        v /= 10;
    }
    out.extend_from_slice(&buf);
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
