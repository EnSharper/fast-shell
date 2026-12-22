//! `w × 10^q` を 80 ビットの値へ正確に丸める、メモリを確保しない経路。
//!
//! 5 の累乗の近似値を掛けて、真の値を含む幅の狭い区間を 128 ビットの整数で求める
//! (Clinger・Eisel-Lemire と同じ考え方)。区間の両端の丸めの結果が同じなら、丸めは単調なので
//! 真の値の丸めもそれに等しい。中間点に近くて決まらない場合だけ `None` を返す。
//!
//! 10 の累乗の範囲が広い (約 1 万通り) ので、近似値の表は 5^27 おきに持ち (約 6 KB)、間は `u64` に
//! 収まる 5^0〜5^26 を掛けて補う。

use super::{round_parts, Kind, RoundFlags, F80, MAX_EXP, MIN_EXP};

/// `w` に入れる有効数字の上限。`10^38 < 2^128` なので `w + 1` もあふれない。
pub(super) const MAX_DIGITS: usize = 38;

/// 表の間隔。`5^27 < 2^64`。
const STEP: usize = 27;

/// `5^i`。
const SMALL: [u64; STEP + 1] = {
    let mut t = [1u64; STEP + 1];
    let mut i = 1;
    while i <= STEP {
        t[i] = t[i - 1] * 5;
        i += 1;
    }
    t
};

/// 表の両端の `k` (値は `5^(27k)`)。`w` が 1〜38 桁で値が `10^-4953` 以上 `10^4934` 未満なら
/// `q` は `-4990..=4933` で、`k = floor(q / 27)` はこの範囲に入る。
const MIN_K: i64 = -185;
const MAX_K: i64 = 182;

const TABLE_LEN: usize = (MAX_K - MIN_K + 1) as usize;

/// `5^(27k)` の上位 128 ビット (最上位ビットを立てて切り捨てたもの)。
static LARGE: [u128; TABLE_LEN] = large_table();

/// 256 ビットの整数 (下位が先) で `5^27` を順に掛けて (割って) 表を作る。各段の切り捨ての誤差は
/// 相対で `2^-255` 以下なので、上位 128 ビットは正確な値の切り捨てに一致する
/// (単体テストですべての要素を多倍長の計算と比べている)。
const fn large_table() -> [u128; TABLE_LEN] {
    let mut t = [0u128; TABLE_LEN];
    let one = [0, 0, 0, 1u64 << 63];
    let mut v = one;
    let mut k = 0;
    while k <= MAX_K {
        t[(k - MIN_K) as usize] = (v[3] as u128) << 64 | v[2] as u128;
        v = mul_step(v);
        k += 1;
    }
    v = one;
    k = -1;
    while k >= MIN_K {
        v = div_step(v);
        t[(k - MIN_K) as usize] = (v[3] as u128) << 64 | v[2] as u128;
        k -= 1;
    }
    t
}

/// 5 語の値を最上位ビットが立つまで左にずらした、上位の 4 語。
const fn normalize(r: [u64; 5]) -> [u64; 4] {
    // 最上位の語は 0 でない (`mul_step`・`div_step` の積・商の大きさから分かる)
    let lz = r[4].leading_zeros();
    let mut v = [0; 4];
    let mut i = 0;
    while i < 4 {
        v[i] = if lz == 0 {
            r[i + 1]
        } else {
            r[i + 1] << lz | r[i] >> (64 - lz)
        };
        i += 1;
    }
    v
}

const fn mul_step(v: [u64; 4]) -> [u64; 4] {
    let mut r = [0; 5];
    let mut carry = 0u128;
    let mut i = 0;
    while i < 4 {
        let x = v[i] as u128 * SMALL[STEP] as u128 + carry;
        r[i] = x as u64;
        carry = x >> 64;
        i += 1;
    }
    r[4] = carry as u64;
    normalize(r)
}

const fn div_step(v: [u64; 4]) -> [u64; 4] {
    let d = SMALL[STEP] as u128;
    let mut r = [0; 5];
    let mut rem = 0u128;
    let mut i = 5;
    while i > 0 {
        i -= 1;
        // 割られる数は `v` の下に 0 を 1 語付けたもの
        let x = rem << 64 | if i > 0 { v[i - 1] as u128 } else { 0 };
        r[i] = (x / d) as u64;
        rem = x % d;
    }
    normalize(r)
}

/// `floor(e × log2(5))` (表の範囲の `e` で正しいことを単体テストで確かめている)。
const fn floor_log2_pow5(e: i64) -> i64 {
    // log2(5) × 2^32 の切り捨て
    (e * 9_972_605_231) >> 32
}

