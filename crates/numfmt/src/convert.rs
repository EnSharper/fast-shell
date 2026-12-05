//! 数値の読み取りと変換 (GNU coreutils 9.4 の numfmt.c の `simple_strtod_*`・
//! `double_to_human`・`prepare_padded_number`・`process_line` など)。
//!
//! GNU は値を `long double` (x86-64 では 80 ビット) で計算するので、[`F80`] で同じ順序の
//! 演算を行い、丸めや表示の結果を合わせる。行は GNU と同じく C の文字列として扱う
//! (NUL より後ろは無視し、フィールドの区切りを NUL に置き換えて処理する)。

use std::io;

use fsh_common::out::Out;
use fsh_common::quote::locale_quote_bytes;

use crate::args::{Invalid, Options, Round, Scale};
use crate::f80::{Kind, F80};
use crate::fields;
use crate::printf::{Formatter, Spec};

/// 精度を失わずに扱える桁数 (`LDBL_DIG`)。
const MAX_UNSCALED_DIGITS: u64 = 18;
/// 扱える最大の桁数 (999Q)。
const MAX_ACCEPTABLE_DIGITS: u32 = 33;
/// `double_to_human` の出力のバッファの大きさ。
const BUF_SIZE: usize = 128;

/// 処理を止める理由。
#[derive(Debug)]
pub enum Stop {
    /// 書き込みエラー。
    Write(io::Error),
    /// メッセージを表示済みで、この終了コードで終了する。
    Exit(u8),
}

impl From<io::Error> for Stop {
    fn from(e: io::Error) -> Self {
        Stop::Write(e)
    }
}

/// GNU の `enum simple_strtod_error`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sse {
    Ok,
    PrecisionLoss,
    Overflow,
    InvalidNumber,
    ForbiddenSuffix,
    InvalidSuffix,
    MissingISuffix,
}

impl Sse {
    fn is_ok(self) -> bool {
        matches!(self, Sse::Ok | Sse::PrecisionLoss)
    }
}

fn is_blank(c: u8) -> bool {
    c == b' ' || c == b'\t'
}

/// `buf[i]` (範囲外は NUL)。
fn at(buf: &[u8], i: usize) -> u8 {
    buf.get(i).copied().unwrap_or(0)
}

/// `buf[start..]` を C の文字列として見た部分。
fn cstr(buf: &[u8], start: usize) -> &[u8] {
    let s = buf.get(start..).unwrap_or_default();
    s.iter().position(|&b| b == 0).map_or(s, |n| &s[..n])
}

/// 変換器。
pub struct Converter<'a> {
    o: &'a Options,
    utf8: bool,
    /// 失敗時に即座に終了するか (`--invalid=abort`)。
    abort: bool,
    /// 現在の埋める幅 (自動で埋める場合はフィールドごとに変わる)。
    padding_width: u64,
    auto_padding: bool,
    fixed: Formatter,
    general: Formatter,
    /// `10^n` (GNU の `powerld (10, n)` と同じ順序で計算した値)。
    pow10: Vec<F80>,
    /// 出力する数値 (`padding_buffer`)。
    padded: Vec<u8>,
    num: Vec<u8>,
}

impl<'a> Converter<'a> {
    pub fn new(o: &'a Options, utf8: bool) -> Self {
        let ten = F80::from_u64(10);
        let mut pow10 = vec![F80::ONE, ten];
        for _ in 2..64 {
            let last = pow10[pow10.len() - 1];
            pow10.push(last.mul(ten));
        }
        Converter {
            o,
            utf8,
            abort: o.invalid == Invalid::Abort,
            padding_width: o.padding_width,
            auto_padding: o.padding_width == 0 && o.delimiter.is_none(),
            fixed: Formatter::new(Spec::fixed(Some(0), None)),
            general: Formatter::new(Spec::general()),
            pow10,
            padded: Vec::with_capacity(BUF_SIZE),
            num: Vec::with_capacity(BUF_SIZE),
        }
    }

    /// 埋める幅の分のバッファを確保する (GNU の `setup_padding_buffer (padding_width)`)。
    /// 確保できなければ GNU と同じく `memory exhausted` で終了コード 1 にする。
    pub fn reserve_padding(&mut self, out: &mut Out) -> Result<(), Stop> {
        let ok = usize::try_from(self.o.padding_width)
            .ok()
            .and_then(|w| w.checked_add(1))
            .is_some_and(|n| self.padded.try_reserve_exact(n).is_ok());
        if ok {
            Ok(())
        } else {
            out.report_error("memory exhausted");
            Err(Stop::Exit(1))
        }
    }

