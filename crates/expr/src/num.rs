//! expr の整数 (GNU は GMP の `mpz_t` を使う任意精度の整数)。
//!
//! よく使う `i64` の範囲は [`Num::Small`] で計算し、あふれたら [`Num::Big`] (符号と、10^9 を
//! 基数とする語の並び) に切り替える。基数を 10 の累乗にして、10 進数との変換を線形の時間で
//! 行う。必要な演算は 10 進数との変換、加減乗算、0 方向に切り捨てる除算とその剰余
//! (`mpz_tdiv_q`・`mpz_tdiv_r`) だけ。乗算は長ければ Karatsuba 法、除算は長ければ Newton 法で
//! 求めた逆数を掛ける (GMP の Toom 法・FFT 等よりは遅い)。

use std::cmp::Ordering;

/// 任意精度の符号付き整数。`i64` に収まる値は常に [`Num::Small`] で持つ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Num {
    Small(i64),
    Big(Big),
}

/// `i64` に収まらない整数 (符号と絶対値)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Big {
    neg: bool,
    /// 絶対値の 10^9 を基数とする語の並び (下位が先)。上位の 0 の語は持たない。
    mag: Vec<u32>,
}

/// 語の基数 (10^9)。
const BASE: u32 = 1_000_000_000;
const BASE64: u64 = BASE as u64;

impl Num {
    /// `-?[0-9]+` の形の文字列 (GNU の `looks_like_integer` を満たすもの) から作る。
    pub fn parse(s: &[u8]) -> Num {
        let (neg, digits) = match s.split_first() {
            Some((b'-', rest)) => (true, rest),
            _ => (false, s),
        };
        // 先頭の 0 を除いて 18 桁以下なら i64 に収まる
        let start = digits
            .iter()
            .position(|&d| d != b'0')
            .unwrap_or(digits.len());
        let digits = &digits[start..];
        if digits.len() <= 18 {
            let v = digits
                .iter()
                .fold(0i64, |acc, &d| acc * 10 + i64::from(d - b'0'));
            return Num::Small(if neg { -v } else { v });
        }
        // 下位から 9 桁ずつ
        let mag = digits.rchunks(9).map(parse_chunk).collect();
        Num::from_big(neg, mag)
    }

    /// 符号と絶対値から作る (`i64` に収まれば [`Num::Small`] にする)。
    fn from_big(neg: bool, mut mag: Vec<u32>) -> Num {
        trim(&mut mag);
        if mag.len() <= 3 {
            let v = mag
                .iter()
                .rev()
                .fold(0u128, |acc, &w| acc * u128::from(BASE) + u128::from(w));
            if neg {
                if v <= u128::from(i64::MIN.unsigned_abs()) {
                    return Num::Small(0i64.wrapping_sub_unsigned(v as u64));
                }
            } else if let Ok(v) = i64::try_from(v) {
                return Num::Small(v);
            }
        }
        Num::Big(Big { neg, mag })
    }

    /// 符号と絶対値に分ける。
    fn parts(&self) -> (bool, Vec<u32>) {
        match self {
            Num::Small(v) => {
                let mut a = v.unsigned_abs();
                let mut mag = Vec::with_capacity(3);
                while a != 0 {
                    mag.push((a % BASE64) as u32);
                    a /= BASE64;
                }
                (*v < 0, mag)
            }
            Num::Big(b) => (b.neg, b.mag.clone()),
        }
    }

    /// 0 か。
    pub fn is_zero(&self) -> bool {
        matches!(self, Num::Small(0))
    }

    /// 負か。
    pub fn is_negative(&self) -> bool {
        match self {
            Num::Small(v) => *v < 0,
            Num::Big(b) => b.neg,
        }
    }

    /// `u64` に収まれば返す (負の数は `None`)。
    pub fn to_u64(&self) -> Option<u64> {
        match self {
            Num::Small(v) => u64::try_from(*v).ok(),
            Num::Big(b) if !b.neg && b.mag.len() <= 3 => {
                let v = b
                    .mag
                    .iter()
                    .rev()
                    .fold(0u128, |acc, &w| acc * u128::from(BASE) + u128::from(w));
                u64::try_from(v).ok()
            }
            Num::Big(_) => None,
        }
    }

