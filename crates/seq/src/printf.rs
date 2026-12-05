//! `-f FORMAT` の検査 (GNU seq の `long_double_format`) と、glibc の `printf` の
//! `%Lf` `%Le` `%Lg` `%La` (大文字を含む) と同じ書式で 80 ビットの値を文字列にする処理。
//!
//! 10 進数への変換は値を正確に展開してから最近接偶数で丸める (glibc と同じ結果になる)。

use crate::bignum::{self, BigUint};
use crate::f80::{Kind, F80};

/// 書式の誤り (GNU の `long_double_format` のエラー)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatError {
    /// `format %s has no %% directive`
    NoDirective,
    /// `format %s ends in %%`
    EndsInPercent,
    /// `format %s has unknown %%%c directive`
    Unknown(u8),
    /// `format %s has too many %% directives`
    TooMany,
}

impl FormatError {
    /// エラーメッセージ (`quoted` は引用した書式)。
    pub fn message(self, quoted: &str) -> Vec<u8> {
        match self {
            FormatError::NoDirective => format!("format {quoted} has no % directive").into_bytes(),
            FormatError::EndsInPercent => format!("format {quoted} ends in %").into_bytes(),
            FormatError::Unknown(c) => {
                let mut v = format!("format {quoted} has unknown %").into_bytes();
                v.push(c);
                v.extend_from_slice(b" directive");
                v
            }
            FormatError::TooMany => {
                format!("format {quoted} has too many % directives").into_bytes()
            }
        }
    }
}

/// 変換指定のフラグ。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    /// `-`: 左寄せ。
    pub left: bool,
    /// `+`: 正の数にも符号を付ける。
    pub plus: bool,
    /// ` `: 正の数の前に空白を付ける。
    pub space: bool,
    /// `#`: 常に小数点を付ける (`%g` では末尾の 0 も残す)。
    pub alt: bool,
    /// `0`: 0 で埋める。
    pub zero: bool,
}

/// 解析した書式 (`前置き %変換指定 後置き`)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spec {
    /// 変換指定の前に出力する文字列 (`%%` は `%` にしてある)。
    pub prefix: Vec<u8>,
    /// 変換指定の後ろに出力する文字列。
    pub suffix: Vec<u8>,
    pub flags: Flags,
    pub width: usize,
    pub precision: Option<usize>,
    /// 変換文字 (`e` `f` `g` `a` `E` `F` `G` `A`)。
    pub conv: u8,
}

/// 幅・精度の上限 (glibc は `INT_MAX` を超えると `EOVERFLOW` で失敗する)。
pub const MAX_WIDTH: usize = i32::MAX as usize;

impl Spec {
    /// `%.{prec}Lf` (`width` があれば `%0{width}.{prec}Lf`)。
    pub fn fixed(precision: Option<usize>, zero_width: Option<usize>) -> Spec {
        Spec {
            prefix: Vec::new(),
            suffix: Vec::new(),
            flags: Flags {
                zero: zero_width.is_some(),
                ..Flags::default()
            },
            width: zero_width.unwrap_or(0),
            precision,
            conv: b'f',
        }
    }

    /// `%Lg`。
    pub fn general() -> Spec {
        Spec {
            prefix: Vec::new(),
            suffix: Vec::new(),
            flags: Flags::default(),
            width: 0,
            precision: None,
            conv: b'g',
        }
    }

    /// glibc の `printf` が `EOVERFLOW` で失敗する幅・精度か。
    pub fn overflows(&self) -> bool {
        self.width > MAX_WIDTH || self.precision.is_some_and(|p| p > MAX_WIDTH)
    }
}

