//! 既定の書式 (`%.PRECf`) の列の高速な生成。
//!
//! GNU seq は値を `long double` (x86 の 80 ビット) で `first + i * step` と計算し、`%.PRECf` で
//! 表示する。オペランドが単純な 10 進数 (`-12.5` の形) で値の大きさが限られていれば、この計算の
//! 誤差は表示の最小単位 (`10^-PREC`) より十分小さいため、表示は 10 進の正確な値 `first + i * step`
//! を丸めずに書いたものと一致する。そこで値を 10 進の固定小数点数 (整数) として扱い、文字列を
//! 直接組み立てる。
//!
//! 誤差の見積もり: `long double` の丸めの単位を `u = 2^-64` とすると、`first`・`step` の読み取り
//! (`strtold` は正確に丸める)、`i * step`、加算でそれぞれ相対誤差が `u` 以下なので、
//! `|x - (first + i * step)| <= u * (|first| + 2 |i * step| + |x|) + O(u^2)`。
//! 値を `10^q` 倍 (`q` は 3 つのオペランドの小数部の桁数の最大値) した整数の世界で、
//! `|first| + (i + 1) |step|` と `|last|` が `2^58` 以下なら、`x` と `last` の誤差の合計は
//! `5.1 * 2^-6 < 0.1` 単位に収まる。このとき
//!
//! - `x` を `PREC` 桁に丸めた表示は正確な値と一致する (正確な値は `10^-PREC` の倍数で、誤差は
//!   その半分より小さい)。
//! - 正確な値が `last` と異なれば差は 1 単位以上なので、`long double` での `x > last` の判定は
//!   正確な値の比較と一致する。正確な値が `last` と等しい場合は判定がどちらに転んでも、GNU の
//!   「LAST を少し超えた値が LAST と同じに表示されるなら出力する」処理によって出力される。
//!
//! 正確な値が 0 になる値だけは、誤差の符号によって `-0.0` と表示されることがある
//! (`seq -6.3 0.7 1`) ため、`long double` で計算して汎用の書式化で表示する。

use std::io;

use fsh_common::f80::printf::{Formatter, Spec};
use fsh_common::f80::F80;

use crate::output::Output;

/// `10^q` 倍した整数の世界での値の大きさの上限 (誤差の見積もりはモジュールの説明を参照)。
const MAG_LIMIT: i128 = 1 << 58;

/// ブロックのひな形の大きさの上限 (バイト)。
const MAX_TEMPLATE: usize = 64 * 1024;

/// 小数部の桁数の上限 (`10^q` が `MAG_LIMIT` を超えない範囲)。
const MAX_FRAC: u32 = 17;

/// 単純な 10 進数 (`[+-]?[0-9]*(\.[0-9]*)?`、数字が 1 つ以上) を、仮数 (符号付きの整数) と
/// 小数部の桁数に分ける。それ以外の形 (空白・指数・16 進・`inf` 等) や大きすぎる値は `None`。
fn parse_decimal(s: &[u8]) -> Option<(i128, u32)> {
    let (neg, s) = match s.split_first() {
        Some((b'-', rest)) => (true, rest),
        Some((b'+', rest)) => (false, rest),
        _ => (false, s),
    };
    let mut v: i128 = 0;
    let mut frac: Option<u32> = None;
    let mut n_digits = 0usize;
    for &c in s {
        match c {
            b'0'..=b'9' => {
                v = v.checked_mul(10)?.checked_add(i128::from(c - b'0'))?;
                if v > MAG_LIMIT {
                    return None;
                }
                n_digits += 1;
                if let Some(f) = frac.as_mut() {
                    *f += 1;
                    if *f > MAX_FRAC {
                        return None;
                    }
                }
            }
            b'.' if frac.is_none() => frac = Some(0),
            _ => return None,
        }
    }
    if n_digits == 0 {
        return None;
    }
    Some((if neg { -v } else { v }, frac.unwrap_or(0)))
}

/// 仮数 `m` (小数部 `d` 桁) を小数部 `q` 桁の整数にする (`d <= q`)。
fn rescale(m: i128, d: u32, q: u32) -> Option<i128> {
    m.checked_mul(10i128.checked_pow(q - d)?)
}

