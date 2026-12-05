//! 浮動小数点数の引数の解析 (C の `strtod` と gnulib の `xstrtod` 相当)。
//!
//! `tail -s 0.5` や `sleep 1.5`、`timeout 0x1p-2 cmd` のような秒数を、GNU coreutils
//! (`xstrtod (s, ..., cl_strtod)`) と同じ規則で解析する。
//!
//! - [`strtod`]: glibc の `strtod` (C ロケール) と同じく、先頭から数値として読める部分を解析し、
//!   値・読んだ長さ・`errno` が `ERANGE` になるかを返す。`sleep` / `timeout` のように
//!   数値の後ろの接尾辞 (`s` `m` `h` `d`) を自分で解釈する場合に使う。
//! - [`xstrtod`]: gnulib の `xstrtod (s, NULL, &d, cl_strtod)`。文字列全体が数値で、
//!   あふれていなければ値を返す (`tail -s`)。
//!
//! ```
//! use fsh_common::xstrtod::{strtod, xstrtod};
//!
//! assert_eq!(xstrtod(b" 0x1p-2"), Some(0.25));
//! assert_eq!(xstrtod(b"1 "), None);
//! assert_eq!(xstrtod(b"1e999"), None);
//!
//! // sleep 1.5m: 数値の後ろの "m" は呼び出し側で解釈する
//! let r = strtod(b"1.5m");
//! assert_eq!((r.value, r.len, r.range_error), (1.5, 3, false));
//! ```
//!
//! # 受け付ける形 (glibc の `strtod` と同じ)
//!
//! - 先頭の空白 (C ロケールの `isspace`: 空白・`\t` `\n` `\v` `\f` `\r`) は読み飛ばす。
//!   後ろの空白は数値の一部ではない (`xstrtod` では不正)。
//! - 符号 `+` / `-` は 1 個だけ。
//! - 10 進数: `1`、`1.`、`.5`、`1e-3`、`1E+3`。指数部は数字が続くときだけ読む
//!   (`1e` は `1` まで)。
//! - 16 進数: `0x1p-2`、`0X.8`、`0x1.8P3`。`0x` の後ろに 16 進の数字が無ければ `0` まで
//!   (`0x` は `0` だけを読む)。`p` の指数部は省略できる。
//! - `inf`、`infinity`、`nan`、`nan(英数字と _)` (大文字小文字を区別しない)。
//!   `infinit` は `inf` まで、`nan(` は `nan` まで読む。
//! - 値は最近接偶数丸め。ただし 16 進数の非正規化数への丸めは glibc の癖 (53 ビットの直下の
//!   ビットが落ちる) を再現する (下記「GNU との差異」参照)。
//! - あふれた場合は `±inf` で `ERANGE`。アンダーフローは glibc と同じく、丸めた結果が
//!   非正規化数の範囲 (丸めの後で判定) かつ不正確なときに `ERANGE` (0 になる場合を含む)。
//! - C 文字列と同じく、NUL バイト以降は無視する。
//!
//! # GNU との差異
//!
//! - ロケールの小数点は扱わない。GNU の `cl_strtod` は現在のロケール (`de_DE` なら `,`) と
//!   C ロケールの長い方を使うが、ここでは常に C ロケール (`.`) で解析する
//!   (fast-shell は `setlocale` を呼ばないため)。
//! - 非正規化数をちょうど表す (またはそれに極めて近い) 700 桁を超える 10 進数では、
//!   アンダーフローの `ERANGE` の判定と値 (最下位の 1 ビット) が glibc と異なる場合がある
//!   (glibc の内部の丸めの癖を 16 進数についてだけ再現し、10 進数は正しく丸めるため)。

/// [`strtod`] の結果。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Strtod {
    /// 値。数値として読めなければ 0。
    pub value: f64,
    /// 読んだバイト数 (先頭の空白を含む)。数値として読めなければ 0 (C の `endptr == nptr`)。
    pub len: usize,
    /// `errno` が `ERANGE` になるか (あふれ、または不正確なアンダーフロー)。
    pub range_error: bool,
}