/// GNU seq の `long_double_format`。`%` の指定が 1 つで、変換文字が `efgaEFGA` であること。
pub fn parse(fmt: &[u8]) -> Result<Spec, FormatError> {
    // C 文字列として扱う (fmt[i] の先は NUL)
    let at = |i: usize| fmt.get(i).copied().unwrap_or(0);
    let mut prefix = Vec::new();
    let mut i = 0;
    while !(at(i) == b'%' && at(i + 1) != b'%') {
        if at(i) == 0 {
            return Err(FormatError::NoDirective);
        }
        prefix.push(at(i));
        i += usize::from(at(i) == b'%') + 1;
    }
    i += 1;
    let mut flags = Flags::default();
    loop {
        match at(i) {
            b'-' => flags.left = true,
            b'+' => flags.plus = true,
            b'#' => flags.alt = true,
            b'0' => flags.zero = true,
            b' ' => flags.space = true,
            // 桁区切り: C ロケールでは何もしない
            b'\'' => {}
            _ => break,
        }
        i += 1;
    }
    let (width, end) = parse_decimal(fmt, i);
    i = end;
    let mut precision = None;
    if at(i) == b'.' {
        let (p, end) = parse_decimal(fmt, i + 1);
        precision = Some(p);
        i = end;
    }
    if at(i) == b'L' {
        i += 1;
    }
    let conv = at(i);
    if conv == 0 {
        return Err(FormatError::EndsInPercent);
    }
    if !b"efgaEFGA".contains(&conv) {
        return Err(FormatError::Unknown(conv));
    }
    i += 1;
    let mut suffix = Vec::new();
    loop {
        if at(i) == b'%' && at(i + 1) != b'%' {
            return Err(FormatError::TooMany);
        }
        if at(i) == 0 {
            break;
        }
        suffix.push(at(i));
        i += usize::from(at(i) == b'%') + 1;
    }
    Ok(Spec {
        prefix,
        suffix,
        flags,
        width,
        precision,
        conv,
    })
}

/// 10 進数字の並びを読む (飽和させる)。
fn parse_decimal(s: &[u8], mut i: usize) -> (usize, usize) {
    let mut v: usize = 0;
    while let Some(&c) = s.get(i).filter(|c| c.is_ascii_digit()) {
        v = v.saturating_mul(10).saturating_add(usize::from(c - b'0'));
        i += 1;
    }
    (v, i)
}

/// 書式に従って値を文字列にする。作業用のバッファを使い回す。
#[derive(Debug)]
pub struct Formatter {
    pub spec: Spec,
    digits: Vec<u8>,
    body: Vec<u8>,
}

impl Formatter {
    pub fn new(spec: Spec) -> Self {
        Formatter {
            spec,
            digits: Vec::with_capacity(64),
            body: Vec::with_capacity(64),
        }
    }