/// 既定の書式の列を生成する。
///
/// `texts` は FIRST・INCREMENT・LAST の文字列、`first`・`step` はその `long double` の値、
/// `spec` は既定の書式 (`%.PRECf` か `%0W.PRECf`)。高速な処理の条件に合わなければ何も出力せずに
/// `Ok(false)` を返す (呼び出し側が汎用の処理に進む)。
pub fn seq_decimal(
    texts: [&[u8]; 3],
    first: F80,
    step: F80,
    spec: &Spec,
    sep: &[u8],
    out: &mut Output,
) -> io::Result<bool> {
    let Some(p) = spec.precision else {
        return Ok(false);
    };
    if spec.conv != b'f' || !spec.prefix.is_empty() || !spec.suffix.is_empty() {
        return Ok(false);
    }
    let Some(plan) = plan(texts, p) else {
        return Ok(false);
    };
    let Some(count) = plan.count else {
        // 範囲が空 (GNU は改行も出力しない)
        return Ok(true);
    };
    let width = if spec.flags.zero { spec.width } else { 0 };
    let mut gen = Gen {
        p: p as u32,
        width,
        sep,
        first,
        step,
        spec,
        fmt: None,
        first_n: plan.first,
        step_n: plan.step,
    };
    match block_size(plan.step) {
        // ひな形の大きさ (1 ブロックの値の個数 × 行の長さ) が限られる場合だけ使う
        // (長い区切り・幅でメモリを使いすぎないため)
        Some((k, pow))
            if plan.step > 0
                && plan.first >= 0
                && ((pow / plan.step) as usize)
                    .saturating_mul(sep.len().saturating_add(width.max(COUNTER_LEN)))
                    <= MAX_TEMPLATE =>
        {
            gen.ascending_nonneg(count, k, pow, out)?;
        }
        _ => gen.generic(count, out)?,
    }
    out.buf.push(b'\n');
    Ok(true)
}

/// 小数部 `PREC` 桁の整数の世界での列。
struct Plan {
    first: i64,
    step: i64,
    /// 出力する値の個数 (範囲が空なら `None`)。
    count: Option<u64>,
}

/// オペランドの文字列から列を求める。条件に合わなければ `None`。
fn plan(texts: [&[u8]; 3], p: usize) -> Option<Plan> {
    let p = u32::try_from(p).ok().filter(|&p| p <= MAX_FRAC)?;
    let (f, fd) = parse_decimal(texts[0])?;
    let (s, sd) = parse_decimal(texts[1])?;
    let (l, ld) = parse_decimal(texts[2])?;
    if fd > p || sd > p {
        return None;
    }
    let q = p.max(ld);
    let fq = rescale(f, fd, q)?;
    let sq = rescale(s, sd, q)?;
    let lq = rescale(l, ld, q)?;
    if sq == 0 || lq.abs() > MAG_LIMIT {
        return None;
    }
    // GNU の終了の判定 (`last < x`、降順は `x < last`) を正確な値で行う
    let span = if sq > 0 { lq - fq } else { fq - lq };
    let to_p = |v: i128| -> Option<i64> { i64::try_from(v / 10i128.pow(q - p)).ok() };
    if span < 0 {
        return Some(Plan {
            first: to_p(fq)?,
            step: to_p(sq)?,
            count: None,
        });
    }
    let k = span / sq.abs();
    // 判定に使う最後の値 (出力しない次の値) まで誤差の見積もりの範囲に収まること
    let bound = fq.abs().checked_add((k + 1).checked_mul(sq.abs())?)?;
    if bound > MAG_LIMIT {
        return None;
    }
    Some(Plan {
        first: to_p(fq)?,
        step: to_p(sq)?,
        count: Some(u64::try_from(k).ok()? + 1),
    })
}

/// 列の生成器。
struct Gen<'a> {
    /// 小数部の桁数。
    p: u32,
    /// `-w` の幅 (0 埋め。無ければ 0)。
    width: usize,
    sep: &'a [u8],
    /// FIRST・INCREMENT の `long double` の値 (正確な値が 0 の値の表示に使う)。
    first: F80,
    step: F80,
    spec: &'a Spec,
    fmt: Option<Formatter>,
    /// 小数部 `p` 桁の整数の世界での FIRST・INCREMENT。
    first_n: i64,
    step_n: i64,
}

/// 2 桁ずつの数字の表。
const DIGITS2: &[u8; 200] = b"\
0001020304050607080910111213141516171819\
2021222324252627282930313233343536373839\
4041424344454647484950515253545556575859\
6061626364656667686970717273747576777879\
8081828384858687888990919293949596979899";