/// gnulib の `xstrtod (s, NULL, &d, cl_strtod)`。
///
/// 文字列全体が数値として読め、あふれていなければ値を返す。
/// アンダーフローは結果が 0 になる場合だけ許す (`val != 0 && errno == ERANGE` が不正)。
pub fn xstrtod(s: &[u8]) -> Option<f64> {
    let s = until_nul(s);
    let r = strtod(s);
    (r.len != 0 && r.len == s.len() && !(r.value != 0.0 && r.range_error)).then_some(r.value)
}

/// glibc の `strtod` (C ロケール)。先頭から数値として読める部分を解析する。
pub fn strtod(s: &[u8]) -> Strtod {
    const NONE: Strtod = Strtod {
        value: 0.0,
        len: 0,
        range_error: false,
    };
    let s = until_nul(s);
    let mut i = 0;
    while i < s.len() && is_space(s[i]) {
        i += 1;
    }
    let negative = match s.get(i) {
        Some(b'-') => {
            i += 1;
            true
        }
        Some(b'+') => {
            i += 1;
            false
        }
        _ => false,
    };
    let rest = &s[i..];
    let (magnitude, len, range_error) = if starts_with_ignore_case(rest, b"inf") {
        let n = if starts_with_ignore_case(rest, b"infinity") {
            8
        } else {
            3
        };
        (f64::INFINITY, n, false)
    } else if starts_with_ignore_case(rest, b"nan") {
        (f64::NAN, nan_len(rest), false)
    } else if let Some(hex) = parse_hex(rest) {
        hex
    } else if let Some(dec) = parse_dec(rest) {
        dec
    } else {
        return NONE;
    };
    Strtod {
        value: if negative { -magnitude } else { magnitude },
        len: i + len,
        range_error,
    }
}

/// C 文字列として見た部分 (NUL より前)。
fn until_nul(s: &[u8]) -> &[u8] {
    &s[..s.iter().position(|&c| c == 0).unwrap_or(s.len())]
}

/// C ロケールの `isspace`。
fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

fn starts_with_ignore_case(s: &[u8], prefix: &[u8]) -> bool {
    s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix)
}

/// `nan` / `nan(...)` の長さ。括弧が閉じていなければ `nan` だけ。
fn nan_len(s: &[u8]) -> usize {
    if s.get(3) == Some(&b'(') {
        let mut j = 4;
        while j < s.len() && (s[j].is_ascii_alphanumeric() || s[j] == b'_') {
            j += 1;
        }
        if s.get(j) == Some(&b')') {
            return j + 1;
        }
    }
    3
}

/// 連続する数字の終わりの位置。
fn skip_digits(s: &[u8], mut i: usize, pred: fn(&u8) -> bool) -> usize {
    while s.get(i).is_some_and(pred) {
        i += 1;
    }
    i
}

/// 指数部 (`e-3`、`p+2` の記号の後ろ) を読む。数字が無ければ `None`。
/// 値は大きすぎても結果が変わらない範囲 (±10 億) に飽和させる。
fn parse_exponent(s: &[u8], start: usize) -> Option<(i64, usize)> {
    let mut i = start;
    let negative = match s.get(i) {
        Some(b'-') => {
            i += 1;
            true
        }
        Some(b'+') => {
            i += 1;
            false
        }
        _ => false,
    };
    let digits_start = i;
    let mut e: i64 = 0;
    while let Some(&c) = s.get(i).filter(|c| c.is_ascii_digit()) {
        e = (e * 10 + i64::from(c - b'0')).min(1_000_000_000);
        i += 1;
    }
    (i > digits_start).then_some((if negative { -e } else { e }, i))
}