    /// 前置き・数値・後置きを `out` に追加する。
    pub fn format(&mut self, v: F80, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.spec.prefix);
        self.format_number(v, out);
        out.extend_from_slice(&self.spec.suffix);
    }

    /// 数値の部分だけを `out` に追加する。
    pub fn format_number(&mut self, v: F80, out: &mut Vec<u8>) {
        let spec = &self.spec;
        let upper = spec.conv.is_ascii_uppercase();
        let sign: &[u8] = if v.neg {
            b"-"
        } else if spec.flags.plus {
            b"+"
        } else if spec.flags.space {
            b" "
        } else {
            b""
        };
        self.body.clear();
        // 0 で埋める場合に、符号 (と `0x`) の後ろに入れる
        let mut zero_pad_after = None;
        match v.kind {
            Kind::Inf | Kind::Nan => {
                let s: &[u8] = match (v.kind == Kind::Inf, upper) {
                    (true, false) => b"inf",
                    (true, true) => b"INF",
                    (false, false) => b"nan",
                    (false, true) => b"NAN",
                };
                self.body.extend_from_slice(s);
            }
            Kind::Zero | Kind::Finite { .. } => {
                let (mant, exp) = match v.kind {
                    Kind::Finite { mant, exp } => (mant, exp),
                    _ => (0, 0),
                };
                match spec.conv.to_ascii_lowercase() {
                    b'f' => {
                        let prec = spec.precision.unwrap_or(6);
                        fixed(
                            mant,
                            exp,
                            prec,
                            spec.flags.alt,
                            &mut self.digits,
                            &mut self.body,
                        );
                    }
                    b'e' => {
                        let prec = spec.precision.unwrap_or(6);
                        let x = significant(mant, exp, prec + 1, &mut self.digits);
                        exponential(&self.digits, x, spec.flags.alt, upper, &mut self.body);
                    }
                    b'g' => {
                        general(mant, exp, spec, upper, &mut self.digits, &mut self.body);
                    }
                    _ => {
                        hex(mant, exp, spec, upper, &mut self.body);
                        zero_pad_after = Some(2);
                    }
                }
                if spec.flags.zero && !spec.flags.left {
                    zero_pad_after.get_or_insert(0);
                }
            }
        }
        let len = sign.len() + self.body.len();
        let pad = spec.width.saturating_sub(len);
        if pad == 0 {
            out.extend_from_slice(sign);
            out.extend_from_slice(&self.body);
        } else if spec.flags.left {
            out.extend_from_slice(sign);
            out.extend_from_slice(&self.body);
            out.resize(out.len() + pad, b' ');
        } else if let Some(at) = zero_pad_after.filter(|_| spec.flags.zero) {
            out.extend_from_slice(sign);
            out.extend_from_slice(&self.body[..at]);
            out.resize(out.len() + pad, b'0');
            out.extend_from_slice(&self.body[at..]);
        } else {
            out.resize(out.len() + pad, b' ');
            out.extend_from_slice(sign);
            out.extend_from_slice(&self.body);
        }
    }
}

/// `%f`: 小数部 `prec` 桁に丸めた値。
fn fixed(mant: u64, exp: i32, prec: usize, alt: bool, digits: &mut Vec<u8>, out: &mut Vec<u8>) {
    digits.clear();
    let mut frac = split(mant, exp, digits);
    let mut int_len = digits.len();
    frac.push_digits(digits, prec);
    if frac.rest().round_up(digits.last().copied()) && increment(digits) {
        digits.insert(0, b'1');
        int_len += 1;
    }
    if int_len == 0 {
        out.push(b'0');
    } else {
        out.extend_from_slice(&digits[..int_len]);
    }
    if prec > 0 || alt {
        out.push(b'.');
    }
    out.extend_from_slice(&digits[int_len..]);
}

/// 有効数字 `n` 桁 (1 以上) に丸めた数字を `digits` に入れ、10 進の指数 (`d.ddd × 10^x` の `x`)
/// を返す。値が 0 なら数字はすべて 0 で指数も 0。
fn significant(mant: u64, exp: i32, n: usize, digits: &mut Vec<u8>) -> i64 {
    digits.clear();
    let mut frac = split(mant, exp, digits);
    let mut x;
    let rest;
    if !digits.is_empty() {
        x = digits.len() as i64 - 1;
        if digits.len() > n {
            rest = Rest::of_tail(&digits[n..], !frac.is_zero());
            digits.truncate(n);
        } else {
            frac.push_digits(digits, n - digits.len());
            rest = frac.rest();
        }
    } else if frac.is_zero() {
        digits.resize(n, b'0');
        return 0;
    } else {
        let (zeros, first) = frac.skip_zeros();
        digits.push(b'0' + first);
        x = -(zeros as i64) - 1;
        frac.push_digits(digits, n - 1);
        rest = frac.rest();
    }
    if rest.round_up(digits.last().copied()) && increment(digits) {
        // 9...9 が 10...0 になった
        digits[0] = b'1';
        x += 1;
    }
    x
}

/// `%e` の本体 (符号を除く)。
fn exponential(digits: &[u8], x: i64, alt: bool, upper: bool, out: &mut Vec<u8>) {
    out.push(digits[0]);
    if digits.len() > 1 || alt {
        out.push(b'.');
    }
    out.extend_from_slice(&digits[1..]);
    push_exponent(out, if upper { b'E' } else { b'e' }, x, 2);
}