    /// `powerld (10, x)`。
    fn pow10(&self, x: u64) -> F80 {
        match usize::try_from(x) {
            Ok(i) if i < self.pow10.len() => self.pow10[i],
            _ => powerld(F80::from_u64(10), x),
        }
    }

    /// 変換の失敗を報告する (GNU の `error (conv_exit_code, 0, ...)`)。
    fn conv_error(&self, out: &mut Out, msg: impl std::fmt::Display) -> Result<(), Stop> {
        if self.o.invalid == Invalid::Ignore {
            return Ok(());
        }
        out.report_error(msg);
        if self.abort {
            return Err(Stop::Exit(2));
        }
        Ok(())
    }

    fn q(&self, s: &[u8]) -> String {
        locale_quote_bytes(s, self.utf8)
    }

    /// 1 行を処理する (GNU の `process_line`)。`buf` は行の内容の後ろに NUL を 2 つ付けたもの。
    pub fn process_line(
        &mut self,
        buf: &mut [u8],
        newline: bool,
        out: &mut Out,
    ) -> Result<bool, Stop> {
        let mut pos = 0;
        let mut field = 0u64;
        let mut valid = true;
        loop {
            field += 1;
            let start = pos;
            let end = self.next_field(buf, start);
            if buf[end] != 0 {
                buf[end] = 0;
                if !self.process_field(buf, start, field, out)? {
                    valid = false;
                }
                out.push(self.o.delimiter.unwrap_or(b' '))?;
                pos = end + 1;
            } else {
                if !self.process_field(buf, start, field, out)? {
                    valid = false;
                }
                break;
            }
        }
        if newline {
            out.push(self.o.line_delim)?;
        }
        Ok(valid)
    }

    /// GNU の `next_field`。フィールドの終わりの位置を返す。
    fn next_field(&self, buf: &[u8], start: usize) -> usize {
        let mut end = start;
        match self.o.delimiter {
            Some(d) => {
                if buf[start] != d {
                    while buf[end] != 0 && buf[end] != d {
                        end += 1;
                    }
                }
            }
            None => {
                let sep = |c: u8| is_blank(c) || c == b'\n';
                while buf[end] != 0 && sep(buf[end]) {
                    end += 1;
                }
                while buf[end] != 0 && !sep(buf[end]) {
                    end += 1;
                }
            }
        }
        end
    }

    /// GNU の `process_field`。
    fn process_field(
        &mut self,
        buf: &mut [u8],
        start: usize,
        field: u64,
        out: &mut Out,
    ) -> Result<bool, Stop> {
        if !fields::includes(self.o.fields.as_deref(), field) {
            out.write(cstr(buf, start))?;
            return Ok(true);
        }
        let (mut valid, val, precision) = self.process_suffixed_number(buf, start, field, out)?;
        if valid {
            valid = self.prepare_padded_number(val, precision, out)?;
        }
        if valid {
            out.write(&self.o.format_prefix)?;
            out.write(&self.padded)?;
            out.write(&self.o.format_suffix)?;
        } else {
            out.write(cstr(buf, start))?;
        }
        Ok(valid)
    }

    /// GNU の `process_suffixed_number`。
    fn process_suffixed_number(
        &mut self,
        buf: &mut [u8],
        start: usize,
        field: u64,
        out: &mut Out,
    ) -> Result<(bool, F80, u64), Stop> {
        let len = cstr(buf, start).len();
        if let Some(suffix) = &self.o.suffix {
            if len > suffix.len()
                && &buf[start + len - suffix.len()..start + len] == suffix.as_slice()
            {
                buf[start + len - suffix.len()] = 0;
            }
        }
        let mut p = start;
        while buf[p] != 0 && is_blank(buf[p]) {
            p += 1;
        }
        if self.auto_padding {
            self.padding_width = if p > start || field > 1 {
                cstr(buf, start).len() as u64
            } else {
                0
            };
        }
        let (e, mut val, precision) = self.parse_human_number(buf, p, out)?;
        if e == Sse::PrecisionLoss && self.o.debug {
            out.report_error(format_args!(
                "large input value {}: possible precision loss",
                self.q(cstr(buf, p))
            ));
        }
        if self.o.from_unit != 1 || self.o.to_unit != 1 {
            val = val
                .mul(F80::from_u64(self.o.from_unit))
                .div(F80::from_u64(self.o.to_unit));
        }
        Ok((e.is_ok(), val, precision))
    }