    pub fn add(&self, other: &Num) -> Num {
        if let (Num::Small(a), Num::Small(b)) = (self, other) {
            if let Some(v) = a.checked_add(*b) {
                return Num::Small(v);
            }
        }
        let (an, a) = self.parts();
        let (bn, b) = other.parts();
        add_signed(an, &a, bn, &b)
    }

    pub fn sub(&self, other: &Num) -> Num {
        if let (Num::Small(a), Num::Small(b)) = (self, other) {
            if let Some(v) = a.checked_sub(*b) {
                return Num::Small(v);
            }
        }
        let (an, a) = self.parts();
        let (bn, b) = other.parts();
        add_signed(an, &a, !bn, &b)
    }

    pub fn mul(&self, other: &Num) -> Num {
        if let (Num::Small(a), Num::Small(b)) = (self, other) {
            if let Some(v) = a.checked_mul(*b) {
                return Num::Small(v);
            }
        }
        let (an, a) = self.parts();
        let (bn, b) = other.parts();
        Num::from_big(an != bn, mul_mag(&a, &b))
    }

    /// 0 方向に切り捨てた商と剰余 (`mpz_tdiv_q`・`mpz_tdiv_r`)。`other` は 0 でないこと。
    pub fn div_rem(&self, other: &Num) -> (Num, Num) {
        if let (Num::Small(a), Num::Small(b)) = (self, other) {
            if let (Some(q), Some(r)) = (a.checked_div(*b), a.checked_rem(*b)) {
                return (Num::Small(q), Num::Small(r));
            }
        }
        let (an, a) = self.parts();
        let (bn, b) = other.parts();
        let (q, r) = div_rem_mag(&a, &b);
        // 剰余の符号は被除数と同じ
        (Num::from_big(an != bn, q), Num::from_big(an, r))
    }

    /// 10 進数の表記 (`mpz_get_str (NULL, 10, v)`) を `out` に追加する。
    pub fn push_decimal(&self, out: &mut Vec<u8>) {
        match self {
            Num::Small(v) => {
                if *v < 0 {
                    out.push(b'-');
                }
                out.extend_from_slice(v.unsigned_abs().to_string().as_bytes());
            }
            Num::Big(b) => {
                if b.neg {
                    out.push(b'-');
                }
                let mut iter = b.mag.iter().rev();
                if let Some(&top) = iter.next() {
                    out.extend_from_slice(top.to_string().as_bytes());
                }
                for &w in iter {
                    let mut buf = [b'0'; 9];
                    let mut w = w;
                    for d in buf.iter_mut().rev() {
                        *d = b'0' + (w % 10) as u8;
                        w /= 10;
                    }
                    out.extend_from_slice(&buf);
                }
            }
        }
    }
}

fn parse_chunk(d: &[u8]) -> u32 {
    d.iter()
        .fold(0u32, |acc, &c| acc * 10 + u32::from(c - b'0'))
}

fn trim(mag: &mut Vec<u32>) {
    while mag.last() == Some(&0) {
        mag.pop();
    }
}

/// `mag *= k` (`k < BASE`)。
fn mul_small(mag: &mut Vec<u32>, k: u32) {
    let mut carry = 0u64;
    for w in mag.iter_mut() {
        let v = u64::from(*w) * u64::from(k) + carry;
        *w = (v % BASE64) as u32;
        carry = v / BASE64;
    }
    if carry != 0 {
        mag.push(carry as u32);
    }
}

/// `mag /= k` として余りを返す (`0 < k < BASE`)。
fn div_small(mag: &mut Vec<u32>, k: u32) -> u32 {
    let mut rem = 0u64;
    for w in mag.iter_mut().rev() {
        let v = rem * BASE64 + u64::from(*w);
        *w = (v / u64::from(k)) as u32;
        rem = v % u64::from(k);
    }
    trim(mag);
    rem as u32
}

