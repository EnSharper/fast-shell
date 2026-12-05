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
    // pseudo-denormal で表示する値が実際の値と異なる場合は、両者が 2^63 ulp 以上離れているため
    // どの精度でも読み戻しは一致せず、上限の精度で表示される
    let start = if shown != actual {
        LDBL_PREC_BOUND
    } else if below_min {
        1
    } else {
        LDBL_DIG
    };
    let (digits, exp) = shortest_digits(shown.0, shown.1, start);
    let ascii: Vec<u8> = digits.iter().map(|d| b'0' + d).collect();
    push_g(out, negative, &ascii, exp);
}

/// `m * 2^e` (m > 0) を精度 `start` から `LDBL_PREC_BOUND` まで順に 10 進数に丸め
/// (最近接偶数丸め)、80 ビット拡張精度に読み戻して元の値になる最初のものを返す
/// (上限の精度ならそのまま返す)。戻り値は (各桁 0〜9, 10 進の指数)。
///
/// Steele & White (Dragon4) と同じく、値を `num / den` (1 以上 10 未満) と表し、
/// 1 桁ずつ取り出す。読み戻しの判定は、丸めの範囲の端までの距離 (`lo` / `hi`) と
/// 残り (`num`) を同じ尺度で比べて行う。
fn shortest_digits(m: u64, e: i32, start: usize) -> (Vec<u8>, i32) {
    // 値 = m * x / den、丸めの範囲の半分の幅 = g * x / (4 * den) (下側の g は 1 か 2、上側は 2)
    let mut num;
    let mut den;
    let mut x;
    let est = ((63 - m.leading_zeros()) as f64 + f64::from(e)) * std::f64::consts::LOG10_2;
    let mut k = est.floor() as i32;
    if k >= 0 {
        x = Big::from_u64(1);
        den = pow10(k.unsigned_abs());
    } else {
        x = pow10(k.unsigned_abs());
        den = Big::from_u64(1);
    }
    if e >= 0 {
        x.shl(e as u32);
    } else {
        den.shl(e.unsigned_abs());
    }
    num = x.clone();
    num.mul_small(m);
    // 見積もりの補正 (1 <= num / den < 10 にする)
    loop {
        let mut ten_den = den.clone();
        ten_den.mul_small(10);
        if num >= ten_den {
            den = ten_den;
            k += 1;
        } else if num < den {
            num.mul_small(10);
            x.mul_small(10);
            k -= 1;
        } else {
            break;
        }
    }
    num.shl(2);
    den.shl(2);
    let g_lo = if m == 1 << 63 && e > LDBL_EMIN { 1 } else { 2 };
    let mut lo = x.clone();
    lo.mul_small(g_lo);
    let mut hi = x;
    hi.mul_small(2);
    let even = m % 2 == 0;

    let mut digits: Vec<u8> = Vec::with_capacity(LDBL_PREC_BOUND + 1);
    for prec in 1..=LDBL_PREC_BOUND {
        let d = num.div_digit(&den);
        digits.push(d);
        if prec >= start {
            // 残り num / den (最後の桁の単位) で丸めの向きを決める
            let mut twice = num.clone();
            twice.shl(1);
            let up = match twice.cmp(&den) {
                std::cmp::Ordering::Greater => true,
                std::cmp::Ordering::Less => false,
                std::cmp::Ordering::Equal => d % 2 == 1,
            };
            let round_trips = if up {
                // 切り上げた値と元の値の差 (den - num) が上側の幅より小さいか
                let mut sum = num.clone();
                sum.add_assign(&hi);
                match sum.cmp(&den) {
                    std::cmp::Ordering::Greater => true,
                    std::cmp::Ordering::Equal => even,
                    std::cmp::Ordering::Less => false,
                }
            } else {
                match num.cmp(&lo) {
                    std::cmp::Ordering::Less => true,
                    std::cmp::Ordering::Equal => even,
                    std::cmp::Ordering::Greater => false,
                }
            };
            if round_trips || prec == LDBL_PREC_BOUND {
                if up {
                    round_up(&mut digits, &mut k);
                }
                return (digits, k);
            }
        }
        num.mul_small(10);
        lo.mul_small(10);
        hi.mul_small(10);
    }
    unreachable!("the loop returns at LDBL_PREC_BOUND")
}

/// 10 進の桁の列を 1 単位切り上げる (桁があふれたら指数を増やす)。
fn round_up(digits: &mut Vec<u8>, exp: &mut i32) {
    for d in digits.iter_mut().rev() {
        if *d == 9 {
            *d = 0;
        } else {
            *d += 1;
            return;
        }
    }
    let len = digits.len();
    digits.insert(0, 1);
    digits.truncate(len);
    *exp += 1;
}