    /// GNU の `parse_human_number`。
    fn parse_human_number(
        &mut self,
        buf: &[u8],
        p: usize,
        out: &mut Out,
    ) -> Result<(Sse, F80, u64), Stop> {
        let (mut e, end, val, precision) = self.strtod_human(buf, p);
        if !e.is_ok() {
            let msg = match e {
                Sse::Overflow => "value too large to be converted: ",
                Sse::InvalidNumber => "invalid number: ",
                Sse::ForbiddenSuffix => "rejecting suffix in input: ",
                Sse::InvalidSuffix => "invalid suffix in input: ",
                _ => "missing 'i' suffix in input: ",
            };
            let tail = match e {
                Sse::ForbiddenSuffix => " (consider using --from)",
                Sse::MissingISuffix => " (e.g Ki/Mi/Gi)",
                _ => "",
            };
            let q = self.q(cstr(buf, p));
            self.conv_error(out, format_args!("{msg}{q}{tail}"))?;
            return Ok((e, val, precision));
        }
        if at(buf, end) != 0 {
            let msg = format!(
                "invalid suffix in input {}: {}",
                self.q(cstr(buf, p)),
                self.q(cstr(buf, end))
            );
            self.conv_error(out, msg)?;
            e = Sse::InvalidSuffix;
        }
        Ok((e, val, precision))
    }

    /// GNU の `simple_strtod_human`。戻り値は (状態, 終わりの位置, 値, 精度)。
    fn strtod_human(&self, buf: &[u8], s: usize) -> (Sse, usize, F80, u64) {
        let scaling = self.o.scale_from;
        let mut base: u64 = if matches!(scaling, Scale::Iec | Scale::IecI) {
            1024
        } else {
            1000
        };
        let mut power = 0;
        let (e, mut end, mut val, mut precision) = self.strtod_float(buf, s);
        if !e.is_ok() {
            return (e, end, val, precision);
        }
        if at(buf, end) != 0 {
            while is_blank(at(buf, end)) {
                end += 1;
            }
            let c = at(buf, end);
            // `strchr (valid_suffixes, c)` は NUL にも一致する
            let Some(pw) = suffix_power(c) else {
                return (Sse::InvalidSuffix, end, val, precision);
            };
            if scaling == Scale::None {
                return (Sse::ForbiddenSuffix, end, val, precision);
            }
            power = pw;
            end += 1;
            if scaling == Scale::Auto && at(buf, end) == b'i' {
                base = 1024;
                end += 1;
            }
            precision = 0;
        }
        if scaling == Scale::IecI {
            if at(buf, end) == b'i' {
                end += 1;
            } else {
                return (Sse::MissingISuffix, end, val, precision);
            }
        }
        if power != 0 {
            val = val.mul(powerld(F80::from_u64(base), power));
        }
        (e, end, val, precision)
    }

    /// GNU の `simple_strtod_float`。
    fn strtod_float(&self, buf: &[u8], s: usize) -> (Sse, usize, F80, u64) {
        let (mut e, mut end, mut val, negative) = strtod_int(buf, s);
        if !e.is_ok() {
            return (e, end, val, 0);
        }
        let mut precision = 0;
        if at(buf, end) == b'.' {
            end += 1;
            let (e2, ptr2, mut frac, neg_frac) = strtod_int(buf, end);
            if !e2.is_ok() {
                return (e2, ptr2, val, 0);
            }
            if e2 == Sse::PrecisionLoss {
                e = e2;
            }
            if neg_frac {
                return (Sse::InvalidNumber, ptr2, val, 0);
            }
            let exponent = (ptr2 - end) as u64;
            frac = frac.div(self.pow10(exponent));
            val = if negative {
                val.sub(frac)
            } else {
                val.add(frac)
            };
            precision = exponent;
            end = ptr2;
        }
        (e, end, val, precision)
    }