/// `floor(a × b / 2^128)`。
#[inline]
fn mul_high(a: u128, b: u128) -> u128 {
    let (a1, a0) = (a >> 64, a & u128::from(u64::MAX));
    let (b1, b0) = (b >> 64, b & u128::from(u64::MAX));
    let low = (a0 * b0) >> 64;
    let m1 = a1 * b0 + low;
    let m2 = a0 * b1 + (m1 & u128::from(u64::MAX));
    a1 * b1 + (m1 >> 64) + (m2 >> 64)
}

/// `floor(a × b / 2^64)`。
#[inline]
fn mul_high_small(a: u128, b: u64) -> u128 {
    let b = u128::from(b);
    (a >> 64) * b + (((a & u128::from(u64::MAX)) * b) >> 64)
}

/// 区間の幅 (下の `B` の最下位ビットを単位とする上限)。
///
/// 真の値の仮数を `b = a × p / 2^128`、計算した値を `B` とする (`a`・`p` は `A`・`P` の真の値)。
///
/// - `A = floor(W × F / 2^64)`。`F` (`5^r` を正規化したもの) は正確で、`w` を `x` ビットずらした `W` は、
///   桁を切り捨てた場合に真の値より `2^x` 未満だけ小さい。このとき `w >= 10^37 > 2^122` なので
///   `x <= 5` で、`A <= a < A + 1 + 2^5`。
/// - 表の値は切り捨てなので `P <= p < P + 1`。
/// - `B = floor(A × P / 2^128)` なので `B <= b < B + 1 + 33 + 1 + 1`。
/// - `A >= 2^126`・`P >= 2^127` から `B >= 2^125` なので、正規化の左シフトは 2 ビット以下で、
///   幅は `4 × 36 = 144` 未満。
const WIDTH: u64 = 144;

/// `w × 10^q` 以下の近似値 `low × 2^e` の `(low, e)`。`low` は最上位ビットが立っている。
/// 誤差は [`WIDTH`] を参照。
#[inline]
fn approximate(w: u128, q: i64) -> (u128, i64) {
    let k = q.div_euclid(STEP as i64);
    let r = q.rem_euclid(STEP as i64);
    let small = SMALL[r as usize];
    let (lz_w, lz_s) = (w.leading_zeros(), small.leading_zeros());
    let a = mul_high_small(w << lz_w, small << lz_s);
    let b = mul_high(a, LARGE[(k - MIN_K) as usize]);
    let lz_b = b.leading_zeros();
    let low = b << lz_b;
    let e = q + floor_log2_pow5(k * STEP as i64) + 65
        - i64::from(lz_w)
        - i64::from(lz_s)
        - i64::from(lz_b);
    (low, e)
}

/// `v × 10^q` を丸める。`v` は `w` (`more` なら `w` より大きく `w + 1` より小さい値)。
///
/// 丸めの結果を決められなければ `None`。条件: `w != 0`、値が `10^-4953` 以上 `10^4934` 未満、
/// `w` は 38 桁以下で、`more` ならちょうど 38 桁。
#[inline]
pub(super) fn decimal(w: u128, more: bool, q: i64) -> Option<(F80, RoundFlags)> {
    debug_assert!(w != 0 && w < 10u128.pow(38) && (!more || w >= 10u128.pow(37)));
    if !more && (0..=STEP as i64).contains(&q) {
        // 整数の計算だけで正確に求まる
        if let Some(n) = w.checked_mul(u128::from(SMALL[q as usize])) {
            return Some(round_parts(false, n, q, false));
        }
    }
    // 値は [low, low + WIDTH) × 2^e の中にある
    let (low, e) = approximate(w, q);
    let te = e + 64;
    let rest = low as u64;
    const HALF: u64 = 1 << 63;
    if (i64::from(MIN_EXP)..i64::from(MAX_EXP)).contains(&te) {
        // 中間点が区間に入らなければ、丸める向きが決まる
        if !(HALF - WIDTH..=HALF).contains(&rest) {
            let (mant, carry) = ((low >> 64) as u64).overflowing_add(u64::from(rest > HALF));
            let kind = Kind::Finite {
                mant: if carry { HALF } else { mant },
                exp: te as i32 + i32::from(carry),
            };
            return Some((F80 { neg: false, kind }, RoundFlags::default()));
        }
        return if more { None } else { tie(w, q) };
    }
    // 非正規化数やあふれの付近。ここに来るのは `|q|` が 4800 より大きいときだけで、`5^|q|` は
    // `w` (128 ビット未満) を割り切らず、65 ビットにも収まらない。したがって桁を切り捨てて
    // いなければ、値は `q < 0` なら `low × 2^e` に等しくなく、`q > 0` でも中間点ではない
    let below = round_parts(false, low, e, true);
    let above = round_parts(false, low.checked_add(u128::from(WIDTH))?, e, true);
    // 桁を切り捨てた非正規化数は、ちょうど表せる値 (アンダーフローにならない) かもしれない
    (below == above && !(more && te < i64::from(MIN_EXP))).then_some(below)
}