/// 指数部 (`e+05` 等。`min_digits` 桁以上)。
fn push_exponent(out: &mut Vec<u8>, letter: u8, x: i64, min_digits: usize) {
    out.push(letter);
    out.push(if x < 0 { b'-' } else { b'+' });
    let s = x.unsigned_abs().to_string();
    for _ in s.len()..min_digits {
        out.push(b'0');
    }
    out.extend_from_slice(s.as_bytes());
}

/// `%g` の本体 (符号を除く)。
fn general(mant: u64, exp: i32, spec: &Spec, upper: bool, digits: &mut Vec<u8>, out: &mut Vec<u8>) {
    let p = match spec.precision {
        None => 6,
        Some(0) => 1,
        Some(p) => p,
    };
    let x = significant(mant, exp, p, digits);
    let alt = spec.flags.alt;
    if !alt {
        // 末尾の 0 を取り除く (先頭の 1 桁は残す)
        let keep = digits.iter().rposition(|&d| d != b'0').map_or(1, |i| i + 1);
        digits.truncate(keep);
    }
    if (x as i128) < p as i128 && x >= -4 {
        // 固定小数点: 小数部は p - 1 - x 桁 (末尾の 0 を除いた分だけ)
        if x >= 0 {
            let int_len = x as usize + 1;
            if digits.len() <= int_len {
                out.extend_from_slice(digits);
                out.resize(out.len() + int_len - digits.len(), b'0');
                if alt {
                    out.push(b'.');
                }
            } else {
                out.extend_from_slice(&digits[..int_len]);
                out.push(b'.');
                out.extend_from_slice(&digits[int_len..]);
            }
        } else {
            out.extend_from_slice(b"0.");
            out.resize(out.len() + (-x - 1) as usize, b'0');
            out.extend_from_slice(digits);
        }
    } else {
        exponential(digits, x, alt, upper, out);
    }
}

/// `%a` の本体 (符号を除く)。glibc の x86 の `long double` の形 (`0x8p-3` = 1)。
fn hex(mant: u64, exp: i32, spec: &Spec, upper: bool, out: &mut Vec<u8>) {
    let hexdigit = |d: u64| -> u8 {
        let d = d as u8;
        match (d, upper) {
            (0..=9, _) => b'0' + d,
            (_, false) => b'a' + d - 10,
            (_, true) => b'A' + d - 10,
        }
    };
    // 先頭の 1 桁は仮数の上位 4 ビット、残りの 15 桁が小数部
    let mut leading = mant >> 60;
    let mut rest = mant << 4;
    // 指数 (値 = 0xL.rrr × 2^e)
    let mut e: i64 = if mant == 0 { 0 } else { i64::from(exp) + 60 };
    // 末尾の 0 を除いた小数部の桁数
    let n_digits = if rest == 0 {
        0
    } else {
        16 - rest.trailing_zeros() as usize / 4
    };
    let prec = spec.precision.unwrap_or(n_digits);
    if mant != 0 && prec < n_digits {
        let last = if prec == 0 {
            leading
        } else {
            (rest >> (64 - 4 * prec)) & 0xf
        };
        let next = (rest >> (60 - 4 * prec)) & 0xf;
        let more = next & 7 != 0 || prec + 1 < n_digits;
        let round_up = next >= 8 && (last & 1 == 1 || more);
        // 残す桁だけにする
        rest = if prec == 0 {
            0
        } else {
            rest >> (64 - 4 * prec) << (64 - 4 * prec)
        };
        if round_up {
            let unit = if prec == 0 {
                0
            } else {
                1u64 << (64 - 4 * prec)
            };
            let (sum, carry) = rest.overflowing_add(unit);
            if prec == 0 || carry {
                rest = if prec == 0 { 0 } else { sum };
                if leading < 0xf {
                    leading += 1;
                } else {
                    leading = 1;
                    e += 4;
                }
            } else {
                rest = sum;
            }
        }
    }
    out.push(b'0');
    out.push(if upper { b'X' } else { b'x' });
    out.push(hexdigit(leading));
    if prec > 0 || spec.flags.alt {
        out.push(b'.');
    }
    for k in 0..prec.min(15) {
        out.push(hexdigit((rest >> (60 - 4 * k)) & 0xf));
    }
    if prec > 15 {
        out.resize(out.len() + prec - 15, b'0');
    }
    push_exponent(out, if upper { b'P' } else { b'p' }, e, 1);
}

