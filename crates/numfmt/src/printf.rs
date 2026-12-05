//! seq の printf.rs の複製 (numfmt で使う部分だけ。共通化の候補)。glibc の `printf` の
//! `%Lf` `%Le` `%Lg` `%La` (大文字を含む) と同じ書式で 80 ビットの値を文字列にする処理。
//!
//! 10 進数への変換は値を正確に展開してから最近接偶数で丸める (glibc と同じ結果になる)。

use crate::bignum::{self, BigUint};
use crate::f80::{Kind, F80};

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
}

/// 書式化した文字列。`bytes` の途中に、同じバイトの長い並び (`runs`) を挟んだもの。
///
/// 巨大な精度・幅 (`%.1200000000f` 等) でも、0 や空白の並びをメモリに置かずに済むようにする
/// (並びは出力するときに少しずつ書き出す)。
#[derive(Debug, Default)]
pub struct Rendered {
    bytes: Vec<u8>,
    /// (`bytes` の中の挿入位置, バイト, 個数)。位置の昇順で、同じ位置に 2 つ置かない。
    runs: Vec<(usize, u8, usize)>,
}

/// この個数以下の並びは `bytes` に直接入れる。
const SMALL_RUN: usize = 64;

/// 文字列の断片。
#[derive(Clone, Copy)]
enum Piece<'a> {
    Bytes(&'a [u8]),
    Run(u8, usize),
}

impl Rendered {
    fn clear(&mut self) {
        self.bytes.clear();
        self.runs.clear();
    }

    fn push(&mut self, b: u8) {
        self.bytes.push(b);
    }

    fn extend(&mut self, s: &[u8]) {
        self.bytes.extend_from_slice(s);
    }

    /// `b` を `n` 個追加する。
    fn repeat(&mut self, b: u8, n: usize) {
        if n <= SMALL_RUN {
            self.bytes.resize(self.bytes.len() + n, b);
        } else {
            match self.runs.last_mut() {
                // 直前の並びに続けられる
                Some((pos, rb, rn)) if *pos == self.bytes.len() && *rb == b => *rn += n,
                _ => self.runs.push((self.bytes.len(), b, n)),
            }
        }
    }

    /// `bytes[pos]` の前に `b` を `n` 個挿入する。`pos` には並びが無いこと。
    fn insert_fill(&mut self, pos: usize, b: u8, n: usize) {
        debug_assert!(self.runs.iter().all(|r| r.0 != pos));
        let i = self.runs.partition_point(|r| r.0 < pos);
        if n <= SMALL_RUN {
            self.bytes.splice(pos..pos, std::iter::repeat_n(b, n));
            for r in &mut self.runs[i..] {
                r.0 += n;
            }
        } else {
            self.runs.insert(i, (pos, b, n));
        }
    }

    /// 長さ (バイト数)。
    pub fn len(&self) -> usize {
        self.bytes.len() + self.runs.iter().map(|r| r.2).sum::<usize>()
    }

    /// 断片を順に返す。
    fn pieces(&self) -> impl Iterator<Item = Piece<'_>> {
        let mut at = 0;
        let mut runs = self.runs.iter();
        let mut next_run = runs.next();
        let mut done = false;
        std::iter::from_fn(move || loop {
            if let Some(&(pos, b, n)) = next_run {
                if pos == at {
                    next_run = runs.next();
                    return Some(Piece::Run(b, n));
                }
                let piece = &self.bytes[at..pos];
                at = pos;
                return Some(Piece::Bytes(piece));
            }
            if done {
                return None;
            }
            done = true;
            if at < self.bytes.len() {
                return Some(Piece::Bytes(&self.bytes[at..]));
            }
        })
        .filter(|p| !matches!(p, Piece::Bytes([]) | Piece::Run(_, 0)))
    }

    /// すべてを `out` に追加する。
    pub fn write_to_vec(&self, out: &mut Vec<u8>) {
        for p in self.pieces() {
            match p {
                Piece::Bytes(s) => out.extend_from_slice(s),
                Piece::Run(b, n) => out.resize(out.len() + n, b),
            }
        }
    }
}

/// 10 進の数字の列。`buf` の後ろに `zeros` 個の `0` が続く (巨大な精度で 0 を積まないため)。
#[derive(Debug, Default)]
struct Digits {
    buf: Vec<u8>,
    zeros: usize,
}

impl Digits {
    fn clear(&mut self) {
        self.buf.clear();
        self.zeros = 0;
    }

    fn len(&self) -> usize {
        self.buf.len() + self.zeros
    }

    fn first(&self) -> u8 {
        self.buf.first().copied().unwrap_or(b'0')
    }