/// 符号の後ろの 10 進数を解析する。戻り値は (絶対値, 長さ, ERANGE)。
fn parse_dec(s: &[u8]) -> Option<(f64, usize, bool)> {
    let int_end = skip_digits(s, 0, u8::is_ascii_digit);
    let (frac_start, frac_end) = if s.get(int_end) == Some(&b'.') {
        (int_end + 1, skip_digits(s, int_end + 1, u8::is_ascii_digit))
    } else {
        (int_end, int_end)
    };
    if int_end == 0 && frac_end == frac_start {
        return None;
    }
    let mut end = frac_end;
    let mut exp = 0;
    if matches!(s.get(end), Some(b'e' | b'E')) {
        if let Some((e, e_end)) = parse_exponent(s, end + 1) {
            exp = e;
            end = e_end;
        }
    }
    // 読んだ部分は ASCII の数字・'.'・'e'・符号だけなので UTF-8 として正しく、
    // Rust の解析器が受け付ける形 ("1."、".5" を含む) になっている
    let text = std::str::from_utf8(&s[..end]).ok()?;
    let value: f64 = text.parse().ok()?;
    let range_error = if value.is_infinite() {
        true
    } else if value <= f64::MIN_POSITIVE {
        let digits = Decimal::new(&s[..int_end], &s[frac_start..frac_end], exp);
        dec_underflows(&digits, value)
    } else {
        false
    };
    Some((value, end, range_error))
}

/// 10 進数の有効数字と指数 (値は `digits × 10^exp`、`sticky` なら切り捨てた 0 でない桁がある)。
struct Decimal {
    digits: Vec<u8>,
    exp: i64,
    sticky: bool,
}

impl Decimal {
    /// 非正規化数の正確な 10 進表記 (最大でも 770 桁程度) と比べるのに十分な桁数。
    const MAX_DIGITS: usize = 800;

    fn new(int: &[u8], frac: &[u8], exp: i64) -> Self {
        let all: Vec<u8> = int.iter().chain(frac).map(|c| c - b'0').collect();
        let mut exp = exp - frac.len() as i64;
        let start = all.iter().position(|&d| d != 0).unwrap_or(all.len());
        let mut digits = all[start..].to_vec();
        while digits.last() == Some(&0) {
            digits.pop();
            exp += 1;
        }
        let mut sticky = false;
        if digits.len() > Self::MAX_DIGITS {
            // 末尾の 0 は取り除いてあるので、切り捨てる部分は 0 ではない
            exp += (digits.len() - Self::MAX_DIGITS) as i64;
            digits.truncate(Self::MAX_DIGITS);
            sticky = true;
        }
        Decimal {
            digits,
            exp,
            sticky,
        }
    }

    /// `self` と `mantissa × 2^exp2` の大小 (値が近い場合だけに使う。[`Self::MAX_DIGITS`] 参照)。
    fn cmp_binary(&self, mantissa: u64, exp2: i64) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        // 負の指数を反対側に移して整数どうしで比べる
        let mut lhs = BigUint::from_digits(&self.digits);
        let mut rhs = BigUint::from_u64(mantissa);
        if self.exp >= 0 {
            lhs.mul_pow10(self.exp as u64);
        } else {
            rhs.mul_pow10(self.exp.unsigned_abs());
        }
        if exp2 >= 0 {
            rhs.shl(exp2 as u64);
        } else {
            lhs.shl(exp2.unsigned_abs());
        }
        match lhs.cmp(&rhs) {
            // 切り捨てた桁があれば、比べた値より少しだけ大きい。相手は切り捨てた桁より
            // 上の桁で表せる値なので、小さい場合はそのまま小さい
            Ordering::Equal if self.sticky => Ordering::Greater,
            ord => ord,
        }
    }
}

/// 10 進数を丸めた結果 `value` (0 以上 `f64::MIN_POSITIVE` 以下) が glibc で ERANGE になるか。
///
/// glibc は「指数の範囲を無制限として 53 ビットに丸めた値が `2^-1022` 未満」かつ
/// 「非正規化数への丸めが不正確」のときに ERANGE にする。
fn dec_underflows(digits: &Decimal, value: f64) -> bool {
    use std::cmp::Ordering;
    if digits.digits.is_empty() {
        // 値が 0
        return false;
    }
    if value == 0.0 {
        return true;
    }
    if value < f64::MIN_POSITIVE {
        // 非正規化数: 丸めが正確 (入力がちょうどその値) でなければ ERANGE
        let mantissa = value.to_bits();
        return digits.cmp_binary(mantissa, -1074) != Ordering::Equal;
    }
    // 2^-1022 に丸められた場合: 無制限の指数で丸めると 2^-1022 未満になるのは
    // 入力が 2^-1022 - 2^-1076 (2 つの候補のちょうど中間) より小さいとき
    digits.cmp_binary((1 << 54) - 1, -1076) == Ordering::Less
}