    /// GNU の `prepare_padded_number`。`self.padded` に結果を入れる。
    fn prepare_padded_number(
        &mut self,
        val: F80,
        precision: u64,
        out: &mut Out,
    ) -> Result<bool, Stop> {
        let o = self.o;
        let precision_used = o.user_precision.unwrap_or(precision);
        let x = expld10_count(val, &self.pow10);
        if o.scale_to == Scale::None && x.saturating_add(precision_used) > MAX_UNSCALED_DIGITS {
            let g = self.lg(val);
            if precision_used != 0 {
                self.conv_error(
                    out,
                    format_args!(
                        "value/precision too large to be printed: '{g}/{precision_used}' (consider using --to)"
                    ),
                )?;
            } else {
                self.conv_error(
                    out,
                    format_args!("value too large to be printed: '{g}' (consider using --to)"),
                )?;
            }
            return Ok(false);
        }
        if x > u64::from(MAX_ACCEPTABLE_DIGITS) - 1 {
            let g = self.lg(val);
            self.conv_error(
                out,
                format_args!("value too large to be printed: '{g}' (cannot handle values > 999Q)"),
            )?;
            return Ok(false);
        }
        self.double_to_human(val, precision_used, out)?;
        if let Some(suffix) = &o.suffix {
            let room = BUF_SIZE - 1 - self.num.len();
            self.num
                .extend_from_slice(&suffix[..suffix.len().min(room)]);
        }
        self.padded.clear();
        let len = self.num.len() as u64;
        if self.padding_width != 0 && len < self.padding_width {
            let fill = (self.padding_width - len) as usize;
            if o.pad_left {
                self.padded.extend_from_slice(&self.num);
                self.padded.resize(self.padded.len() + fill, b' ');
            } else {
                self.padded.resize(fill, b' ');
                self.padded.extend_from_slice(&self.num);
            }
        } else {
            self.padded.extend_from_slice(&self.num);
        }
        Ok(true)
    }

    /// `%Lg`。
    fn lg(&mut self, v: F80) -> String {
        let mut s = Vec::new();
        self.general.format(v, &mut s);
        String::from_utf8_lossy(&s).into_owned()
    }

    /// 値を `%.*Lf` で `self.num` に入れる。`zero_width` は `%0Nf` の幅。
    fn format_fixed(&mut self, v: F80, prec: usize, zero_width: u64) {
        self.num.clear();
        if zero_width == 0 && fast_fixed(v, prec, &mut self.num) {
            return;
        }
        self.num.clear();
        self.fixed.spec.precision = Some(prec);
        self.fixed.spec.flags.zero = zero_width != 0;
        self.fixed.spec.width = zero_width as usize;
        self.fixed.format(v, &mut self.num);
    }

    /// 出力の準備に失敗した (GNU は終了コード 1 で終了する)。
    fn prepare_failed(&mut self, val: F80, out: &mut Out) -> Stop {
        self.format_fixed(val, 6, 0);
        let s = String::from_utf8_lossy(&self.num).into_owned();
        out.report_error(format_args!("failed to prepare value '{s}' for printing"));
        Stop::Exit(1)
    }

    /// GNU の `double_to_human`。結果を `self.num` に入れる。
    fn double_to_human(&mut self, mut val: F80, precision: u64, out: &mut Out) -> Result<(), Stop> {
        let o = self.o;
        let round = o.round;
        // 幅や精度が大きければ必ずバッファに収まらない
        let limit = (BUF_SIZE - 1) as u64;
        if o.scale_to == Scale::None {
            if precision == 0 {
                val = simple_round(val, round);
            } else {
                let p = self.pow10(precision);
                val = simple_round(val.mul(p), round).div(p);
            }
            // int への変換 (精度は 18 以下に制限済み)
            let prec = precision as usize;
            if o.zero_padding_width > limit {
                return Err(self.prepare_failed(val, out));
            }
            self.format_fixed(val, prec, o.zero_padding_width);
            if self.num.len() >= BUF_SIZE {
                return Err(self.prepare_failed(val, out));
            }
            return Ok(());
        }

        let base: u64 = if matches!(o.scale_to, Scale::Iec | Scale::IecI) {
            1024
        } else {
            1000
        };
        let base_f = F80::from_u64(base);
        let (v, mut power) = expld(val, base);
        val = v;
        let power_adjust = match o.user_precision {
            Some(up) => (power * 3).min(up),
            None => u64::from(val.abs().lt(F80::from_u64(10))),
        };
        if power_adjust == 0 {
            // 1 を掛けて 1 で割るのは何もしないのと同じ
            val = simple_round(val, round);
        } else {
            let p = self.pow10(power_adjust);
            val = simple_round(val.mul(p), round).div(p);
        }
        if !val.abs().lt(base_f) {
            val = val.div(base_f);
            power += 1;
        }
        let show_decimal_point = !val.is_zero() && val.abs().lt(F80::from_u64(10)) && power > 0;
        // C の `int prec = user_precision` (下位 32 ビット。負なら printf の既定の 6)
        let prec = match o.user_precision {
            Some(up) => {
                let p = up as u32 as i32;
                if p < 0 {
                    6
                } else {
                    p as u64
                }
            }
            None => u64::from(show_decimal_point),
        };
        if prec >= limit || o.zero_padding_width >= limit {
            return Err(self.prepare_failed(val, out));
        }
        self.format_fixed(val, prec as usize, o.zero_padding_width);
        self.num.extend_from_slice(suffix_power_char(power));
        if self.num.len() >= BUF_SIZE - 1 {
            return Err(self.prepare_failed(val, out));
        }
        if o.scale_to == Scale::IecI && power > 0 {
            self.num.push(b'i');
        }
        Ok(())
    }
}