    /// `start..end` 番目の数字を `out` に追加する。
    fn write_range(&self, start: usize, end: usize, out: &mut Rendered) {
        let buf_end = end.min(self.buf.len());
        if start < buf_end {
            out.extend(&self.buf[start..buf_end]);
        }
        let zero_start = start.max(self.buf.len());
        if end > zero_start {
            out.repeat(b'0', end - zero_start);
        }
    }

    /// 末尾の 0 を取り除く (先頭の 1 桁は残す)。
    fn strip_trailing_zeros(&mut self) {
        self.zeros = 0;
        let keep = self
            .buf
            .iter()
            .rposition(|&d| d != b'0')
            .map_or(1, |i| i + 1);
        if self.buf.is_empty() {
            self.buf.push(b'0');
        }
        self.buf.truncate(keep);
    }
}

/// 書式に従って値を文字列にする。作業用のバッファを使い回す。
#[derive(Debug)]
pub struct Formatter {
    pub spec: Spec,
    digits: Digits,
    rendered: Rendered,
}

impl Formatter {
    pub fn new(spec: Spec) -> Self {
        Formatter {
            spec,
            digits: Digits::default(),
            rendered: Rendered::default(),
        }
    }

    /// 前置き・数値・後置きを `out` に追加する。
    pub fn format(&mut self, v: F80, out: &mut Vec<u8>) {
        let mut r = std::mem::take(&mut self.rendered);
        self.render(v, &mut r);
        out.extend_from_slice(&self.spec.prefix);
        r.write_to_vec(out);
        out.extend_from_slice(&self.spec.suffix);
        self.rendered = r;
    }

    /// 数値の部分 (幅の埋め草を含む) を `out` に入れる。
    pub fn render(&mut self, v: F80, out: &mut Rendered) {
        let spec = &self.spec;
        let digits = &mut self.digits;
        out.clear();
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
        out.extend(sign);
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
                out.extend(s);
            }
            Kind::Zero | Kind::Finite { .. } => {
                let (mant, exp) = match v.kind {
                    Kind::Finite { mant, exp } => (mant, exp),
                    _ => (0, 0),
                };
                match spec.conv.to_ascii_lowercase() {
                    b'f' => {
                        let prec = spec.precision.unwrap_or(6);
                        fixed(mant, exp, prec, spec.flags.alt, digits, out);
                    }
                    b'e' => {
                        let prec = spec.precision.unwrap_or(6);
                        let (x, _) = significant(mant, exp, prec + 1, digits);
                        exponential(digits, x, spec.flags.alt, upper, out);
                    }
                    b'g' => {
                        general(mant, exp, spec, upper, digits, out);
                    }
                    _ => {
                        hex(mant, exp, spec, upper, out);
                        zero_pad_after = Some(2);
                    }
                }
                if spec.flags.zero && !spec.flags.left {
                    zero_pad_after.get_or_insert(0);
                }
            }
        }
        let pad = spec.width.saturating_sub(out.len());
        if pad == 0 {
        } else if spec.flags.left {
            out.repeat(b' ', pad);
        } else if let Some(at) = zero_pad_after.filter(|_| spec.flags.zero) {
            out.insert_fill(sign.len() + at, b'0', pad);
        } else {
            out.insert_fill(0, b' ', pad);
        }
    }
}

/// `%f`: 小数部 `prec` 桁に丸めた値。
fn fixed(mant: u64, exp: i32, prec: usize, alt: bool, digits: &mut Digits, out: &mut Rendered) {
    digits.clear();
    let mut frac = split(mant, exp, &mut digits.buf);
    let mut int_len = digits.buf.len();
    frac.push_digits(digits, prec);
    // 末尾に 0 を足した場合 (digits.zeros > 0) は残りが 0 なので丸めない
    if digits.zeros == 0
        && frac.rest().round_up(digits.buf.last().copied())
        && increment(&mut digits.buf)
    {
        digits.buf.insert(0, b'1');
        int_len += 1;
    }
    if int_len == 0 {
        out.push(b'0');
    } else {
        out.extend(&digits.buf[..int_len]);
    }
    if prec > 0 || alt {
        out.push(b'.');
    }
    digits.write_range(int_len, digits.len(), out);
}