fn cmp_mag(a: &[u32], b: &[u32]) -> Ordering {
    a.len()
        .cmp(&b.len())
        .then_with(|| a.iter().rev().cmp(b.iter().rev()))
}

fn add_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
    let (long, short) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    let mut out = Vec::with_capacity(long.len() + 1);
    let mut carry = 0u32;
    for (i, &w) in long.iter().enumerate() {
        let mut v = w + short.get(i).copied().unwrap_or(0) + carry;
        carry = u32::from(v >= BASE);
        if carry != 0 {
            v -= BASE;
        }
        out.push(v);
    }
    if carry != 0 {
        out.push(carry);
    }
    out
}

/// `a - b` (`a >= b` であること)。
fn sub_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(a.len());
    let mut borrow = 0i64;
    for (i, &w) in a.iter().enumerate() {
        let mut v = i64::from(w) - i64::from(b.get(i).copied().unwrap_or(0)) - borrow;
        borrow = 0;
        if v < 0 {
            v += i64::from(BASE);
            borrow = 1;
        }
        out.push(v as u32);
    }
    trim(&mut out);
    out
}

/// 符号付きの加算 (`(-1)^an * a + (-1)^bn * b`)。
fn add_signed(an: bool, a: &[u32], bn: bool, b: &[u32]) -> Num {
    if an == bn {
        return Num::from_big(an, add_mag(a, b));
    }
    match cmp_mag(a, b) {
        Ordering::Equal => Num::Small(0),
        Ordering::Greater => Num::from_big(an, sub_mag(a, b)),
        Ordering::Less => Num::from_big(bn, sub_mag(b, a)),
    }
}

/// 筆算から Karatsuba 法に切り替える語数 (短い方の辺。計測で決めた)。
const KARATSUBA_THRESHOLD: usize = 128;
/// 除算で Knuth の Algorithm D から Newton 法 (逆数を求めて掛ける) に切り替える語数 (除数と商の
/// 両方がこれ以上のとき。計測で決めた)。
const NEWTON_THRESHOLD: usize = 120;

/// 上位の 0 の語を除いた部分。
fn trimmed(a: &[u32]) -> &[u32] {
    let n = a.iter().rposition(|&w| w != 0).map_or(0, |i| i + 1);
    &a[..n]
}

/// `out[off..] += x` (桁上がりが `out` の外に出ないこと)。
fn add_at(out: &mut [u32], x: &[u32], off: usize) {
    let mut carry = 0u32;
    let mut i = off;
    for &w in x {
        let mut v = out[i] + w + carry;
        carry = u32::from(v >= BASE);
        if carry != 0 {
            v -= BASE;
        }
        out[i] = v;
        i += 1;
    }
    while carry != 0 {
        let mut v = out[i] + carry;
        carry = u32::from(v >= BASE);
        if carry != 0 {
            v -= BASE;
        }
        out[i] = v;
        i += 1;
    }
}

/// `a -= b` (`a >= b` であること)。
fn sub_assign(a: &mut Vec<u32>, b: &[u32]) {
    let mut borrow = 0u32;
    for (i, w) in a.iter_mut().enumerate() {
        let sub = b.get(i).copied().unwrap_or(0) + borrow;
        if sub == 0 && i >= b.len() {
            break;
        }
        if *w >= sub {
            *w -= sub;
            borrow = 0;
        } else {
            *w = *w + BASE - sub;
            borrow = 1;
        }
    }
    trim(a);
}

