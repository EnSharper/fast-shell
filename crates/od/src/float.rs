//! 浮動小数点数の書式化 (gnulib の `ftoastr` / `dtoastr` / `ldtoastr`)。
//!
//! gnulib は精度 `P` を `FLT_DIG` 等 (値が正規化数の最小値より小さければ 1) から 1 ずつ
//! 増やしながら `%.*g` で書式化し、`strtod` 等で読み戻して元の値に戻る最初の文字列を使う
//! (`P` が上限 `_GL_*_PREC_BOUND` に達したらそれを使う)。
//!
//! - `float` / `double` は Rust の正確な書式化 (`{:.*e}`。glibc と同じく最近接偶数丸め) と
//!   読み戻し (`str::parse`。正しく丸める) で同じ手順をたどる。
//! - `long double` (x87 の 80 ビット拡張精度) は Rust に型が無いため、多倍長整数で
//!   10 進の桁を正確に求め、読み戻しは「その 10 進数が元の値の丸めの範囲に入るか」で判定する。
//!   glibc の `printf` は x87 の不正な表現 (unnormal 等) を `nan` と表示し、
//!   pseudo-denormal (指数 0 で整数ビットが 1) は独特の値として表示するので、それに合わせる。

/// `%.{prec}g` の書式化結果を `out` に追加する。
///
/// `digits` は丸め済みの有効数字 (ASCII。長さが精度)、`exp` は 10 進の指数
/// (値は `d.ddd * 10^exp`)。
fn push_g(out: &mut Vec<u8>, negative: bool, digits: &[u8], exp: i32) {
    let prec = digits.len() as i32;
    if negative {
        out.push(b'-');
    }
    // 末尾の 0 を除いた有効桁
    let trimmed = |ds: &[u8]| -> usize {
        let mut n = ds.len();
        while n > 0 && ds[n - 1] == b'0' {
            n -= 1;
        }
        n
    };
    if exp < -4 || exp >= prec {
        out.push(digits[0]);
        let frac = &digits[1..];
        let n = trimmed(frac);
        if n > 0 {
            out.push(b'.');
            out.extend_from_slice(&frac[..n]);
        }
        out.push(b'e');
        out.push(if exp < 0 { b'-' } else { b'+' });
        let e = exp.unsigned_abs();
        if e < 10 {
            out.push(b'0');
        }
        out.extend_from_slice(e.to_string().as_bytes());
    } else if exp >= 0 {
        let int_len = exp as usize + 1;
        out.extend_from_slice(&digits[..int_len]);
        let frac = &digits[int_len..];
        let n = trimmed(frac);
        if n > 0 {
            out.push(b'.');
            out.extend_from_slice(&frac[..n]);
        }
    } else {
        // 0.000ddd
        let n = trimmed(digits);
        out.extend_from_slice(b"0.");
        for _ in 0..(-exp - 1) {
            out.push(b'0');
        }
        out.extend_from_slice(&digits[..n]);
    }
}

/// Rust の `{:.*e}` の出力を (負か, 桁, 指数) に分解する。
fn split_sci(s: &str) -> (bool, Vec<u8>, i32) {
    let (negative, s) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let (mantissa, exp) = s.split_once('e').unwrap_or((s, "0"));
    let digits: Vec<u8> = mantissa.bytes().filter(|&c| c != b'.').collect();
    (negative, digits, exp.parse().unwrap_or(0))
}

macro_rules! native_ftoastr {
    ($name:ident, $t:ty, $dig:expr, $bound:expr) => {
        /// gnulib の同名の関数と同じ文字列を `out` に追加する。
        pub fn $name(x: $t, out: &mut Vec<u8>) {
            if x.is_nan() {
                out.extend_from_slice(if x.is_sign_negative() {
                    b"-nan"
                } else {
                    b"nan"
                });
                return;
            }
            if x.is_infinite() {
                out.extend_from_slice(if x < 0.0 { b"-inf" } else { b"inf" });
                return;
            }
            let start = if x.abs() < <$t>::MIN_POSITIVE {
                1
            } else {
                $dig
            };
            let mut prec = start;
            loop {
                let s = format!("{:.*e}", prec - 1, x);
                if prec >= $bound || s.parse::<$t>() == Ok(x) {
                    let (negative, digits, exp) = split_sci(&s);
                    push_g(out, negative, &digits, exp);
                    return;
                }
                prec += 1;
            }
        }
    };
}

native_ftoastr!(ftoastr, f32, 6, 9);
native_ftoastr!(dtoastr, f64, 15, 17);