/// 符号の後ろの 16 進数 (`0x...`) を解析する。戻り値は (絶対値, 長さ, ERANGE)。
/// `0x` の後ろに 16 進の数字が無ければ `None` (呼び出し側で 10 進数の `0` として読む)。
fn parse_hex(s: &[u8]) -> Option<(f64, usize, bool)> {
    if !(s.len() > 2 && s[0] == b'0' && matches!(s[1], b'x' | b'X')) {
        return None;
    }
    // 上位 64 ビットまでを mantissa に入れ、それより下の 0 でない桁は sticky にまとめる
    let mut mantissa: u64 = 0;
    let mut exp2: i64 = 0;
    let mut sticky = false;
    let mut n_digits = 0;
    let mut i = 2;
    let mut in_fraction = false;
    loop {
        match s.get(i) {
            Some(&c) if c.is_ascii_hexdigit() => {
                let d = u64::from(char::from(c).to_digit(16).unwrap_or(0));
                if mantissa >> 60 == 0 {
                    mantissa = mantissa << 4 | d;
                    if in_fraction {
                        exp2 -= 4;
                    }
                } else {
                    sticky |= d != 0;
                    if !in_fraction {
                        exp2 += 4;
                    }
                }
                n_digits += 1;
            }
            Some(b'.') if !in_fraction => in_fraction = true,
            _ => break,
        }
        i += 1;
    }
    if n_digits == 0 {
        return None;
    }
    if matches!(s.get(i), Some(b'p' | b'P')) {
        if let Some((e, e_end)) = parse_exponent(s, i + 1) {
            exp2 += e;
            i = e_end;
        }
    }
    let (value, range_error) = binary_to_f64(mantissa, exp2, sticky);
    Some((value, i, range_error))
}

/// `mantissa × 2^exp2` (`sticky` なら最下位より下に 0 でないビットがある) を f64 に丸める。
/// 戻り値は (値, ERANGE)。
fn binary_to_f64(mantissa: u64, exp2: i64, sticky: bool) -> (f64, bool) {
    if mantissa == 0 {
        // sticky は mantissa が満杯のときだけ立つので、ここでは常に偽
        return (0.0, false);
    }
    // 最上位ビットを 2^63 の位置に揃える: 値 = m × 2^e、最上位ビットの指数は e + 63
    let shift = mantissa.leading_zeros();
    let m = mantissa << shift;
    let e = exp2 - i64::from(shift);
    let top = e + 63;
    // 指数の範囲を無制限として 53 ビットに丸めた結果の最上位ビットの指数 (アンダーフローの判定用)
    let unbounded = round_shift(m, 11, sticky);
    let unbounded_top = top + i64::from(unbounded >> 53 != 0);
    if unbounded_top > 1023 {
        return (f64::INFINITY, true);
    }
    if top >= -1022 {
        // 正規化数 (丸めで指数が 1 つ上がる場合を含む)
        let (rounded, carry_top) = if unbounded >> 53 != 0 {
            (unbounded >> 1, top + 1)
        } else {
            (unbounded, top)
        };
        let bits = ((carry_top + 1023) as u64) << 52 | (rounded & ((1 << 52) - 1));
        return (f64::from_bits(bits), false);
    }
    // 非正規化数: 最下位ビットを 2^-1074 にする。丸め上がって 2^52 になれば最小の正規化数
    let drop = (-1074 - e) as u64;
    // glibc の癖 (round_and_return): 非正規化数に丸めるとき、53 ビットの直下のビット
    // (m の第 10 ビット) が失われる。値の丸めにも不正確かどうかの判定にも使われないので、
    // 0x1.00000000000008p-1075 は 0、0x1.000000000000080p-1030 は ERANGE にならない
    const ROUND_BIT: u64 = 1 << 10;
    let m = m & !ROUND_BIT;
    let rounded = round_shift(m, drop, sticky);
    let dropped = if drop >= 64 {
        u64::MAX
    } else {
        (1 << drop) - 1
    };
    let inexact = m & dropped != 0 || sticky;
    let tiny = unbounded_top < -1022;
    (f64::from_bits(rounded), tiny && inexact)
}