/// 数字の列 (ASCII) に 1 を足す。繰り上がりがあふれたら真 (列はすべて 0 になる)。
fn increment(digits: &mut [u8]) -> bool {
    for d in digits.iter_mut().rev() {
        if *d == b'9' {
            *d = b'0';
        } else {
            *d += 1;
            return false;
        }
    }
    true
}

/// 生成した桁より後ろの部分 (丸めの判定用)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rest {
    Zero,
    Below,
    Half,
    Above,
}

impl Rest {
    /// 最近接偶数丸めで切り上げるか (`last` は残す最後の桁)。
    fn round_up(self, last: Option<u8>) -> bool {
        match self {
            Rest::Above => true,
            Rest::Half => last.is_some_and(|d| (d - b'0') & 1 == 1),
            Rest::Zero | Rest::Below => false,
        }
    }

    /// 10 進の桁の並び `tail` (とその後ろに 0 でない部分があるか) の分類。
    fn of_tail(tail: &[u8], more: bool) -> Rest {
        let Some((&first, after)) = tail.split_first() else {
            unreachable!("tail must not be empty");
        };
        let nonzero_after = more || after.iter().any(|&d| d != b'0');
        match first.cmp(&b'5') {
            std::cmp::Ordering::Greater => Rest::Above,
            std::cmp::Ordering::Equal if nonzero_after => Rest::Above,
            std::cmp::Ordering::Equal => Rest::Half,
            std::cmp::Ordering::Less if first == b'0' && !nonzero_after => Rest::Zero,
            std::cmp::Ordering::Less => Rest::Below,
        }
    }
}

/// 小数部 (`f / 2^s`、`f < 2^s`) の 10 進の桁を順に作る。
enum Frac {
    /// `s <= 120` (10 倍しても `u128` に収まる)。
    Small {
        f: u128,
        s: u32,
    },
    Big {
        f: BigUint,
        s: u64,
    },
}

impl Frac {
    fn is_zero(&self) -> bool {
        match self {
            Frac::Small { f, .. } => *f == 0,
            Frac::Big { f, .. } => f.is_zero(),
        }
    }

    fn next_digit(&mut self) -> u8 {
        match self {
            Frac::Small { f, s } => {
                *f *= 10;
                let d = (*f >> *s) as u8;
                *f &= (1u128 << *s) - 1;
                d
            }
            Frac::Big { f, s } => {
                f.mul_add_small(10, 0);
                let d = f.high_u64(*s) as u8;
                f.truncate_bits(*s);
                d
            }
        }
    }

    /// 次の `k` 桁を追加する。
    fn push_digits(&mut self, out: &mut Vec<u8>, k: usize) {
        if self.is_zero() {
            out.resize(out.len() + k, b'0');
            return;
        }
        match self {
            Frac::Small { .. } => {
                for _ in 0..k {
                    let d = self.next_digit();
                    out.push(b'0' + d);
                }
            }
            Frac::Big { f, s } => {
                let mut k = k;
                while k > 0 {
                    if f.is_zero() {
                        out.resize(out.len() + k, b'0');
                        return;
                    }
                    let c = k.min(9);
                    f.mul_add_small(10u32.pow(c as u32), 0);
                    let chunk = f.high_u64(*s) as u32;
                    f.truncate_bits(*s);
                    let mut buf = Vec::with_capacity(9);
                    bignum::push_9digits(&mut buf, chunk);
                    out.extend_from_slice(&buf[9 - c..]);
                    k -= c;
                }
            }
        }
    }