impl Gen<'_> {
    /// `i` 番目の値 (正確な値 `n`) を `out` に追加する。
    #[inline]
    fn value(&mut self, i: u64, n: i64, out: &mut Vec<u8>) {
        if n == 0 {
            self.zero(i, out);
        } else {
            render(n, self.p, self.width, out);
        }
    }

    /// 正確な値が 0 になる `i` 番目の値を、GNU と同じく `long double` で計算して表示する。
    #[cold]
    fn zero(&mut self, i: u64, out: &mut Vec<u8>) {
        let x = if i == 0 {
            self.first
        } else {
            self.first + F80::from_u64(i) * self.step
        };
        let spec = self.spec;
        self.fmt
            .get_or_insert_with(|| Formatter::new(spec.clone()))
            .format(x, out);
    }

    /// 値の 10 進表示に増分を足し引きしながら 1 つずつ出力する。
    fn generic(&mut self, count: u64, out: &mut Output) -> io::Result<()> {
        let step = self.step_n;
        let mut c = Counter::new(self.p, step.unsigned_abs());
        let mut n = self.first_n;
        c.set(n.unsigned_abs());
        for i in 0..count {
            if i > 0 {
                out.buf.extend_from_slice(self.sep);
            }
            if n == 0 {
                self.zero(i, &mut out.buf);
            } else {
                c.write(n < 0, self.width, &mut out.buf);
            }
            out.maybe_flush()?;
            let next = n + step;
            if n != 0 && next != 0 && (n < 0) == (next < 0) {
                // 符号が同じなら、絶対値が増えるか減るかは増分の向きで決まる
                if (n < 0) == (step < 0) {
                    c.add();
                } else {
                    c.sub();
                }
            } else {
                c.set(next.unsigned_abs());
            }
            n = next;
        }
        Ok(())
    }

    /// 0 以上で増えていく列 (増分が `10^k` を割り切る場合)。下位の桁がひと回りする分
    /// (ブロック) の行のひな形を作っておき、上位の桁の変わった部分だけを書き換えて使い回す。
    fn ascending_nonneg(
        &mut self,
        count: u64,
        k: u32,
        pow: i64,
        out: &mut Output,
    ) -> io::Result<()> {
        let step = self.step_n;
        let last = self.first_n + (count - 1) as i64 * step;
        self.value(0, self.first_n, &mut out.buf);
        let mut n = self.first_n + step;
        let per_block = pow / step;
        let r = self.first_n % step;
        let mut blocks = Blocks::new(k, self.p, self.sep.len());
        while n <= last {
            if n >= pow && n % pow == r && n + (per_block - 1) * step <= last {
                n = self.blocks(&mut blocks, n, last, pow, per_block, out)?;
                continue;
            }
            out.buf.extend_from_slice(self.sep);
            render(n, self.p, self.width, &mut out.buf);
            out.maybe_flush()?;
            n += step;
        }
        Ok(())
    }

    /// `n` (ブロックの先頭) から、`last` までに収まるブロックを出力する。次の値を返す。
    fn blocks(
        &self,
        b: &mut Blocks,
        mut n: i64,
        last: i64,
        pow: i64,
        per_block: i64,
        out: &mut Output,
    ) -> io::Result<i64> {
        let step = self.step_n;
        while n + (per_block - 1) * step <= last {
            b.head.clear();
            render(n, self.p, self.width, &mut b.head);
            let len = b.head.len();
            let high_len = len - b.tail_len;
            if len != b.row_len {
                // ひな形を作り直す (桁数が変わった)
                b.rows.clear();
                for j in 0..per_block {
                    b.rows.extend_from_slice(self.sep);
                    render(n + j * step, self.p, self.width, &mut b.rows);
                }
                b.row_len = len;
            } else {
                // 前のブロックから変わった上位の桁だけを書き換える
                let changed = b.head[..high_len]
                    .iter()
                    .zip(&b.high)
                    .position(|(a, b)| a != b)
                    .unwrap_or(high_len);
                if changed < high_len {
                    let src = &b.head[changed..high_len];
                    let sep_len = b.sep_len;
                    for row in b.rows.chunks_exact_mut(sep_len + len) {
                        row[sep_len + changed..sep_len + high_len].copy_from_slice(src);
                    }
                }
            }
            b.high.clear();
            b.high.extend_from_slice(&b.head[..high_len]);
            out.buf.extend_from_slice(&b.rows);
            out.maybe_flush()?;
            n += pow;
        }
        Ok(n)
    }
}

/// 値の絶対値の 10 進表示 (小数点を含む) を持ち、増分の絶対値を足し引きするカウンタ。
struct Counter {
    /// 右詰めの表示。`start` より前は `0`。
    buf: [u8; COUNTER_LEN],
    /// 表示の先頭 (整数部の最上位の桁)。
    start: usize,
    /// 整数部の 1 の位の位置。
    units: usize,
    /// 小数点の位置 (小数部が無ければ `COUNTER_LEN`)。
    dot: usize,
    /// 増分の絶対値の各桁 (`buf` と位置を揃える。小数点の位置は 0)。
    step: [u8; COUNTER_LEN],
    /// 増分の最上位の桁の位置。
    step_top: usize,
}