/// GNU の `simple_strtod_int`。戻り値は (状態, 終わりの位置, 値, 負か)。
fn strtod_int(buf: &[u8], mut s: usize) -> (Sse, usize, F80, bool) {
    let negative = at(buf, s) == b'-';
    if negative {
        s += 1;
    }
    let mut e = Sse::Ok;
    let mut end = s;
    let mut digits = 0u32;
    // 19 桁までは u64 で正確に計算できる (80 ビットの仮数は 64 ビット)
    let mut small: u64 = 0;
    let mut big: Option<F80> = None;
    let ten = F80::from_u64(10);
    // 18 桁までの高速な場合 (精度の警告もあふれも起きない)
    while let Some(&c) = buf.get(end) {
        let digit = c.wrapping_sub(b'0');
        if digit > 9 {
            break;
        }
        if small != 0 || digit != 0 {
            if digits == 18 {
                break;
            }
            digits += 1;
        }
        small = small * 10 + u64::from(digit);
        end += 1;
    }
    while at(buf, end).is_ascii_digit() {
        let digit = at(buf, end) - b'0';
        let nonzero = match big {
            Some(v) => !v.is_zero(),
            None => small != 0,
        };
        if nonzero || digit != 0 {
            digits += 1;
        }
        if u64::from(digits) > MAX_UNSCALED_DIGITS {
            e = Sse::PrecisionLoss;
        }
        if digits > MAX_ACCEPTABLE_DIGITS {
            return (Sse::Overflow, end, F80::ZERO, negative);
        }
        match big {
            Some(v) => big = Some(v.mul(ten).add(F80::from_u64(u64::from(digit)))),
            None if digits < 19 => small = small * 10 + u64::from(digit),
            None => {
                big = Some(
                    F80::from_u64(small)
                        .mul(ten)
                        .add(F80::from_u64(u64::from(digit))),
                );
            }
        }
        end += 1;
    }
    let found_digit = end > s;
    if !found_digit && at(buf, end) != b'.' {
        return (Sse::InvalidNumber, end, F80::ZERO, negative);
    }
    let mut val = big.unwrap_or_else(|| F80::from_u64(small));
    if negative {
        val = val.negate();
    }
    (e, end, val, negative)
}

/// GNU の `powerld`。`x == 0` なら 1。
fn powerld(base: F80, x: u64) -> F80 {
    if x == 0 {
        return F80::ONE;
    }
    let mut result = base;
    for _ in 1..x {
        result = result.mul(base);
        if !result.is_finite() {
            break;
        }
    }
    result
}

/// GNU の `expld`。`|val| < base` になるまで割り、(値, 割った回数) を返す。
fn expld(mut val: F80, base: u64) -> (F80, u64) {
    let mut power = 0;
    if val.is_finite() {
        let b = F80::from_u64(base);
        while !val.abs().lt(b) {
            power += 1;
            val = val.div(b);
        }
    }
    (val, power)
}

/// GNU の `suffix_power` (`valid_suffix` を満たさなければ `None`。NUL は 0 乗)。
fn suffix_power(c: u8) -> Option<u64> {
    Some(match c {
        0 => 0,
        b'K' => 1,
        b'M' => 2,
        b'G' => 3,
        b'T' => 4,
        b'P' => 5,
        b'E' => 6,
        b'Z' => 7,
        b'Y' => 8,
        b'R' => 9,
        b'Q' => 10,
        _ => return None,
    })
}