/// `LDBL_DIG`。
const LDBL_DIG: usize = 18;
/// `_GL_LDBL_PREC_BOUND`。
const LDBL_PREC_BOUND: usize = 21;
/// 最小の指数 (指数部 0 と 1 の値の 2 の冪。仮数は 64 ビットの整数として扱う)。
const LDBL_EMIN: i32 = 1 - 16383 - 63;

/// x87 の 80 ビット拡張精度 (リトルエンディアンの 10 バイト) を `ldtoastr` と同じく書式化する。
pub fn ldtoastr(bytes: &[u8; 10], out: &mut Vec<u8>) {
    let mut m = [0u8; 8];
    m.copy_from_slice(&bytes[..8]);
    let mant = u64::from_le_bytes(m);
    let se = u16::from_le_bytes([bytes[8], bytes[9]]);
    let negative = se & 0x8000 != 0;
    let e = i32::from(se & 0x7fff);
    let top = mant >> 63 != 0;
    let low = mant & !(1 << 63);

    let nan = || -> &'static [u8] {
        if negative {
            b"-nan"
        } else {
            b"nan"
        }
    };
    // glibc の printf が表示する値 (仮数, 2 の指数) と、読み戻しの比較に使う実際の値
    let (shown, actual) = if e == 0x7fff {
        if top && low == 0 {
            out.extend_from_slice(if negative { b"-inf" } else { b"inf" });
        } else {
            out.extend_from_slice(nan());
        }
        return;
    } else if e == 0 {
        if mant == 0 {
            out.extend_from_slice(if negative { b"-0" } else { b"0" });
            return;
        }
        // pseudo-denormal (整数ビットが 1) は、glibc では整数ビットを除いた値
        // (残りが 0 なら整数ビットのみ) として表示される
        let shown = if top && low != 0 { low } else { mant };
        ((shown, LDBL_EMIN), (mant, LDBL_EMIN))
    } else if !top {
        // unnormal: glibc は nan と表示し、x87 の比較は常に偽になる
        out.extend_from_slice(nan());
        return;
    } else {
        ((mant, e - 16383 - 63), (mant, e - 16383 - 63))
    };

    // 正規化数の最小値 (2^-16382) より小さければ精度 1 から始める
    let below_min = actual.0 >> 63 == 0;
    let start = if below_min { 1 } else { LDBL_DIG };
    let (digits, exp10, sticky) = exact_digits(shown.0, shown.1, LDBL_PREC_BOUND + 1);
    for prec in start..=LDBL_PREC_BOUND {
        let (rounded, exp) = round_digits(&digits, exp10, sticky, prec);
        if prec == LDBL_PREC_BOUND || round_trips(&rounded, exp, actual.0, actual.1) {
            let ascii: Vec<u8> = rounded.iter().map(|d| b'0' + d).collect();
            push_g(out, negative, &ascii, exp);
            return;
        }
    }
}

/// `m * 2^e` (m > 0) の 10 進の先頭 `n` 桁 (各 0〜9)、10 進の指数、残りが 0 でないかを求める。
fn exact_digits(m: u64, e: i32, n: usize) -> (Vec<u8>, i32, bool) {
    let mut num = Big::from_u64(m);
    let mut den = Big::from_u64(1);
    if e >= 0 {
        num.shl(e as u32);
    } else {
        den.shl(e.unsigned_abs());
    }
    // 10 進の指数を見積もってから補正する
    let est = ((63 - m.leading_zeros()) as f64 + f64::from(e)) * std::f64::consts::LOG10_2;
    let mut k = est.floor() as i32;
    if k >= 0 {
        den.mul_pow10(k as u32);
    } else {
        num.mul_pow10(k.unsigned_abs());
    }
    loop {
        let mut ten_den = den.clone();
        ten_den.mul_small(10);
        if num >= ten_den {
            den = ten_den;
            k += 1;
        } else if num < den {
            num.mul_small(10);
            k -= 1;
        } else {
            break;
        }
    }
    let mut digits = Vec::with_capacity(n);
    for _ in 0..n {
        let mut d = 0;
        while num >= den {
            num.sub_assign(&den);
            d += 1;
        }
        digits.push(d);
        num.mul_small(10);
    }
    (digits, k, !num.is_zero())
}