/// 有効数字 `n` 桁 (1 以上) に丸めた数字を `digits` に入れ、10 進の指数 (`d.ddd × 10^x` の `x`)
/// と、丸めで桁が繰り上がった (9...9 が 10...0 になった) かを返す。値が 0 なら数字はすべて 0 で
/// 指数も 0。
fn significant(mant: u64, exp: i32, n: usize, digits: &mut Digits) -> (i64, bool) {
    digits.clear();
    let mut frac = split(mant, exp, &mut digits.buf);
    let mut x;
    let rest;
    if !digits.buf.is_empty() {
        let int_len = digits.buf.len();
        x = int_len as i64 - 1;
        if int_len > n {
            rest = Rest::of_tail(&digits.buf[n..], !frac.is_zero());
            digits.buf.truncate(n);
        } else {
            frac.push_digits(digits, n - int_len);
            rest = frac.rest();
        }
    } else if frac.is_zero() {
        digits.zeros = n;
        return (0, false);
    } else {
        let (zeros, first) = frac.skip_zeros();
        digits.buf.push(b'0' + first);
        x = -(zeros as i64) - 1;
        frac.push_digits(digits, n - 1);
        rest = frac.rest();
    }
    // 末尾に 0 を足した場合 (digits.zeros > 0) は残りが 0 なので丸めない
    if digits.zeros == 0 && rest.round_up(digits.buf.last().copied()) && increment(&mut digits.buf)
    {
        // 9...9 が 10...0 になった
        digits.buf[0] = b'1';
        x += 1;
        return (x, true);
    }
    (x, false)
}

/// `%e` の本体 (符号を除く)。
fn exponential(digits: &Digits, x: i64, alt: bool, upper: bool, out: &mut Rendered) {
    out.push(digits.first());
    if digits.len() > 1 || alt {
        out.push(b'.');
    }
    digits.write_range(1, digits.len(), out);
    push_exponent(out, if upper { b'E' } else { b'e' }, x, 2);
}

/// 指数部 (`e+05` 等。`min_digits` 桁以上)。
fn push_exponent(out: &mut Rendered, letter: u8, x: i64, min_digits: usize) {
    out.push(letter);
    out.push(if x < 0 { b'-' } else { b'+' });
    let s = x.unsigned_abs().to_string();
    for _ in s.len()..min_digits {
        out.push(b'0');
    }
    out.extend(s.as_bytes());
}

/// `%g` の本体 (符号を除く)。
fn general(mant: u64, exp: i32, spec: &Spec, upper: bool, digits: &mut Digits, out: &mut Rendered) {
    let p = match spec.precision {
        None => 6,
        Some(0) => 1,
        Some(p) => p,
    };
    let (x, carried) = significant(mant, exp, p, digits);
    let alt = spec.flags.alt;
    if !alt || (carried && x == p as i64) {
        // `#` が無ければ末尾の 0 を取り除く。glibc は `#` があっても、丸めの繰り上がりで
        // 指数表記に変わった場合 (`%#.2g` の 99.5 が `1.e+02`) は小数部の 0 を出さない
        digits.strip_trailing_zeros();
    }
    let len = digits.len();
    if (x as i128) < p as i128 && x >= -4 {
        // 固定小数点: 小数部は p - 1 - x 桁 (末尾の 0 を除いた分だけ)
        if x >= 0 {
            let int_len = x as usize + 1;
            if len <= int_len {
                digits.write_range(0, len, out);
                out.repeat(b'0', int_len - len);
                if alt {
                    out.push(b'.');
                }
            } else {
                digits.write_range(0, int_len, out);
                out.push(b'.');
                digits.write_range(int_len, len, out);
            }
        } else {
            out.extend(b"0.");
            out.repeat(b'0', (-x - 1) as usize);
            digits.write_range(0, len, out);
        }
    } else {
        exponential(digits, x, alt, upper, out);
    }
}

/// `%a` の本体 (符号を除く)。glibc の x86 の `long double` の形 (`0x8p-3` = 1)。
fn hex(mant: u64, exp: i32, spec: &Spec, upper: bool, out: &mut Rendered) {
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
        out.repeat(b'0', prec - 15);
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

    /// 次の `k` 桁を追加する。小数部が 0 になった後の桁は `out.zeros` に数える。
    fn push_digits(&mut self, out: &mut Digits, k: usize) {
        if out.zeros > 0 || self.is_zero() {
            out.zeros += k;
            return;
        }
        match self {
            Frac::Small { .. } => {
                for i in 0..k {
                    if self.is_zero() {
                        out.zeros += k - i;
                        return;
                    }
                    let d = self.next_digit();
                    out.buf.push(b'0' + d);
                }
            }
            Frac::Big { f, s } => {
                let mut k = k;
                while k > 0 {
                    if f.is_zero() {
                        out.zeros += k;
                        return;
                    }
                    let c = k.min(9);
                    f.mul_add_small(10u32.pow(c as u32), 0);
                    let chunk = f.high_u64(*s) as u32;
                    f.truncate_bits(*s);
                    let mut buf = Vec::with_capacity(9);
                    bignum::push_9digits(&mut buf, chunk);
                    out.buf.extend_from_slice(&buf[9 - c..]);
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