/// [`Counter`] の表示の長さ (19 桁の数字と小数点が入る)。
const COUNTER_LEN: usize = 24;

impl Counter {
    fn new(p: u32, step: u64) -> Self {
        let p = p as usize;
        let dot = if p > 0 {
            COUNTER_LEN - p - 1
        } else {
            COUNTER_LEN
        };
        let units = if p > 0 { dot - 1 } else { COUNTER_LEN - 1 };
        let mut c = Counter {
            buf: [b'0'; COUNTER_LEN],
            start: units,
            units,
            dot,
            step: [0; COUNTER_LEN],
            step_top: COUNTER_LEN - 1,
        };
        let mut v = step;
        let mut j = COUNTER_LEN;
        while v > 0 {
            j -= 1;
            if j == dot {
                j -= 1;
            }
            c.step[j] = (v % 10) as u8;
            c.step_top = j;
            v /= 10;
        }
        c
    }

    /// 絶対値を `v` にする。
    fn set(&mut self, v: u64) {
        self.buf = [b'0'; COUNTER_LEN];
        if self.dot < COUNTER_LEN {
            self.buf[self.dot] = b'.';
        }
        let mut v = v;
        let mut j = COUNTER_LEN;
        self.start = self.units;
        while v > 0 {
            j -= 1;
            if j == self.dot {
                j -= 1;
            }
            self.buf[j] = b'0' + (v % 10) as u8;
            self.start = self.start.min(j);
            v /= 10;
        }
    }

    /// 増分の絶対値を足す。
    #[inline]
    fn add(&mut self) {
        let mut carry = 0;
        let mut j = COUNTER_LEN - 1;
        loop {
            if j != self.dot {
                let mut d = self.buf[j] - b'0' + self.step[j] + carry;
                carry = u8::from(d >= 10);
                if carry != 0 {
                    d -= 10;
                }
                self.buf[j] = b'0' + d;
                if j <= self.step_top && carry == 0 {
                    break;
                }
            }
            j -= 1;
        }
        self.start = self.start.min(j);
    }

    /// 増分の絶対値を引く (結果が正であること)。
    #[inline]
    fn sub(&mut self) {
        let mut borrow = 0;
        let mut j = COUNTER_LEN - 1;
        loop {
            if j != self.dot {
                let s = self.step[j] + borrow;
                let d = self.buf[j];
                borrow = u8::from(d - b'0' < s);
                self.buf[j] = d + 10 * borrow - s;
                if j <= self.step_top && borrow == 0 {
                    break;
                }
            }
            j -= 1;
        }
        while self.start < self.units && self.buf[self.start] == b'0' {
            self.start += 1;
        }
    }

    /// 表示を `out` に追加する (`neg` なら負号を付け、`width` まで 0 で埋める)。
    #[inline]
    fn write(&self, neg: bool, width: usize, out: &mut Vec<u8>) {
        let digits = &self.buf[self.start..];
        let len = digits.len() + usize::from(neg);
        if neg {
            out.push(b'-');
        }
        if width > len {
            out.resize(out.len() + (width - len), b'0');
        }
        out.extend_from_slice(digits);
    }
}

/// ブロックのひな形。
struct Blocks {
    /// 各行 (`区切り 値`) を並べたもの。
    rows: Vec<u8>,
    /// 行の値の部分の長さ (ひな形が無ければ 0)。
    row_len: usize,
    /// ひな形の上位の桁の部分。
    high: Vec<u8>,
    /// ブロックの先頭の値の表示 (作業用)。
    head: Vec<u8>,
    /// 値の表示のうち、ブロックの中で変わる末尾の部分の長さ。
    tail_len: usize,
    sep_len: usize,
}

impl Blocks {
    fn new(k: u32, p: u32, sep_len: usize) -> Self {
        // 下位 k 桁の中に小数点があれば、それも変わる部分に含める
        let tail_len = k as usize + usize::from(p > 0 && p < k);
        Blocks {
            rows: Vec::new(),
            row_len: 0,
            high: Vec::new(),
            head: Vec::new(),
            tail_len,
            sep_len,
        }
    }
}