    /// 先頭の 0 の桁を読み飛ばし、(0 の桁数, 最初の 0 でない桁) を返す。0 でないこと。
    fn skip_zeros(&mut self) -> (u64, u8) {
        let mut zeros = 0;
        if let Frac::Big { f, s } = self {
            // 値は 2^(bit_len - s) 未満なので、少なくとも
            // floor((s - bit_len) × log10(2)) 桁は 0 (誤差を見込んで 1 桁減らす)
            let gap = *s - f.bit_len();
            let skip = ((gap as f64 * std::f64::consts::LOG10_2) as u64).saturating_sub(1);
            f.mul_pow10(skip);
            zeros = skip;
        }
        loop {
            let d = self.next_digit();
            if d != 0 {
                return (zeros, d);
            }
            zeros += 1;
        }
    }

    fn rest(&self) -> Rest {
        match self {
            Frac::Small { f, s } => {
                if *f == 0 {
                    Rest::Zero
                } else {
                    let half = 1u128 << (*s - 1);
                    match (*f).cmp(&half) {
                        std::cmp::Ordering::Less => Rest::Below,
                        std::cmp::Ordering::Equal => Rest::Half,
                        std::cmp::Ordering::Greater => Rest::Above,
                    }
                }
            }
            Frac::Big { f, s } => {
                if f.is_zero() {
                    Rest::Zero
                } else if !f.bit(*s - 1) {
                    Rest::Below
                } else if f.any_below(*s - 1) {
                    Rest::Above
                } else {
                    Rest::Half
                }
            }
        }
    }
}

/// `mant × 2^exp` の整数部の 10 進の桁を `int_digits` に入れ (0 なら何も入れない)、
/// 小数部を返す。
fn split(mant: u64, exp: i32, int_digits: &mut Vec<u8>) -> Frac {
    if mant == 0 {
        return Frac::Small { f: 0, s: 0 };
    }
    if exp >= 0 {
        if exp <= 64 {
            push_u128(int_digits, u128::from(mant) << exp);
        } else {
            let mut n = BigUint::from_u128(u128::from(mant));
            n.shl(exp as u64);
            n.push_decimal(int_digits);
        }
        return Frac::Small { f: 0, s: 0 };
    }
    let s = exp.unsigned_abs();
    if s < 64 {
        let int = mant >> s;
        if int != 0 {
            push_u128(int_digits, u128::from(int));
        }
        Frac::Small {
            f: u128::from(mant & ((1u64 << s) - 1)),
            s,
        }
    } else if s <= 120 {
        Frac::Small {
            f: u128::from(mant),
            s,
        }
    } else {
        Frac::Big {
            f: BigUint::from_u128(u128::from(mant)),
            s: u64::from(s),
        }
    }
}