/// GNU の `suffix_power_char`。
fn suffix_power_char(power: u64) -> &'static [u8] {
    const CHARS: [&[u8]; 11] = [
        b"", b"K", b"M", b"G", b"T", b"P", b"E", b"Z", b"Y", b"R", b"Q",
    ];
    CHARS.get(power as usize).copied().unwrap_or(b"(error)")
}

/// C の `(intmax_t) v` の切り上げ (GNU の `simple_round_ceiling`)。
fn ceil_i64(v: F80) -> i64 {
    let i = v.trunc_i64();
    if F80::from_i64(i).lt(v) {
        i.wrapping_add(1)
    } else {
        i
    }
}

/// GNU の `simple_round`。
fn simple_round(val: F80, t: Round) -> F80 {
    // |val| < 2^62 なら `val / INTMAX_MAX` の整数部は 0 で、`val` から引く値も 0 になる
    const TWO_62: F80 = F80 {
        neg: false,
        kind: Kind::Finite {
            mant: 1 << 63,
            exp: -1,
        },
    };
    if val.abs().lt(TWO_62) {
        return F80::from_i64(round_small(val, t));
    }
    simple_round_full(val, t)
}

/// `simple_round` を GNU と同じく常に `INTMAX_MAX` で分解して計算する。
fn simple_round_full(val: F80, t: Round) -> F80 {
    let imax = F80::from_i64(i64::MAX);
    let mul = val.div(imax).trunc_i64();
    let base = imax.mul(F80::from_i64(mul));
    let val = val.sub(base);
    base.add(F80::from_i64(round_small(val, t)))
}

/// `simple_round` の `switch` の部分 (整数に丸める)。
fn round_small(val: F80, t: Round) -> i64 {
    const HALF: F80 = F80 {
        neg: false,
        kind: Kind::Finite {
            mant: 1 << 63,
            exp: -64,
        },
    };
    let floor = |v: F80| ceil_i64(v.negate()).wrapping_neg();
    match t {
        Round::Ceiling => ceil_i64(val),
        Round::Floor => floor(val),
        Round::FromZero => {
            if val.lt(F80::ZERO) {
                floor(val)
            } else {
                ceil_i64(val)
            }
        }
        Round::ToZero => val.trunc_i64(),
        Round::Nearest => {
            if val.lt(F80::ZERO) {
                val.sub(HALF).trunc_i64()
            } else {
                val.add(HALF).trunc_i64()
            }
        }
    }
}

/// 10^k の近似値 (境目に近いかの判定にだけ使う)。
const POW10_F64: [f64; 28] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
    1e17, 1e18, 1e19, 1e20, 1e21, 1e22, 1e23, 1e24, 1e25, 1e26, 1e27,
];

/// `expld (val, 10, &x)` の `x` (10 未満になるまで 10 で割った回数)。
///
/// 10 のべき乗の境目から十分に離れていれば、割り算の丸めの誤差は回数に影響しないので、
/// 正確な 10 のべき乗 (10^27 まで) との比較で求める。境目に近ければ GNU と同じく割り算を繰り返す。
fn expld10_count(val: F80, pow10: &[F80]) -> u64 {
    const EXACT: usize = 27;
    if !val.is_finite() {
        return 0;
    }
    let a = val.abs();
    // pow10[k] は 10^k (27 乗までは正確)
    let x = match a.kind {
        Kind::Finite { mant, exp } if mant >> 63 == 1 && !a.lt(pow10[1]) => {
            // a >= 2^b なので 10^floor(b × log10 2) <= a
            let b = i64::from(exp) + 63;
            let guess = ((b * 1233) >> 12) as usize;
            if guess + 1 >= EXACT {
                return expld(val, 10).1;
            }
            let mut x = guess;
            while x + 1 < EXACT && !a.lt(pow10[x + 1]) {
                x += 1;
            }
            x
        }
        _ if a.lt(pow10[1]) => 0,
        _ => return expld(val, 10).1,
    };
    if x < EXACT {
        let v = a.to_f64_approx();
        let hi = POW10_F64[x + 1];
        let lo = POW10_F64[x];
        let near = v > hi * (1.0 - 1e-12) || (x > 0 && v < lo * (1.0 + 1e-12));
        if !near {
            return x as u64;
        }
    }
    expld(val, 10).1
}