fn mul_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
    let (a, b) = (trimmed(a), trimmed(b));
    let (a, b) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    if b.is_empty() {
        return Vec::new();
    }
    if b.len() < KARATSUBA_THRESHOLD {
        return mul_basecase(a, b);
    }
    let mut out = vec![0u32; a.len() + b.len() + 1];
    if a.len() >= 2 * b.len() {
        // 長さの差が大きければ、長い方を短い方の長さに区切って掛ける
        for (k, chunk) in a.chunks(b.len()).enumerate() {
            add_at(&mut out, &mul_mag(chunk, b), k * b.len());
        }
    } else {
        // Karatsuba 法: (a1 X + a0)(b1 X + b0) の中央の項を (a0 + a1)(b0 + b1) - z0 - z2 で求める
        let m = a.len() / 2;
        let (a0, a1) = a.split_at(m);
        let (b0, b1) = b.split_at(m);
        let z0 = mul_mag(a0, b0);
        let z2 = mul_mag(a1, b1);
        let mut z1 = mul_mag(&add_mag(trimmed(a0), a1), &add_mag(trimmed(b0), b1));
        sub_assign(&mut z1, &z0);
        sub_assign(&mut z1, &z2);
        add_at(&mut out, &z0, 0);
        add_at(&mut out, &z1, m);
        add_at(&mut out, &z2, 2 * m);
    }
    trim(&mut out);
    out
}

/// 筆算の乗算。
fn mul_basecase(a: &[u32], b: &[u32]) -> Vec<u32> {
    // 列ごとに積を足し込み、基数での割り算は列ごとに 1 回だけ行う。積は 10^18 未満なので、
    // 16 個までは u64 に足し込め (SIMD の 32 ビット x 32 ビットの乗算で計算できる)、それを
    // u128 に足す (u128 は 10^20 個以上足してもあふれない)
    const LANES: usize = 16;
    let brev: Vec<u32> = b.iter().rev().copied().collect();
    let mut out = Vec::with_capacity(a.len() + b.len());
    let mut acc = 0u128;
    for k in 0..a.len() + b.len() - 1 {
        let lo = k.saturating_sub(b.len() - 1);
        let hi = k.min(a.len() - 1);
        // b[k - i] (i = lo..=hi) は brev[b.len() - 1 - k + i] (lo >= k + 1 - b.len() なので負にならない)
        let xs = &a[lo..=hi];
        let ys = &brev[lo + b.len() - 1 - k..=hi + b.len() - 1 - k];
        for (xc, yc) in xs.chunks(LANES).zip(ys.chunks(LANES)) {
            let sum: u64 = xc
                .iter()
                .zip(yc)
                .map(|(&x, &y)| u64::from(x) * u64::from(y))
                .sum();
            acc += u128::from(sum);
        }
        let (q, r) = divmod_base(acc);
        out.push(r);
        acc = q;
    }
    while acc != 0 {
        let (q, r) = divmod_base(acc);
        out.push(r);
        acc = q;
    }
    trim(&mut out);
    out
}

/// `(x / BASE, x % BASE)` (`x < 2^96`)。u128 の除算 (ライブラリの関数の呼び出し) を避け、
/// 定数による u64 の除算 (乗算とシフトになる) 2 回で求める。
fn divmod_base(x: u128) -> (u128, u32) {
    debug_assert!(x >> 96 == 0);
    let hi = (x >> 32) as u64;
    let lo = x as u32;
    let (q1, r1) = (hi / BASE64, hi % BASE64);
    // r1 < BASE なので y < BASE * 2^32 は u64 に収まる
    let y = (r1 << 32) | u64::from(lo);
    let (q2, r2) = (y / BASE64, y % BASE64);
    ((u128::from(q1) << 32) + u128::from(q2), r2 as u32)
}

/// 絶対値の商と剰余。`b` は 0 でないこと。
fn div_rem_mag(a: &[u32], b: &[u32]) -> (Vec<u32>, Vec<u32>) {
    let (a, b) = (trimmed(a), trimmed(b));
    if cmp_mag(a, b) == Ordering::Less {
        return (Vec::new(), a.to_vec());
    }
    if b.len() < NEWTON_THRESHOLD || a.len() - b.len() + 1 < NEWTON_THRESHOLD {
        return div_knuth(a, b);
    }
    div_newton(a, b)
}