thread_local! {
    /// 10 の冪のキャッシュ (`POW10[k]` = 10^k)。
    ///
    /// 指数に応じて必要な分だけ伸ばす。`long double` の最大の指数 (10^4951 程度) まで使うと、
    /// 合計でおよそ 5 MB (10^k は約 0.42k バイト) になる。
    static POW10: std::cell::RefCell<Vec<Big>> = std::cell::RefCell::new(vec![Big::from_u64(1)]);
}

/// 10^n。
fn pow10(n: u32) -> Big {
    POW10.with(|cache| {
        let mut cache = cache.borrow_mut();
        while cache.len() <= n as usize {
            let mut next = cache[cache.len() - 1].clone();
            next.mul_small(10);
            cache.push(next);
        }
        cache[n as usize].clone()
    })
}

/// 最小限の多倍長の非負整数 (64 ビットの桁、下位から)。
#[derive(Clone, Debug, PartialEq, Eq)]
struct Big(Vec<u64>);

impl Big {
    fn from_u64(v: u64) -> Big {
        let mut b = Big(vec![v]);
        b.trim();
        b
    }

    fn trim(&mut self) {
        while self.0.last() == Some(&0) {
            self.0.pop();
        }
    }

    fn mul_small(&mut self, k: u64) {
        let mut carry = 0u128;
        for limb in &mut self.0 {
            let v = u128::from(*limb) * u128::from(k) + carry;
            *limb = v as u64;
            carry = v >> 64;
        }
        if carry != 0 {
            self.0.push(carry as u64);
        }
        self.trim();
    }

    fn add_assign(&mut self, other: &Big) {
        if self.0.len() < other.0.len() {
            self.0.resize(other.0.len(), 0);
        }
        let mut carry = false;
        for (i, limb) in self.0.iter_mut().enumerate() {
            let o = other.0.get(i).copied().unwrap_or(0);
            if o == 0 && !carry && i >= other.0.len() {
                break;
            }
            let (v, c1) = limb.overflowing_add(o);
            let (v, c2) = v.overflowing_add(u64::from(carry));
            *limb = v;
            carry = c1 || c2;
        }
        if carry {
            self.0.push(1);
        }
    }

    fn shl(&mut self, bits: u32) {
        if self.0.is_empty() || bits == 0 {
            return;
        }
        let words = (bits / 64) as usize;
        let rem = bits % 64;
        if rem != 0 {
            let mut carry = 0u64;
            for limb in &mut self.0 {
                let v = (*limb << rem) | carry;
                carry = *limb >> (64 - rem);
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

    /// 上位 2 桁から求めた近似値 (`2^(64 * (len - 2))` 単位)。
    fn top(&self, len: usize) -> f64 {
        let at = |i: usize| self.0.get(i).copied().unwrap_or(0) as f64;
        at(len - 1) * 18_446_744_073_709_551_616.0 + if len >= 2 { at(len - 2) } else { 0.0 }
    }

    /// `self < 10 * den` のとき、商 `q = floor(self / den)` を求めて `self -= q * den` とし、`q` を返す。
    fn div_digit(&mut self, den: &Big) -> u8 {
        let len = den.0.len().max(self.0.len());
        let ratio = self.top(len) / den.top(len);
        let mut q = (ratio as u64).min(9);
        if q > 0 {
            // self -= q * den (下回ったら den を 1 回足し戻す)
            self.0.resize(len, 0);
            let mut borrow = 0u128;
            let mut carry = 0u128;
            for (i, limb) in self.0.iter_mut().enumerate() {
                let p = u128::from(den.0.get(i).copied().unwrap_or(0)) * u128::from(q) + carry;
                carry = p >> 64;
                let sub = u128::from(p as u64) + borrow;
                let cur = u128::from(*limb);
                if cur >= sub {
                    *limb = (cur - sub) as u64;
                    borrow = 0;
                } else {
                    *limb = (cur + (1u128 << 64) - sub) as u64;
                    borrow = 1;
                }
            }
            if borrow != 0 || carry != 0 {
                // 負になった (2^(64 * len) を法とした値) ので den を足し戻す
                let mut c = false;
                for (i, limb) in self.0.iter_mut().enumerate() {
                    let o = den.0.get(i).copied().unwrap_or(0);
                    let (v, c1) = limb.overflowing_add(o);
                    let (v, c2) = v.overflowing_add(u64::from(c));
                    *limb = v;
                    c = c1 || c2;
                }
                q -= 1;
            }
            self.trim();
        }
        while *self >= *den {
            self.sub_assign(den);
            q += 1;
        }
        q as u8
    }

    /// `self -= other` (`self >= other` であること)。
    fn sub_assign(&mut self, other: &Big) {
        let mut borrow = false;
        for (i, limb) in self.0.iter_mut().enumerate() {
            let o = other.0.get(i).copied().unwrap_or(0);
            let (v, b1) = limb.overflowing_sub(o);
            let (v, b2) = v.overflowing_sub(u64::from(borrow));
            *limb = v;
            borrow = b1 || b2;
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