/// ブロックの大きさ (`step` は正): `step` が `10^k` を割り切り、1 ブロックの値が 64 個以上になる最小の
/// `(k, 10^k)`。`step` が 2 と 5 以外の素因数を持つか、1 ブロックの値が多すぎれば `None`。
fn block_size(step: i64) -> Option<(u32, i64)> {
    let mut pow: i64 = 1;
    for k in 0..=12 {
        if pow % step == 0 && pow / step >= 64 {
            return (pow / step <= 1024).then_some((k, pow));
        }
        pow *= 10;
    }
    None
}

/// 0 でない `n` を小数部 `p` 桁で表示する (`%.{p}Lf`、`width` があれば `%0{width}.{p}Lf`)。
#[inline]
fn render(n: i64, p: u32, width: usize, out: &mut Vec<u8>) {
    // 数字は最大 19 桁 (小数部の 17 桁と整数部の 0 を含めても 19 桁) と小数点
    let mut buf = [b'0'; 24];
    let mut pos = buf.len();
    let mut mag = n.unsigned_abs();
    while mag >= 100 {
        let d = (mag % 100) as usize * 2;
        mag /= 100;
        pos -= 2;
        buf[pos..pos + 2].copy_from_slice(&DIGITS2[d..d + 2]);
    }
    if mag >= 10 {
        let d = mag as usize * 2;
        pos -= 2;
        buf[pos..pos + 2].copy_from_slice(&DIGITS2[d..d + 2]);
    } else {
        pos -= 1;
        buf[pos] = b'0' + mag as u8;
    }
    if p > 0 {
        // 整数部が 0 なら 0 を補い (buf は 0 で初期化してある)、小数点を入れる
        let end = buf.len();
        pos = pos.min(end - p as usize - 1);
        let int_end = end - p as usize;
        buf.copy_within(pos..int_end, pos - 1);
        pos -= 1;
        buf[int_end - 1] = b'.';
    }
    let len = buf.len() - pos + usize::from(n < 0);
    if n < 0 {
        out.push(b'-');
    }
    if width > len {
        out.resize(out.len() + (width - len), b'0');
    }
    out.extend_from_slice(&buf[pos..]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(n: i64, p: u32, width: usize) -> String {
        let mut v = Vec::new();
        render(n, p, width, &mut v);
        String::from_utf8(v).unwrap()
    }

    #[test]
    fn renders() {
        assert_eq!(r(5, 0, 0), "5");
        assert_eq!(r(-123, 0, 0), "-123");
        assert_eq!(r(5, 1, 0), "0.5");
        assert_eq!(r(-5, 3, 0), "-0.005");
        assert_eq!(r(12345, 2, 0), "123.45");
        assert_eq!(r(-12345, 2, 8), "-0123.45");
        assert_eq!(r(1, 17, 0), "0.00000000000000001");
        assert_eq!(r(i64::from(i32::MAX), 0, 12), "002147483647");
        assert_eq!(r(1 << 58, 17, 0), "2.88230376151711744");
    }

    #[test]
    fn parses() {
        assert_eq!(parse_decimal(b"-12.50"), Some((-1250, 2)));
        assert_eq!(parse_decimal(b"+.5"), Some((5, 1)));
        assert_eq!(parse_decimal(b"1."), Some((1, 0)));
        assert_eq!(parse_decimal(b"007"), Some((7, 0)));
        assert_eq!(parse_decimal(b"."), None);
        assert_eq!(parse_decimal(b" 1"), None);
        assert_eq!(parse_decimal(b"1e3"), None);
        assert_eq!(parse_decimal(b"1.2.3"), None);
        assert_eq!(parse_decimal(b"0.000000000000000001"), None);
    }

    #[test]
    fn counter_adds_and_subtracts() {
        let show = |c: &Counter| String::from_utf8(c.buf[c.start..].to_vec()).unwrap();
        let mut c = Counter::new(2, 75);
        c.set(9_950);
        assert_eq!(show(&c), "99.50");
        c.add();
        assert_eq!(show(&c), "100.25");
        c.sub();
        c.sub();
        assert_eq!(show(&c), "98.75");
        c.set(150);
        c.sub();
        c.sub();
        assert_eq!(show(&c), "0.00");
        let mut c = Counter::new(0, 123_456);
        c.set(1);
        c.add();
        assert_eq!(show(&c), "123457");
        c.sub();
        assert_eq!(show(&c), "1");
    }

    #[test]
    fn block_sizes() {
        assert_eq!(block_size(1), Some((2, 100)));
        assert_eq!(block_size(5), Some((3, 1000)));
        assert_eq!(block_size(25), Some((4, 10000)));
        assert_eq!(block_size(3), None);
        assert_eq!(block_size(4096), None);
    }
}