/// 正確な桁 `digits` (と残りの有無 `sticky`) を `prec` 桁に最近接偶数で丸める。
fn round_digits(digits: &[u8], exp: i32, sticky: bool, prec: usize) -> (Vec<u8>, i32) {
    let mut out = digits[..prec].to_vec();
    let rest = &digits[prec..];
    let up = match rest.first() {
        None => false,
        Some(&d) if d > 5 => true,
        Some(&d) if d < 5 => false,
        Some(_) => sticky || rest[1..].iter().any(|&d| d != 0) || out[prec - 1] % 2 == 1,
    };
    let mut exp = exp;
    if up {
        let mut i = prec;
        loop {
            if i == 0 {
                out.insert(0, 1);
                out.truncate(prec);
                exp += 1;
                break;
            }
            i -= 1;
            if out[i] == 9 {
                out[i] = 0;
            } else {
                out[i] += 1;
                break;
            }
        }
    }
    (out, exp)
}

/// 10 進数 `0.d1d2... * 10^(exp+1)` を 80 ビット拡張精度に丸めると `m * 2^e` になるか。
fn round_trips(digits: &[u8], exp: i32, m: u64, e: i32) -> bool {
    // 正規化 (指数が最小値より大きければ仮数の最上位ビットを 1 にする)
    let (mut m, mut e) = (m, e);
    while m >> 63 == 0 && e > LDBL_EMIN {
        m <<= 1;
        e -= 1;
    }
    // 10 進数の整数部 D と指数 t (値は D * 10^t)
    let mut d = Big::from_u64(0);
    for &dig in digits {
        d.mul_small(10);
        d.add_small(u32::from(dig));
    }
    let t = exp - (digits.len() as i32 - 1);
    // 丸めの範囲の端は (4m ± g) * 2^(e-2)
    let g_lo: u64 = if m == 1 << 63 && e > LDBL_EMIN { 1 } else { 2 };
    let m4 = u128::from(m) * 4;
    let lo = m4 - u128::from(g_lo);
    let hi = m4 + 2;
    let cmp = |a: u128| -> std::cmp::Ordering {
        // D * 10^t と a * 2^(e-2) を比べる
        let mut l = d.clone();
        let mut r = Big::from_u128(a);
        let p2 = t - (e - 2);
        if p2 >= 0 {
            l.shl(p2 as u32);
        } else {
            r.shl(p2.unsigned_abs());
        }
        if t >= 0 {
            l.mul_pow5(t as u32);
        } else {
            r.mul_pow5(t.unsigned_abs());
        }
        l.cmp(&r)
    };
    let even = m % 2 == 0;
    let above_lo = match cmp(lo) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Equal => even,
        std::cmp::Ordering::Less => false,
    };
    if !above_lo {
        return false;
    }
    match cmp(hi) {
        std::cmp::Ordering::Less => true,
        std::cmp::Ordering::Equal => even,
        std::cmp::Ordering::Greater => false,
    }
}

/// 最小限の多倍長の非負整数 (32 ビットの桁、下位から)。
#[derive(Clone, Debug, PartialEq, Eq)]
struct Big(Vec<u32>);

impl Big {
    fn from_u64(v: u64) -> Big {
        let mut b = Big(vec![v as u32, (v >> 32) as u32]);
        b.trim();
        b
    }

    fn from_u128(v: u128) -> Big {
        let mut b = Big((0..4).map(|i| (v >> (32 * i)) as u32).collect());
        b.trim();
        b
    }

    fn trim(&mut self) {
        while self.0.last() == Some(&0) {
            self.0.pop();
        }
    }

    fn is_zero(&self) -> bool {
        self.0.is_empty()
    }

    fn mul_small(&mut self, k: u32) {
        let mut carry = 0u64;
        for limb in &mut self.0 {
            let v = u64::from(*limb) * u64::from(k) + carry;
            *limb = v as u32;
            carry = v >> 32;
        }
        if carry != 0 {
            self.0.push(carry as u32);
        }
        self.trim();
    }

    fn add_small(&mut self, k: u32) {
        let mut carry = u64::from(k);
        for limb in &mut self.0 {
            if carry == 0 {
                return;
            }
            let v = u64::from(*limb) + carry;
            *limb = v as u32;
            carry = v >> 32;
        }
        if carry != 0 {
            self.0.push(carry as u32);
        }
    }

    fn mul_pow5(&mut self, mut n: u32) {
        // 5^13 は u32 に収まる
        while n >= 13 {
            self.mul_small(1_220_703_125);
            n -= 13;
        }
        if n > 0 {
            self.mul_small(5u32.pow(n));
        }
    }