/// 上位の `s` 語を加える (`B^s` を掛ける)。
fn shl_limbs(a: &[u32], s: usize) -> Vec<u32> {
    let mut out = vec![0u32; s];
    out.extend_from_slice(a);
    out
}

/// 下位の `s` 語を捨てる (`B^s` で割って切り捨てる)。
fn shr_limbs(a: &[u32], s: usize) -> Vec<u32> {
    a.get(s..).map_or_else(Vec::new, <[u32]>::to_vec)
}

/// `B^e` (`B` は基数)。
fn pow_base(e: usize) -> Vec<u32> {
    let mut v = vec![0u32; e];
    v.push(1);
    v
}

/// `B^(2k) / y` の近似 (`y` は `k` 語で最上位の語が 0 でないこと)。誤差は数単位以内。
///
/// 上位の約半分の語の逆数を再帰で求め、Newton 法の 1 回の反復 `r + r (B^(2k) - y r) / B^(2k)` で
/// 精度を倍にする。
fn reciprocal(y: &[u32]) -> Vec<u32> {
    let k = y.len();
    if k < NEWTON_THRESHOLD {
        return div_knuth(&pow_base(2 * k), y).0;
    }
    let h = k / 2 + 2;
    let r = shl_limbs(&reciprocal(&y[k - h..]), k - h);
    let yr = mul_mag(y, &r);
    let pow = pow_base(2 * k);
    if cmp_mag(&yr, &pow) == Ordering::Greater {
        let corr = shr_limbs(&mul_mag(&r, &sub_mag(&yr, &pow)), 2 * k);
        sub_mag(&r, &corr)
    } else {
        let corr = shr_limbs(&mul_mag(&r, &sub_mag(&pow, &yr)), 2 * k);
        let mut out = add_mag(&r, &corr);
        trim(&mut out);
        out
    }
}

/// 除数の逆数を Newton 法で求めて掛ける除算 (除数と商が長い場合)。`a >= b`、両方とも上位の 0 の
/// 語が無いこと。
fn div_newton(a: &[u32], b: &[u32]) -> (Vec<u32>, Vec<u32>) {
    let (m, n) = (a.len(), b.len());
    let k = m - n + 2;
    if k <= n {
        // 商は m - n + 1 語なので、除数の上位 k 語の逆数で足りる
        let r = reciprocal(&b[n - k..]);
        return div_step(a, b, &r, k);
    }
    // 商が除数より長い場合は、商を n 語ずつ上位から求める (各段の被除数は 2n 語以下で、
    // 除数の逆数は 1 回だけ求める)
    let k = n + 2;
    let r = reciprocal(&shl_limbs(b, 2));
    let mut q_blocks = Vec::with_capacity(m / n + 1);
    let mut rem: Vec<u32> = Vec::new();
    let mut end = m;
    while end > 0 {
        let start = end.saturating_sub(n);
        // cur = rem * B^(end - start) + a[start..end]
        let mut cur = a[start..end].to_vec();
        cur.extend_from_slice(&rem);
        trim(&mut cur);
        let (qp, rp) = div_step(&cur, b, &r, k);
        q_blocks.push((qp, end - start));
        rem = rp;
        end = start;
    }
    let mut q = Vec::with_capacity(m);
    for (mut qp, len) in q_blocks.into_iter().rev() {
        qp.resize(len, 0);
        q.extend_from_slice(&qp);
    }
    trim(&mut q);
    (q, rem)
}