/// `%.{prec}Lf` の高速な場合 (精度 19 以下で、値 × 10^prec が 128 ビットで正確に計算できる)。
/// 扱えなければ何もせずに `false` を返す。
fn fast_fixed(v: F80, prec: usize, out: &mut Vec<u8>) -> bool {
    if prec > 19 {
        return false;
    }
    let (mant, exp) = match v.kind {
        Kind::Zero => (0, 0),
        Kind::Finite { mant, exp } => (mant, exp),
        _ => return false,
    };
    let scale = 10u128.pow(prec as u32);
    let q: u128 = if exp >= 0 {
        if exp > 60 {
            return false;
        }
        match (u128::from(mant) << exp).checked_mul(scale) {
            Some(q) => q,
            None => return false,
        }
    } else {
        let s = exp.unsigned_abs();
        if s >= 128 {
            return false;
        }
        let prod = u128::from(mant) * scale;
        let q = prod >> s;
        let r = prod & ((1u128 << s) - 1);
        let half = 1u128 << (s - 1);
        if r > half || (r == half && q & 1 == 1) {
            q + 1
        } else {
            q
        }
    };
    if v.neg {
        out.push(b'-');
    }
    let mut tmp = [0u8; 40];
    let mut n = 0;
    let mut q = q;
    while q > u128::from(u64::MAX) {
        tmp[n] = b'0' + (q % 10) as u8;
        q /= 10;
        n += 1;
    }
    let mut q = q as u64;
    while q > 0 || n <= prec {
        tmp[n] = b'0' + (q % 10) as u8;
        q /= 10;
        n += 1;
    }
    for i in (0..n).rev() {
        out.push(tmp[i]);
        if i == prec && prec > 0 {
            out.push(b'.');
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show(v: F80, prec: usize) -> String {
        let mut f = Formatter::new(Spec::fixed(Some(prec), None));
        let mut s = Vec::new();
        f.format(v, &mut s);
        String::from_utf8(s).unwrap()
    }

    #[test]
    fn rounding() {
        let v = F80::from_u64(25).div(F80::from_u64(10));
        assert_eq!(show(simple_round(v, Round::Nearest), 0), "3");
        assert_eq!(show(simple_round(v, Round::FromZero), 0), "3");
        assert_eq!(show(simple_round(v, Round::ToZero), 0), "2");
        assert_eq!(show(simple_round(v.negate(), Round::Ceiling), 0), "-2");
        assert_eq!(show(simple_round(v.negate(), Round::Floor), 0), "-3");
    }

    #[test]
    fn int_parse() {
        let (e, end, v, neg) = strtod_int(b"-1234x\0", 0);
        assert_eq!((e, end, neg), (Sse::Ok, 5, true));
        assert_eq!(show(v, 0), "-1234");
        let (e, ..) = strtod_int(b"x\0", 0);
        assert_eq!(e, Sse::InvalidNumber);
        let (e, ..) = strtod_int(b"1234567890123456789\0", 0);
        assert_eq!(e, Sse::PrecisionLoss);
    }

    #[test]
    fn division() {
        let v = F80::from_u64(1).div(F80::from_u64(3));
        assert_eq!(show(v, 20), "0.33333333333333333334");
        assert_eq!(expld(F80::from_u64(123_456), 10).1, 5);
    }

    /// 固定シードの擬似乱数 (xorshift64)。
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    fn finite(neg: bool, mant: u64, exp: i32) -> F80 {
        crate::f80::round(neg, u128::from(mant), i64::from(exp), false).0
    }

    /// 境目の値と乱数の値。
    fn samples() -> Vec<F80> {
        let mut v = Vec::new();
        let two62 = finite(false, 1, 62);
        let ulp = finite(false, 1, 0);
        for b in [two62, finite(false, 1, 63), finite(false, 1, 64)] {
            v.extend([
                b,
                b.sub(ulp),
                b.add(ulp),
                b.add(F80::ONE.div(F80::from_u64(2))),
            ]);
        }
        let ten = F80::from_u64(10);
        let mut p = F80::ONE;
        for _ in 0..40 {
            let eps = F80::ONE.div(F80::from_u64(1 << 40));
            v.extend([
                p,
                p.sub(F80::ONE),
                p.add(F80::ONE),
                p.mul(F80::ONE.sub(eps)),
                p.mul(F80::ONE.add(eps)),
                p.sub(F80::ONE.div(F80::from_u64(2))),
            ]);
            p = p.mul(ten);
        }
        // 19 桁・20 桁の整数と、exp > 60 の値
        v.extend([
            F80::from_u64(9_999_999_999_999_999_999),
            F80::from_u64(10_000_000_000_000_000_000),
            F80::from_u64(u64::MAX),
            finite(false, u64::MAX, 61),
            finite(false, 1 << 63, 60),
        ]);
        let mut rng = Rng(0x1234_5678_9abc_def0);
        for _ in 0..20_000 {
            let mant = rng.next() | 1 << 63;
            let exp = (rng.next() % 160) as i32 - 100;
            v.push(finite(false, mant, exp));
        }
        let neg: Vec<F80> = v.iter().map(|x| x.negate()).collect();
        v.extend(neg);
        v.push(F80::ZERO);
        v.push(F80::ZERO.negate());
        v
    }

    #[test]
    fn fast_fixed_matches_formatter() {
        let mut checked = 0;
        for v in samples() {
            for prec in [0, 1, 2, 3, 6, 18, 19] {
                let mut fast = Vec::new();
                if !fast_fixed(v, prec, &mut fast) {
                    continue;
                }
                checked += 1;
                let mut f = Formatter::new(Spec::fixed(Some(prec), None));
                let mut slow = Vec::new();
                f.format(v, &mut slow);
                assert_eq!(fast, slow, "{v:?} prec={prec}");
            }
        }
        assert!(checked > 100_000);
    }

    #[test]
    fn expld10_count_matches_expld() {
        let ten = F80::from_u64(10);
        let mut pow10 = vec![F80::ONE];
        for _ in 1..64 {
            pow10.push(pow10[pow10.len() - 1].mul(ten));
        }
        for v in samples() {
            assert_eq!(expld10_count(v, &pow10), expld(v, 10).1, "{v:?}");
        }
    }

    #[test]
    fn simple_round_matches_full() {
        for v in samples() {
            for t in [
                Round::Ceiling,
                Round::Floor,
                Round::FromZero,
                Round::ToZero,
                Round::Nearest,
            ] {
                assert_eq!(simple_round(v, t), simple_round_full(v, t), "{v:?} {t:?}");
            }
        }
    }

    /// GNU の `simple_strtod_int` を桁ごとに 80 ビットで計算する版。
    fn strtod_int_slow(buf: &[u8], mut s: usize) -> (Sse, usize, F80, bool) {
        let negative = at(buf, s) == b'-';
        if negative {
            s += 1;
        }
        let mut e = Sse::Ok;
        let mut end = s;
        let mut digits = 0u32;
        let mut val = F80::ZERO;
        while at(buf, end).is_ascii_digit() {
            let digit = at(buf, end) - b'0';
            if !val.is_zero() || digit != 0 {
                digits += 1;
            }
            if u64::from(digits) > MAX_UNSCALED_DIGITS {
                e = Sse::PrecisionLoss;
            }
            if digits > MAX_ACCEPTABLE_DIGITS {
                return (Sse::Overflow, end, F80::ZERO, negative);
            }
            val = val
                .mul(F80::from_u64(10))
                .add(F80::from_u64(u64::from(digit)));
            end += 1;
        }
        if end == s && at(buf, end) != b'.' {
            return (Sse::InvalidNumber, end, F80::ZERO, negative);
        }
        if negative {
            val = val.negate();
        }
        (e, end, val, negative)
    }

    #[test]
    fn strtod_int_matches_slow() {
        let mut inputs: Vec<String> = Vec::new();
        for n in 1..=36 {
            inputs.push("9".repeat(n));
            inputs.push(format!("1{}", "0".repeat(n)));
            inputs.push(format!("000{}", "7".repeat(n)));
            inputs.push(format!("-{}5", "1".repeat(n)));
        }
        let mut rng = Rng(42);
        for _ in 0..20_000 {
            let len = 1 + (rng.next() % 36) as usize;
            let digits: String = (0..len)
                .map(|_| char::from(b'0' + (rng.next() % 10) as u8))
                .collect();
            inputs.push(digits);
        }
        for s in inputs {
            let mut buf = s.clone().into_bytes();
            buf.extend_from_slice(b"x\0\0");
            assert_eq!(strtod_int(&buf, 0), strtod_int_slow(&buf, 0), "{s}");
        }
    }
}