/// 中間点かもしれない値を、`5^-q` での割り算で正確に丸める。`q` が範囲外なら `None`。
#[cold]
fn tie(w: u128, q: i64) -> Option<(F80, RoundFlags)> {
    if !(-(STEP as i64)..0).contains(&q) {
        return None;
    }
    // 割られる数の最上位ビットを立てるので、商は 65 ビット以上になる
    let lz = w.leading_zeros();
    let n = w << lz;
    let d = u128::from(SMALL[q.unsigned_abs() as usize]);
    Some(round_parts(false, n / d, q - i64::from(lz), n % d != 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bignum::{self, BigUint};
    use std::cmp::Ordering;

    /// `5^e` の上位 128 ビット (切り捨て) と `floor(log2(5^e))`。
    fn exact_pow5(e: i64) -> (u128, i64) {
        let mut p = BigUint::from_u128(1);
        for _ in 0..e.unsigned_abs() {
            p.mul_add_small(5, 0);
        }
        let bits = p.bit_len() as i64;
        if e >= 0 {
            let (top, _, _) = p.top_u128();
            return (top << top.leading_zeros(), bits - 1);
        }
        // 2^(bits - 1) < 5^|e| < 2^bits なので、2^(bits + 127) / 5^|e| は 128 ビット
        let mut n = BigUint::from_u128(1);
        n.shl((bits + 127) as u64);
        let (q, _) = bignum::div_u128(n, &p);
        (q, -bits)
    }

    #[test]
    fn table_is_exact() {
        for k in MIN_K..=MAX_K {
            let e = k * STEP as i64;
            let (top, log) = exact_pow5(e);
            assert_eq!(LARGE[(k - MIN_K) as usize], top, "k = {k}");
            assert_eq!(floor_log2_pow5(e), log, "k = {k}");
        }
    }

    #[test]
    fn high_products() {
        assert_eq!(mul_high(u128::MAX, u128::MAX), u128::MAX - 1);
        assert_eq!(mul_high(1 << 127, 1 << 127), 1 << 126);
        assert_eq!(mul_high_small(u128::MAX, u64::MAX), u128::MAX - (1 << 64));
        assert_eq!(mul_high_small(1 << 127, 1 << 63), 1 << 126);
    }

    /// `a × 10^q` と `b × 2^e` を多倍長で正確に比べる。
    fn compare(mut a: BigUint, q: i64, mut b: BigUint, e: i64) -> Ordering {
        // 負の指数は反対側に移して整数どうしで比べる
        if q >= 0 { &mut a } else { &mut b }.mul_pow10(q.unsigned_abs());
        if e >= 0 { &mut b } else { &mut a }.shl(e.unsigned_abs());
        a.cmp(&b)
    }

    /// 真の値が `low × 2^e` 以上 `(low + width) × 2^e` 未満か。
    fn within(w: u128, more: bool, q: i64, width: u32) -> bool {
        let (low, e) = approximate(w, q);
        assert_eq!(low >> 127, 1);
        let lower = compare(BigUint::from_u128(w), q, BigUint::from_u128(low), e);
        assert_ne!(lower, Ordering::Less, "{w}e{q}");
        let mut end = BigUint::from_u128(low);
        end.mul_add_small(1, width);
        compare(BigUint::from_u128(w + u128::from(more)), q, end, e) == Ordering::Less
    }

    #[test]
    fn error_is_within_width() {
        let width = u32::try_from(WIDTH).unwrap();
        // `W` のずらしが 5 ビット、`B` のずらしが 2 ビットで、誤差が特に大きい値
        let w = 5_355_201_737_447_138_432_244_714_901_092_173_466;
        assert!(within(w, true, -28, width));
        assert!(!within(w, true, -28, 70));
        // xorshift の乱数
        let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for i in 0..4000 {
            let w = (u128::from(next()) << 64 | u128::from(next())) % 10u128.pow(38);
            let more = i % 2 == 0 && w >= 10u128.pow(37);
            let w = if i % 4 == 1 { w >> 64 } else { w } | 1;
            let q = if i % 8 == 0 {
                (next() % 9880) as i64 - 4950
            } else {
                (next() % 700) as i64 - 350
            };
            assert!(within(w, more, q, width), "{w}e{q}");
        }
    }
}