/// `a / b` の 1 段 (`r` は `b` の上位 `k` 語 (`k > n` なら下位に 0 を補ったもの) の
/// [`reciprocal`]、`a` は `2k - 2` 語以下で商が `k - 1` 語以下)。
fn div_step(a: &[u32], b: &[u32], r: &[u32], k: usize) -> (Vec<u32>, Vec<u32>) {
    let n = b.len();
    if cmp_mag(a, b) == Ordering::Less {
        return (Vec::new(), a.to_vec());
    }
    let xs = if k <= n {
        shr_limbs(a, n - k)
    } else {
        shl_limbs(a, k - n)
    };
    let mut q = shr_limbs(&mul_mag(&xs, r), 2 * k);
    trim(&mut q);
    // 誤差 (数単位) を余りで補正する
    let mut qb = mul_mag(&q, b);
    for _ in 0..16 {
        if cmp_mag(&qb, a) == Ordering::Greater {
            sub_assign(&mut q, &[1]);
            sub_assign(&mut qb, b);
            continue;
        }
        let rem = sub_mag(a, &qb);
        if cmp_mag(&rem, b) != Ordering::Less {
            q = add_mag(&q, &[1]);
            qb = add_mag(&qb, b);
            continue;
        }
        return (q, rem);
    }
    // 近似が想定より悪い場合 (起きないはず) は筆算に任せる
    div_knuth(a, b)
}