/// `m` を `drop` ビット右にずらして最近接偶数に丸める (`sticky` は `m` より下の 0 でないビット)。
fn round_shift(m: u64, drop: u64, sticky: bool) -> u64 {
    if drop == 0 {
        return m;
    }
    if drop > 64 {
        // 値は 1/2 未満
        return 0;
    }
    let wide = u128::from(m);
    let kept = (wide >> drop) as u64;
    let rest = wide & ((1u128 << drop) - 1);
    let half = 1u128 << (drop - 1);
    let round_up = rest > half || (rest == half && (sticky || kept & 1 == 1));
    kept + u64::from(round_up)
}

/// 比較に使う最小限の多倍長の符号無し整数 (32 ビットの語の並び、下位が先)。
struct BigUint(Vec<u32>);

impl BigUint {
    fn from_u64(v: u64) -> Self {
        BigUint(vec![v as u32, (v >> 32) as u32])
    }

    fn from_digits(digits: &[u8]) -> Self {
        let mut n = BigUint(Vec::with_capacity(digits.len() / 9 + 1));
        for &d in digits {
            n.mul_add_small(10, u32::from(d));
        }
        n
    }

    fn mul_add_small(&mut self, k: u32, add: u32) {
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

    fn mul_pow10(&mut self, mut n: u64) {
        while n >= 9 {
            self.mul_add_small(1_000_000_000, 0);
            n -= 9;
        }
        self.mul_add_small(10u32.pow(n as u32), 0);
    }

    fn shl(&mut self, bits: u64) {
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

    fn significant(&self) -> &[u32] {
        let len = self.0.iter().rposition(|&w| w != 0).map_or(0, |i| i + 1);
        &self.0[..len]
    }

    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let (a, b) = (self.significant(), other.significant());
        a.len()
            .cmp(&b.len())
            .then_with(|| a.iter().rev().cmp(b.iter().rev()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 期待値は glibc 2.39 の `strtod` の結果 (値・読んだ長さ・ERANGE)。
    fn check(s: &str, value: f64, len: usize, range_error: bool) {
        let r = strtod(s.as_bytes());
        assert_eq!(
            (r.value.to_bits(), r.len, r.range_error),
            (value.to_bits(), len, range_error),
            "{s:?}: {r:?}"
        );
    }

    #[test]
    fn decimal() {
        check("1", 1.0, 1, false);
        check("0.5", 0.5, 3, false);
        check("1e-1", 0.1, 4, false);
        check(" \t\n\x0b\x0c\r1", 1.0, 7, false);
        check("1 ", 1.0, 1, false);
        check("1x", 1.0, 1, false);
        check("-0", -0.0, 2, false);
        check("+.5", 0.5, 3, false);
        check("5.", 5.0, 2, false);
        check("1e", 1.0, 1, false);
        check("1E+", 1.0, 1, false);
        check("1.5e+3x", 1500.0, 6, false);
        check("00000000000000000000000000000000001e-2", 0.01, 38, false);
        check("1e308", 1e308, 5, false);
    }

    #[test]
    fn not_a_number() {
        for s in ["", " ", ".", "+.e1", "x", "-", "+-1", "e1", "\u{3000}1"] {
            check(s, 0.0, 0, false);
        }
    }

    #[test]
    fn hexadecimal() {
        check("0x1p-2", 0.25, 6, false);
        check("0X1P-2", 0.25, 6, false);
        check("0x.8", 0.5, 4, false);
        check("0x1.8p3", 12.0, 7, false);
        check("0x10000000000000000000000p-80", 256.0, 29, false);
        // 0x の後ろに数字が無ければ 0 だけ、p の後ろに数字が無ければ p の前まで
        check("0x", 0.0, 1, false);
        check("0x.p1", 0.0, 1, false);
        check("0xg", 0.0, 1, false);
        check("0x1p", 1.0, 3, false);
        check("0x1p+", 1.0, 3, false);
        // 53 ビットを超える部分の丸め (最近接偶数)
        check("0x1.00000000000008p0", 1.0, 20, false);
        check("0x1.000000000000081p0", 1.000_000_000_000_000_2, 21, false);
        check("0x1.000000000000180p0", 1.000_000_000_000_000_4, 21, false);
        check("0x1.fffffffffffff8p0", 2.0, 20, false);
        // 64 ビットを超える桁を含む場合 (sticky)
        check(
            "0x1.000000000000080000001p0",
            1.000_000_000_000_000_2,
            27,
            false,
        );
    }

    #[test]
    fn infinity_and_nan() {
        check("inf", f64::INFINITY, 3, false);
        check("-INF", f64::NEG_INFINITY, 4, false);
        check("infinity", f64::INFINITY, 8, false);
        check("Infinityx", f64::INFINITY, 8, false);
        check("infinit", f64::INFINITY, 3, false);
        for (s, len) in [
            ("nan", 3),
            ("NaN", 3),
            ("nan(", 3),
            ("nan()", 5),
            ("nan(ab_1)", 9),
            ("nan(a-)", 3),
            (" nanx", 4),
        ] {
            let r = strtod(s.as_bytes());
            assert!(r.value.is_nan() && r.len == len && !r.range_error, "{s:?}");
        }
        assert!(strtod(b"-nan").value.is_sign_negative());
    }

    #[test]
    fn overflow() {
        check("1e309", f64::INFINITY, 5, true);
        check("-1e309", f64::NEG_INFINITY, 6, true);
        check("1e99999999999999999999", f64::INFINITY, 22, true);
        check("0x1p1024", f64::INFINITY, 8, true);
        check("0x1.fffffffffffff8p1023", f64::INFINITY, 23, true);
        check("0x1.fffffffffffffp1023", f64::MAX, 22, false);
        check("0x1p99999999999999999999", f64::INFINITY, 24, true);
    }

    #[test]
    fn underflow() {
        // 0 になる場合
        check("1e-400", 0.0, 6, true);
        check("2e-324", 0.0, 6, true);
        check("0x1p-1075", 0.0, 9, true);
        // glibc の癖: 非正規化数に丸めるとき、53 ビットの直下のビットが失われる
        let p1030 = f64::from_bits(1 << 44);
        check("0x1.000000000000080p-1030", p1030, 25, false);
        check("0x8.00000000000040p-1033", p1030, 24, false);
        check(
            "-0x333FF9CCdbc8c1p-1080",
            -f64::from_bits(0x0000_ccff_e733_6f23),
            23,
            false,
        );
        check("0x1.000000000000040p-1030", p1030, 25, true);
        check("0x1.0000000000000c0p-1030", p1030, 25, true);
        check("0x1.000000000000080000001p-1030", p1030, 31, true);
        check("0x1.00000000000008p-1075", 0.0, 24, true);
        check("0x1.00000000000008p-1074", f64::from_bits(1), 24, false);
        check(
            "+0X2894a4eDfdA61bp-1076",
            f64::from_bits(0x000a_2529_3b7f_6986),
            23,
            true,
        );
        check("0e-99999", 0.0, 8, false);
        check("0x0p-99999", 0.0, 10, false);
        // 非正規化数
        check("1e-310", 1e-310, 6, true);
        check("4.9406564584124654e-324", f64::from_bits(1), 23, true);
        check("1e-322", f64::from_bits(20), 6, true);
        check("0x1p-1074", f64::from_bits(1), 9, false);
        check("0x1.8p-1074", f64::from_bits(2), 11, true);
        check("0x0.fffffffffffff8p-1022", f64::MIN_POSITIVE, 24, true);
        check(
            "0x1.0000000000001p-1022",
            f64::from_bits((1 << 52) | 1),
            23,
            false,
        );
        // 2^-1022 に丸められる場合は、無制限の指数で丸めた値が 2^-1022 未満かどうか
        check("2.2250738585072014e-308", f64::MIN_POSITIVE, 23, false);
        check("2.2250738585072013e-308", f64::MIN_POSITIVE, 23, false);
        check("2.2250738585072012e-308", f64::MIN_POSITIVE, 23, true);
        check(
            "2.2250738585072011e-308",
            f64::from_bits((1 << 52) - 1),
            23,
            true,
        );
    }

    /// 非正規化数・2^-1022 をちょうど表す 10 進数 (数百桁) は不正確ではない。
    #[test]
    fn exact_long_decimals() {
        let min_normal = "2.225073858507201383090232717332404064219215980462331830553327416887204434813918195854283159012511020564067339731035811005152434161553460108856012385377718821130777993532002330479610147442583636071921565046942503734208375250806650616658158948720491179968591639648500635908770118304874799780887753749949451580451605050915399856582470818645113537935804992115981085766051992433352114352390148795699609591288891602992641511063466313393663477586513029371762047325631781485664350872122828637642044846811407613911477062801689853244110024161447421618567166150540154285084716752901903161322778896729707373123334086988983175067838846926092773977972858659654941091369095406136467568702398678315290680984617210924625396728515625e-308";
        check(min_normal, f64::MIN_POSITIVE, min_normal.len(), false);
        let min_subnormal = "4.940656458412465441765687928682213723650598026143247644255856825006755072702087518652998363616359923797965646954457177309266567103559397963987747960107818781263007131903114045278458171678489821036887186360569987307230500063874091535649843873124733972731696151400317153853980741262385655911710266585566867681870395603106249319452715914924553293054565444011274801297099995419319894090804165633245247571478690147267801593552386115501348035264934720193790268107107491703332226844753335720832431936092382893458368060106011506169809753078342277318329247904982524730776375927247874656084778203734469699533647017972677717585125660551199131504891101451037862738167250955837389733598993664809941164205702637090279242767544565229087538682506419718265533447265625e-324";
        check(min_subnormal, f64::from_bits(1), min_subnormal.len(), false);
        // 末尾に 0 でない桁を足すと不正確になる (800 桁を超えて切り捨てる場合を含む)
        let longer = min_subnormal.replace("e-324", &format!("{}1e-324", "0".repeat(100)));
        check(&longer, f64::from_bits(1), longer.len(), true);
    }

    #[test]
    fn nul_terminates() {
        check("1\0x", 1.0, 1, false);
        assert_eq!(xstrtod(b"1\0x"), Some(1.0));
    }

    #[test]
    fn xstrtod_whole_string() {
        assert_eq!(xstrtod(b"1"), Some(1.0));
        assert_eq!(xstrtod(b"0.5"), Some(0.5));
        assert_eq!(xstrtod(b"1e-1"), Some(0.1));
        assert_eq!(xstrtod(b"0x1p-2"), Some(0.25));
        assert_eq!(xstrtod(b" 1"), Some(1.0));
        assert_eq!(xstrtod(b"inf"), Some(f64::INFINITY));
        assert_eq!(xstrtod(b"-1"), Some(-1.0));
        assert!(xstrtod(b"nan").unwrap().is_nan());
        // 0 へのアンダーフローは許し、非正規化数へのアンダーフローは不正
        assert_eq!(xstrtod(b"1e-400"), Some(0.0));
        assert_eq!(xstrtod(b"0x1p-1074"), Some(f64::from_bits(1)));
        for bad in [
            "", " ", "1 ", "1x", "1e999", "1e-310", "0x", "1e", "nan(", ".",
        ] {
            assert_eq!(xstrtod(bad.as_bytes()), None, "{bad:?}");
        }
    }
}