/// `v` (0 以外) の 10 進表記を追加する。
fn push_u128(out: &mut Vec<u8>, mut v: u128) {
    let mut buf = [0u8; 40];
    let mut i = buf.len();
    while v != 0 {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
    }
    out.extend_from_slice(&buf[i..]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::f80::xstrtold;

    fn fmt(spec: &str, v: &str) -> String {
        let mut f = Formatter::new(parse(spec.as_bytes()).unwrap());
        let mut out = Vec::new();
        f.format(xstrtold(v.as_bytes()).unwrap(), &mut out);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn parse_errors() {
        assert_eq!(parse(b"abc"), Err(FormatError::NoDirective));
        assert_eq!(parse(b"%%"), Err(FormatError::NoDirective));
        assert_eq!(parse(b"abc%"), Err(FormatError::EndsInPercent));
        assert_eq!(parse(b"%5.3L"), Err(FormatError::EndsInPercent));
        assert_eq!(parse(b"%d"), Err(FormatError::Unknown(b'd')));
        assert_eq!(parse(b"%lf"), Err(FormatError::Unknown(b'l')));
        assert_eq!(parse(b"%f%g"), Err(FormatError::TooMany));
        assert_eq!(parse(b"%f%"), Err(FormatError::TooMany));
        let s = parse(b"a%%b%-+#0 '12.3Lgc%%d").unwrap();
        assert_eq!(s.prefix, b"a%b");
        assert_eq!(s.suffix, b"c%d");
        assert_eq!((s.width, s.precision, s.conv), (12, Some(3), b'g'));
    }

    #[test]
    fn fixed_and_exponential() {
        assert_eq!(fmt("%f", "1"), "1.000000");
        assert_eq!(fmt("%.0f", "0.5"), "0");
        assert_eq!(fmt("%.0f", "1.5"), "2");
        assert_eq!(fmt("%.0f", "2.5"), "2");
        assert_eq!(fmt("%#.0f", "2"), "2.");
        assert_eq!(fmt("%.1f", "0.25"), "0.2");
        assert_eq!(fmt("%.20f", "0.1"), "0.10000000000000000000");
        assert_eq!(fmt("%.25f", "0.1"), "0.1000000000000000000013553");
        assert_eq!(fmt("%e", "0"), "0.000000e+00");
        assert_eq!(fmt("%e", "123456"), "1.234560e+05");
        assert_eq!(fmt("%.2E", "-9.999"), "-1.00E+01");
        assert_eq!(fmt("%+08.2f", "3.14159"), "+0003.14");
        assert_eq!(fmt("%-8.2f|", "3.14159"), "3.14    |");
        assert_eq!(fmt("% f", "1"), " 1.000000");
        assert_eq!(fmt("%010f", "inf"), "       inf");
        assert_eq!(fmt("%e", "1e-4900"), "1.000000e-4900");
        assert_eq!(fmt("%.3e", "1e4932"), "1.000e+4932");
    }

    #[test]
    fn general_format() {
        assert_eq!(fmt("%g", "0"), "0");
        assert_eq!(fmt("%g", "-0"), "-0");
        assert_eq!(fmt("%g", "100000"), "100000");
        assert_eq!(fmt("%g", "1000000"), "1e+06");
        assert_eq!(fmt("%g", "0.0001"), "0.0001");
        assert_eq!(fmt("%g", "0.00001"), "1e-05");
        assert_eq!(fmt("%g", "0.1"), "0.1");
        assert_eq!(fmt("%g", "123.456789"), "123.457");
        assert_eq!(fmt("%#g", "1"), "1.00000");
        assert_eq!(fmt("%.0g", "15"), "2e+01");
        assert_eq!(fmt("%G", "1e-10"), "1E-10");
        assert_eq!(fmt("%g", "999999.5"), "1e+06");
    }

    #[test]
    fn hexadecimal() {
        assert_eq!(fmt("%a", "1"), "0x8p-3");
        assert_eq!(fmt("%a", "2"), "0x8p-2");
        assert_eq!(fmt("%a", "3"), "0xcp-2");
        assert_eq!(fmt("%a", "0.1"), "0xc.ccccccccccccccdp-7");
        assert_eq!(fmt("%A", "0.1"), "0XC.CCCCCCCCCCCCCCDP-7");
        assert_eq!(fmt("%a", "0"), "0x0p+0");
        assert_eq!(fmt("%.0a", "0x1.fp0"), "0x1p+1");
        assert_eq!(fmt("%.1a", "0.1"), "0xc.dp-7");
        assert_eq!(fmt("%#a", "1"), "0x8.p-3");
        assert_eq!(fmt("%010a", "1"), "0x00008p-3");
        assert_eq!(fmt("%a", "0x1p-16445"), "0x0.000000000000001p-16385");
    }
}