/// 絶対値の商と剰余 (Knuth の Algorithm D を基数 10^9 で行う)。`b` は 0 でなく、両方とも上位の
/// 0 の語が無いこと。
fn div_knuth(a: &[u32], b: &[u32]) -> (Vec<u32>, Vec<u32>) {
    if cmp_mag(a, b) == Ordering::Less {
        return (Vec::new(), a.to_vec());
    }
    if b.len() == 1 {
        let mut q = a.to_vec();
        let r = div_small(&mut q, b[0]);
        let mut r = vec![r];
        trim(&mut r);
        return (q, r);
    }
    // 除数の最上位の語が BASE / 2 以上になるように両方に d を掛ける
    let d = BASE / (b[b.len() - 1] + 1);
    let mut v = b.to_vec();
    mul_small(&mut v, d);
    let mut u = a.to_vec();
    mul_small(&mut u, d);
    if u.len() == a.len() {
        u.push(0);
    }
    let n = v.len();
    let m = u.len() - n;
    let mut q = vec![0u32; m];
    let vtop = u64::from(v[n - 1]);
    let vnext = u64::from(v[n - 2]);
    for j in (0..m).rev() {
        let num = u64::from(u[j + n]) * BASE64 + u64::from(u[j + n - 1]);
        let mut qhat = num / vtop;
        let mut rhat = num % vtop;
        while qhat >= BASE64 || qhat * vnext > rhat * BASE64 + u64::from(u[j + n - 2]) {
            qhat -= 1;
            rhat += vtop;
            if rhat >= BASE64 {
                break;
            }
        }
        // u[j..=j+n] -= qhat * v
        let mut borrow = 0i64;
        let mut carry = 0u64;
        for i in 0..n {
            let p = qhat * u64::from(v[i]) + carry;
            carry = p / BASE64;
            let mut t = i64::from(u[i + j]) - borrow - (p % BASE64) as i64;
            borrow = 0;
            if t < 0 {
                t += i64::from(BASE);
                borrow = 1;
            }
            u[i + j] = t as u32;
        }
        let t = i64::from(u[j + n]) - borrow - carry as i64;
        if t < 0 {
            // 引きすぎたので 1 回足し戻す (最上位の語の桁上がりは負の分と打ち消し合う)
            qhat -= 1;
            let mut c = 0u32;
            for i in 0..n {
                let mut s = u[i + j] + v[i] + c;
                c = u32::from(s >= BASE);
                if c != 0 {
                    s -= BASE;
                }
                u[i + j] = s;
            }
            u[j + n] = (t + i64::from(c)) as u32;
        } else {
            u[j + n] = t as u32;
        }
        q[j] = qhat as u32;
    }
    trim(&mut q);
    u.truncate(n);
    trim(&mut u);
    div_small(&mut u, d);
    (q, u)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(s: &str) -> Num {
        Num::parse(s.as_bytes())
    }

    fn s(v: &Num) -> String {
        let mut out = Vec::new();
        v.push_decimal(&mut out);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn parse_and_print() {
        for (input, want) in [
            ("0", "0"),
            ("-0", "0"),
            ("007", "7"),
            ("-9223372036854775808", "-9223372036854775808"),
            ("9223372036854775808", "9223372036854775808"),
            (
                "-000123456789012345678901234567890",
                "-123456789012345678901234567890",
            ),
            (
                "1000000000000000000000000000",
                "1000000000000000000000000000",
            ),
        ] {
            assert_eq!(s(&n(input)), want, "{input}");
        }
        assert_eq!(n("-9223372036854775808"), Num::Small(i64::MIN));
        assert!(matches!(n("9223372036854775808"), Num::Big(_)));
    }

    #[test]
    fn arithmetic() {
        let a = n("9223372036854775807");
        assert_eq!(s(&a.add(&n("1"))), "9223372036854775808");
        assert_eq!(s(&a.add(&n("1")).sub(&n("1"))), "9223372036854775807");
        assert_eq!(
            s(&n("99999999999999999999999").mul(&n("99999999999999999999"))),
            "9999999999999999999899900000000000000000001"
        );
        assert_eq!(
            s(&n("-9223372036854775808").mul(&n("-1"))),
            "9223372036854775808"
        );
        let (q, r) = n("-9223372036854775808").div_rem(&n("-1"));
        assert_eq!((s(&q), s(&r)), ("9223372036854775808".into(), "0".into()));
        let (q, r) = n("-7").div_rem(&n("2"));
        assert_eq!((s(&q), s(&r)), ("-3".into(), "-1".into()));
        let (q, r) =
            n("123456789012345678901234567890123456789").div_rem(&n("-98765432109876543210"));
        assert_eq!(
            (s(&q), s(&r)),
            ("-1249999988609375000".into(), "15297067891529706789".into())
        );
        let (q, r) =
            n("340282366920938463463374607431768211456").div_rem(&n("18446744073709551616"));
        assert_eq!((s(&q), s(&r)), ("18446744073709551616".into(), "0".into()));
    }

    /// 決まった種から作る、基数 10^9 の語の乱数列 (xorshift)。
    fn random_mag(state: &mut u64, len: usize) -> Vec<u32> {
        let mut v: Vec<u32> = (0..len)
            .map(|_| {
                *state ^= *state << 13;
                *state ^= *state >> 7;
                *state ^= *state << 17;
                // 0 と BASE - 1 の並びも混ぜる (桁上がり・借りの境界)
                match *state % 8 {
                    0 => 0,
                    1 => BASE - 1,
                    _ => (*state >> 20) as u32 % BASE,
                }
            })
            .collect();
        if let Some(top) = v.last_mut() {
            *top = (*top).max(1);
        }
        v
    }

    #[test]
    fn karatsuba_and_newton_match_basecase() {
        let mut state = 0x1234_5678_9abc_def1u64;
        for &(la, lb) in &[
            (40, 40),
            (41, 80),
            (200, 45),
            (300, 299),
            (1000, 700),
            (2500, 130),
        ] {
            let a = random_mag(&mut state, la);
            let b = random_mag(&mut state, lb);
            assert_eq!(mul_mag(&a, &b), mul_basecase(&a, &b), "{la}x{lb}");
        }
        for &(la, lb) in &[
            (240, 120),
            (500, 130),
            (900, 300),
            (2000, 1000),
            (3000, 125),
            (1000, 400),
            (1601, 400),
        ] {
            let a = random_mag(&mut state, la);
            let mut b = random_mag(&mut state, lb);
            assert_eq!(div_newton(&a, &b), div_knuth(&a, &b), "{la}/{lb}");
            // 除数の上位の語が小さい場合・下位が 0 の場合
            b[lb - 1] = 1;
            assert_eq!(div_newton(&a, &b), div_knuth(&a, &b), "{la}/{lb} (1)");
            b.iter_mut().take(lb - 1).for_each(|w| *w = 0);
            assert_eq!(div_newton(&a, &b), div_knuth(&a, &b), "{la}/{lb} (B^k)");
            let b = vec![BASE - 1; lb];
            assert_eq!(div_newton(&a, &b), div_knuth(&a, &b), "{la}/{lb} (max)");
        }
    }
}