    fn mul_pow10(&mut self, n: u32) {
        self.mul_pow5(n);
        self.shl(n);
    }

    fn shl(&mut self, bits: u32) {
        if self.is_zero() || bits == 0 {
            return;
        }
        let words = (bits / 32) as usize;
        let rem = bits % 32;
        if rem != 0 {
            let mut carry = 0u32;
            for limb in &mut self.0 {
                let v = (*limb << rem) | carry;
                carry = *limb >> (32 - rem);
                *limb = v;
            }
            if carry != 0 {
                self.0.push(carry);
            }
        }
        if words > 0 {
            self.0.splice(0..0, std::iter::repeat_n(0, words));
        }
    }

    /// `self -= other` (`self >= other` であること)。
    fn sub_assign(&mut self, other: &Big) {
        let mut borrow = 0i64;
        for (i, limb) in self.0.iter_mut().enumerate() {
            let o = i64::from(other.0.get(i).copied().unwrap_or(0));
            let mut v = i64::from(*limb) - o - borrow;
            if v < 0 {
                v += 1 << 32;
                borrow = 1;
            } else {
                borrow = 0;
            }
            *limb = v as u32;
        }
        self.trim();
    }
}

impl PartialOrd for Big {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Big {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0
            .len()
            .cmp(&other.0.len())
            .then_with(|| self.0.iter().rev().cmp(other.0.iter().rev()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(x: f32) -> String {
        let mut out = Vec::new();
        ftoastr(x, &mut out);
        String::from_utf8(out).unwrap()
    }

    fn d(x: f64) -> String {
        let mut out = Vec::new();
        dtoastr(x, &mut out);
        String::from_utf8(out).unwrap()
    }

    fn ld(mant: u64, se: u16) -> String {
        let mut b = [0u8; 10];
        b[..8].copy_from_slice(&mant.to_le_bytes());
        b[8..].copy_from_slice(&se.to_le_bytes());
        let mut out = Vec::new();
        ldtoastr(&b, &mut out);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn floats() {
        assert_eq!(f(1.0), "1");
        assert_eq!(f(0.1), "0.1");
        assert_eq!(f(-9.711_371e23), "-9.711371e+23");
        assert_eq!(f(f32::from_bits(5)), "7e-45");
        assert_eq!(f(-0.0), "-0");
        assert_eq!(f(1e-5), "1e-05");
        assert_eq!(f(123456.0), "123456");
        assert_eq!(f(1234567.0), "1234567");
        assert_eq!(f(f32::NAN), "nan");
        assert_eq!(f(f32::NEG_INFINITY), "-inf");
        assert_eq!(d(1.875), "1.875");
        assert_eq!(d(0.1), "0.1");
        assert_eq!(d(f64::from_bits(1)), "5e-324");
        assert_eq!(d(1.412_787_123_944_261e156), "1.412787123944261e+156");
        assert_eq!(d(0.0001), "0.0001");
        assert_eq!(d(1e16), "1e+16");
    }

    #[test]
    fn long_doubles() {
        assert_eq!(ld(0x8000_0000_0000_0000, 0x3fff), "1");
        assert_eq!(ld(0xcccc_cccc_cccc_d000, 0x3ffb), "0.10000000000000000555");
        assert_eq!(ld(0, 0x3fff), "nan");
        assert_eq!(ld(0x8000_0000_0000_0000, 0x7fff), "inf");
        assert_eq!(ld(0xc000_0000_0000_0000, 0xffff), "-nan");
        assert_eq!(ld(1, 0), "4e-4951");
        assert_eq!(ld(0x3f80_0000, 0), "3.883425044e-4942");
        assert_eq!(ld(u64::MAX, 0x7ffe), "1.189731495357231765e+4932");
        assert_eq!(ld(0x8000_0000_0000_0000, 1), "3.3621031431120935063e-4932");
        assert_eq!(ld(0x7fff_ffff_ffff_ffff, 0), "3.362103143112093506e-4932");
        // pseudo-denormal
        assert_eq!(ld(0x8000_0000_0000_0000, 0), "3.3621031431120935063e-4932");
        assert_eq!(ld(0x8000_0000_0000_0001, 0), "3.64519953188247460253e-4951");
        assert_eq!(ld(0xc000_0000_0000_0000, 0), "1.68105157155604675313e-4932");
        assert_eq!(ld(0x4000_0000_0000_0000, 0), "1.681051571556046753e-4932");
        assert_eq!(ld(0, 0x8000), "-0");
    }
}
