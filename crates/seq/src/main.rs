//! `seq`: 数値の列を出力する (GNU coreutils 互換)。
//!
//! 起動時間を短くするため、Rust の標準の起動処理 (`lang_start`) を省いて `#![no_main]` で
//! C の `main` を直接定義する (`true` と同じ。理由は true の README を参照)。

#![cfg_attr(not(test), no_main)]

// `#![no_main]` のとき std が引数を受け取れるのは、glibc の Linux (`.init_array`) と
// Apple (`_NSGetArgv`) と Windows (`GetCommandLineW`) だけ。それ以外の Unix (musl の Linux 等) では
// `args_os()` が黙って空になるため、ビルドを止める
#[cfg(all(
    unix,
    not(target_vendor = "apple"),
    not(all(target_os = "linux", target_env = "gnu"))
))]
compile_error!("#![no_main] で引数を受け取れるのは glibc の Linux・Apple・Windows だけ");

mod args;
mod decimal;
mod fast;
mod output;

use std::io;

use args::{Command, Options};
use fsh_common::ctype::is_space;
use fsh_common::f80::printf::{self, Formatter, Piece, Rendered, Spec};
use fsh_common::f80::{self, F80};
use fsh_common::quote::{locale_quote, locale_quote_bytes};
use fsh_common::{is_broken_pipe, locale};
use output::Output;

const PROG: &str = "seq";

const HELP: &str = "\
Usage: seq [OPTION]... LAST
  or:  seq [OPTION]... FIRST LAST
  or:  seq [OPTION]... FIRST INCREMENT LAST
Print numbers from FIRST to LAST, in steps of INCREMENT.

Mandatory arguments to long options are mandatory for short options too.
  -f, --format=FORMAT      use printf style floating-point FORMAT
  -s, --separator=STRING   use STRING to separate numbers (default: \\n)
  -w, --equal-width        equalize width by padding with leading zeroes
      --help        display this help and exit
      --version     output version information and exit

If FIRST or INCREMENT is omitted, it defaults to 1.  That is, an
omitted INCREMENT defaults to 1 even when LAST is smaller than FIRST.
The sequence of numbers ends when the sum of the current number and
INCREMENT would become greater than LAST.
FIRST, INCREMENT, and LAST are interpreted as floating point values.
INCREMENT is usually positive if FIRST is smaller than LAST, and
INCREMENT is usually negative if FIRST is greater than LAST.
INCREMENT must not be 0; none of FIRST, INCREMENT and LAST may be NaN.
FORMAT must be suitable for printing one argument of type 'double';
it defaults to %.PRECf if FIRST, INCREMENT, and LAST are all fixed point
decimal numbers with maximum precision PREC, and to %g otherwise.

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// GNU の `SEQ_FAST_STEP_LIMIT` (整数だけの高速な処理を使う増分の上限)。
const SEQ_FAST_STEP_LIMIT: u64 = 200;

const INT_MAX: i32 = i32::MAX;

/// 処理を打ち切るエラー。
enum Fatal {
    /// 使い方の誤り (`Try 'seq --help' ...` を続けて表示する)。
    Usage(Vec<u8>),
    /// それ以外のエラー (メッセージだけを表示する)。
    Error(Vec<u8>),
    /// 書き込みエラー。
    Write(io::Error),
}

impl From<io::Error> for Fatal {
    fn from(e: io::Error) -> Self {
        Fatal::Write(e)
    }
}

/// C の `main`。標準の起動処理を経ずに呼ばれる。
#[cfg(not(test))]
#[no_mangle]
pub extern "C" fn main(
    _argc: std::ffi::c_int,
    _argv: *const *const std::ffi::c_char,
) -> std::ffi::c_int {
    fsh_common::closeout::close_stdout_at_exit(PROG);
    // 標準の起動処理が行っていた SIGPIPE の無視を自分で行う (読み手が終了したら EPIPE で静かに終了する)
    fsh_common::signal::ignore_sigpipe();
    start()
}

/// コマンドの入口。終了コードを返す。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn start() -> i32 {
    let cmd = match args::parse(std::env::args_os().skip(1).collect()) {
        Ok(cmd) => cmd,
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
    };
    let file = match fsh_common::stdout_file() {
        Ok(mut f) => {
            // GNU の書き込みの単位 (BUFSIZ)
            f.set_message_size(8192);
            f
        }
        Err(e) => {
            fsh_common::report_write_error(PROG, &e);
            return 1;
        }
    };
    let mut out = Output::new(file);
    let result = match cmd {
        Command::Help => {
            out.buf.extend_from_slice(HELP.as_bytes());
            Ok(())
        }
        Command::Version => {
            out.buf
                .extend_from_slice(fsh_common::version_text(PROG).as_bytes());
            Ok(())
        }
        Command::Run(opts) => run(&opts, &mut out, locale::ctype_is_utf8()),
    };
    // 出力済みの分を書き出してからエラーを表示する (GNU の error() と同じ順序)
    let flushed = out.flush();
    let result = match (result, flushed) {
        (Err(Fatal::Write(e)), _) | (Ok(()), Err(e)) => Err(Fatal::Write(e)),
        (r, _) => r,
    };
    match result {
        Ok(()) => 0,
        // `seq ... | head` のように読み手が先に終了した場合は静かに終了する
        Err(Fatal::Write(e)) if is_broken_pipe(&e) => 0,
        Err(Fatal::Write(e)) => {
            fsh_common::report_write_error(PROG, &e);
            1
        }
        Err(Fatal::Usage(msg)) => {
            fsh_common::report_error_bytes(PROG, &msg);
            fsh_common::report_try_help(PROG);
            1
        }
        Err(Fatal::Error(msg)) => {
            fsh_common::report_error_bytes(PROG, &msg);
            1
        }
    }
}

/// オペランドの値と、入力の形から決まる表示幅・小数部の桁数 (GNU の `struct operand`)。
#[derive(Clone, Copy, Debug)]
struct Operand {
    value: F80,
    /// 入力に近い形で表示したときの幅 (GNU と同じく `size_t` の桁あふれを再現する)。
    width: u64,
    /// 小数点以下の桁数。固定小数点で表せなければ `INT_MAX`。
    precision: i32,
}

impl Operand {
    const ONE: Operand = Operand {
        value: F80::ONE,
        width: 1,
        precision: 0,
    };
}

/// C の `strtol (s, NULL, 10)` (あふれたら飽和)。
fn strtol(s: &[u8]) -> i64 {
    let mut i = 0;
    while s.get(i).is_some_and(|&c| is_space(c)) {
        i += 1;
    }
    let neg = match s.get(i) {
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
    let mut v: i128 = 0;
    while let Some(&c) = s.get(i).filter(|c| c.is_ascii_digit()) {
        v = (v * 10 + i128::from(c - b'0')).min(i128::from(i64::MAX) + 1);
        i += 1;
    }
    let v = if neg { -v } else { v };
    v.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
}

/// GNU の `scan_arg`。
fn scan_arg(arg: &[u8], utf8: bool) -> Result<Operand, Fatal> {
    let Some(value) = f80::xstrtold(arg) else {
        return Err(Fatal::Usage(
            format!(
                "invalid floating point argument: {}",
                locale_quote_bytes(arg, utf8)
            )
            .into_bytes(),
        ));
    };
    if value.is_nan() {
        return Err(Fatal::Usage(
            format!(
                "invalid {} argument: {}",
                locale_quote("not-a-number", utf8),
                locale_quote_bytes(arg, utf8)
            )
            .into_bytes(),
        ));
    }
    // 空白と '+' は出力しないので幅に含めない
    let skip = arg
        .iter()
        .take_while(|&&c| is_space(c) || c == b'+')
        .count();
    let arg = &arg[skip..];
    let mut ret = Operand {
        value,
        width: 0,
        precision: INT_MAX,
    };
    let decimal_point = arg.iter().position(|&c| c == b'.');
    if decimal_point.is_none() && !arg.contains(&b'p') {
        ret.precision = 0;
    }
    if !arg.iter().any(|&c| c == b'x' || c == b'X') && value.is_finite() {
        let mut fraction_len = 0u64;
        ret.width = arg.len() as u64;
        if let Some(dp) = decimal_point {
            fraction_len = arg[dp + 1..]
                .iter()
                .take_while(|&&c| c != b'e' && c != b'E')
                .count() as u64;
            if fraction_len <= INT_MAX as u64 {
                ret.precision = fraction_len as i32;
            }
            let adjust: u64 = if fraction_len == 0 {
                // "#." は "#" と同じ幅
                u64::MAX
            } else {
                // ".#" と "-.#" は "0.#" と同じ幅
                u64::from(dp == 0 || !arg[dp - 1].is_ascii_digit())
            };
            ret.width = ret.width.wrapping_add(adjust);
        }
        let e = arg
            .iter()
            .position(|&c| c == b'e')
            .or_else(|| arg.iter().position(|&c| c == b'E'));
        if let Some(e) = e {
            let mut exponent = strtol(&arg[e + 1..]).max(-i64::MAX);
            let delta = if exponent < 0 {
                -exponent
            } else {
                -(i64::from(ret.precision).min(exponent))
            };
            ret.precision = i64::from(ret.precision).wrapping_add(delta) as i32;
            // 指数部は出力しないので幅に含めない
            ret.width = ret.width.wrapping_sub((arg.len() - e) as u64);
            if exponent < 0 {
                match decimal_point {
                    Some(dp) if e == dp + 1 => ret.width = ret.width.wrapping_add(1),
                    Some(_) => {}
                    None => ret.width = ret.width.wrapping_add(1),
                }
                exponent = -exponent;
            } else {
                if decimal_point.is_some() && ret.precision == 0 && fraction_len != 0 {
                    ret.width = ret.width.wrapping_sub(1);
                }
                exponent -= fraction_len.min(exponent as u64) as i64;
            }
            ret.width = ret.width.wrapping_add(exponent as u64);
        }
    }
    Ok(ret)
}

/// GNU の `get_default_format`。
fn default_format(first: &Operand, step: &Operand, last: &Operand, equal_width: bool) -> Spec {
    let prec = first.precision.max(step.precision);
    if prec != INT_MAX && last.precision != INT_MAX {
        if !equal_width {
            return Spec::fixed(precision_arg(prec), None);
        }
        // int の差を size_t に足す (C の変換と同じく符号拡張してから桁あふれさせる)
        let widen = |w: u64, d: i32| w.wrapping_add(i64::from(d) as u64);
        let mut first_width = widen(first.width, prec.wrapping_sub(first.precision));
        let mut last_width = widen(last.width, prec.wrapping_sub(last.precision));
        if last.precision != 0 && prec == 0 {
            last_width = last_width.wrapping_sub(1);
        }
        if last.precision == 0 && prec != 0 {
            last_width = last_width.wrapping_add(1);
        }
        if first.precision == 0 && prec != 0 {
            first_width = first_width.wrapping_add(1);
        }
        let width = first_width.max(last_width);
        if width <= INT_MAX as u64 {
            return Spec::fixed(precision_arg(prec), Some(width as usize));
        }
    }
    Spec::general()
}

/// `%.{prec}Lf` の精度。負の値 (桁あふれ) は glibc と同じく精度の指定が無いもの (6) とする。
fn precision_arg(prec: i32) -> Option<usize> {
    usize::try_from(prec).ok()
}

/// GNU の `all_digits_p`。
fn all_digits(s: &[u8]) -> bool {
    !s.is_empty() && s.iter().all(u8::is_ascii_digit)
}

fn run(opts: &Options, out: &mut Output, utf8: bool) -> Result<(), Fatal> {
    let ops = &opts.operands;
    let n_args = ops.len();
    if n_args < 1 {
        return Err(Fatal::Usage(b"missing operand".to_vec()));
    }
    if n_args > 3 {
        return Err(Fatal::Usage(
            format!("extra operand {}", locale_quote_bytes(&ops[3], utf8)).into_bytes(),
        ));
    }
    let user_spec = match &opts.format {
        Some(fmt) => match printf::parse(fmt) {
            Ok(spec) => Some(spec),
            Err(e) => return Err(Fatal::Error(e.message(&locale_quote_bytes(fmt, utf8)))),
        },
        None => None,
    };
    if user_spec.is_some() && opts.equal_width {
        return Err(Fatal::Usage(
            b"format string may not be specified when printing equal width strings".to_vec(),
        ));
    }
    let single_sep = opts.separator.len() == 1;
    let plain = user_spec.is_none() && !opts.equal_width && single_sep;

    // 整数だけなら任意の長さの 10 進数字の列のまま処理する
    let mut fast_step = Some(1);
    if n_args == 3 {
        fast_step = None;
        if all_digits(&ops[1]) {
            if let Some(v) = f80::xstrtold(&ops[1]) {
                if F80::ZERO.lt(v) && !F80::from_u64(SEQ_FAST_STEP_LIMIT).lt(v) {
                    fast_step = v.trunc_u64();
                }
            }
        }
    }
    if plain
        && all_digits(&ops[0])
        && (n_args == 1 || all_digits(&ops[1]))
        && (n_args < 3 || (fast_step.is_some() && all_digits(&ops[2])))
    {
        let s1: &[u8] = if n_args == 1 { b"1" } else { &ops[0] };
        let s2 = &ops[n_args - 1];
        if fast::seq_fast(s1, Some(s2), fast_step.unwrap_or(1), opts.separator[0], out)? {
            return Ok(());
        }
    }

    let mut first = Operand::ONE;
    let mut step = Operand::ONE;
    let mut last = scan_arg(&ops[0], utf8)?;
    if n_args >= 2 {
        first = last;
        last = scan_arg(&ops[1], utf8)?;
        if n_args == 3 {
            step = last;
            if step.value.is_zero() {
                return Err(Fatal::Usage(
                    format!(
                        "invalid Zero increment value: {}",
                        locale_quote_bytes(&ops[1], utf8)
                    )
                    .into_bytes(),
                ));
            }
            last = scan_arg(&ops[2], utf8)?;
        }
    }

    // 1e1 のような整数や、終わりが inf の場合にも高速な処理を試す
    if plain
        && first.precision == 0
        && step.precision == 0
        && last.precision == 0
        && first.value.is_finite()
        && !first.value.lt(F80::ZERO)
        && !last.value.lt(F80::ZERO)
        && F80::ZERO.lt(step.value)
        && !F80::from_u64(SEQ_FAST_STEP_LIMIT).lt(step.value)
    {
        let mut int_fmt = Formatter::new(Spec::fixed(Some(0), None));
        let mut s1 = Vec::new();
        int_fmt.format(first.value, &mut s1);
        let s2 = if last.value.is_finite() {
            let mut s = Vec::new();
            int_fmt.format(last.value, &mut s);
            Some(s)
        } else {
            None
        };
        if s1[0] != b'-' && s2.as_ref().is_none_or(|s| s[0] != b'-') {
            let step_int = step.value.trunc_u64().unwrap_or(1);
            if fast::seq_fast(&s1, s2.as_deref(), step_int, opts.separator[0], out)? {
                return Ok(());
            }
        }
    }

    let spec = match user_spec {
        Some(spec) => spec,
        None => {
            let spec = default_format(&first, &step, &last, opts.equal_width);
            // 単純な 10 進数なら値を固定小数点の整数として扱う
            let texts: [&[u8]; 3] = match n_args {
                1 => [b"1", b"1", &ops[0]],
                2 => [&ops[0], b"1", &ops[1]],
                _ => [&ops[0], &ops[1], &ops[2]],
            };
            if decimal::seq_decimal(texts, first.value, step.value, &spec, &opts.separator, out)? {
                return Ok(());
            }
            spec
        }
    };
    print_numbers(
        spec,
        first.value,
        step.value,
        last.value,
        &opts.separator,
        out,
    )
}

/// GNU の `print_numbers`。
fn print_numbers(
    spec: Spec,
    first: F80,
    step: F80,
    last: F80,
    separator: &[u8],
    out: &mut Output,
) -> Result<(), Fatal> {
    let descending = step.lt(F80::ZERO);
    let past_last = |x: F80| if descending { x.lt(last) } else { last.lt(x) };
    if past_last(first) {
        return Ok(());
    }
    if spec.overflows() {
        // glibc の printf は幅・精度が INT_MAX を超えると EOVERFLOW で失敗する
        // (文面はプラットフォームによらず glibc のもの)
        return Err(Fatal::Error(
            format!("write error: {}", fsh_common::xstrtol::EOVERFLOW_MESSAGE).into_bytes(),
        ));
    }
    let mut fmt = Formatter::new(spec);
    let mut x = first;
    let mut i = F80::ONE;
    let mut x_str = Rendered::default();
    let mut x0_str = Rendered::default();
    let mut x_text = Vec::new();
    loop {
        fmt.render(x, &mut x_str);
        write_formatted(&fmt.spec, &x_str, out)?;
        out.maybe_flush()?;
        x = first + i * step;
        i = i + F80::ONE;
        if past_last(x) {
            // LAST を少し超えた値が LAST と同じに表示され、直前の値とは異なる表示になるなら、
            // 丸めの誤差とみなしてその値も出力する (`seq 0 0.000001 0.000003` 等)。
            // 前置き・後置きはどちらも同じなので、数値の部分だけを比べる。
            // (x_str には直前の値の表示が入っているので、x0_str に移して使う)
            std::mem::swap(&mut x_str, &mut x0_str);
            fmt.render(x, &mut x_str);
            // 0 や空白の長い並びは、縮めても値 (と解釈できるかどうか) が変わらない
            x_text.clear();
            x_str.write_capped(&mut x_text, 2);
            let print_extra =
                f80::xstrtold(&x_text).is_some_and(|v| v.num_eq(last)) && !x0_str.same_as(&x_str);
            if !print_extra {
                break;
            }
            out.buf.extend_from_slice(separator);
            write_formatted(&fmt.spec, &x_str, out)?;
            break;
        }
        out.buf.extend_from_slice(separator);
    }
    out.buf.push(b'\n');
    Ok(())
}

/// 書き出すときの並びの 1 回分の長さ。
const RUN_CHUNK: usize = 4096;

/// [`Formatter::render`] の結果 `r` に書式の前置き・後置きを付けて `out` に書き出す
/// (長い並びは少しずつ追加して書き出す)。
fn write_formatted(spec: &Spec, r: &Rendered, out: &mut Output) -> io::Result<()> {
    out.buf.extend_from_slice(&spec.prefix);
    if let Some(bytes) = r.as_contiguous() {
        out.buf.extend_from_slice(bytes);
    } else {
        for p in r.pieces() {
            match p {
                Piece::Bytes(s) => out.buf.extend_from_slice(s),
                Piece::Run(b, mut n) => {
                    while n > 0 {
                        let c = n.min(RUN_CHUNK);
                        out.buf.resize(out.buf.len() + c, b);
                        out.maybe_flush()?;
                        n -= c;
                    }
                }
            }
        }
    }
    out.buf.extend_from_slice(&spec.suffix);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(s: &str) -> (u64, i32) {
        match scan_arg(s.as_bytes(), false) {
            Ok(o) => (o.width, o.precision),
            Err(_) => panic!("{s}"),
        }
    }

    #[test]
    fn scan_widths_and_precisions() {
        assert_eq!(scan("10"), (2, 0));
        assert_eq!(scan("-.5"), (4, 1));
        assert_eq!(scan("1."), (1, 0));
        assert_eq!(scan("+1.50"), (4, 2));
        assert_eq!(scan("1e3"), (4, 0));
        assert_eq!(scan("1.5e1"), (2, 0));
        assert_eq!(scan("1e-3"), (5, 3));
        assert_eq!(scan("1.25e-1"), (5, 3));
        assert_eq!(scan("0x10"), (0, 0));
        assert_eq!(scan("0x1p3"), (0, INT_MAX));
        assert_eq!(scan("inf"), (0, 0));
    }

    #[test]
    fn strtol_saturates() {
        assert_eq!(strtol(b"-5"), -5);
        assert_eq!(strtol(b"+99999999999999999999"), i64::MAX);
        assert_eq!(strtol(b"-99999999999999999999"), i64::MIN);
    }
}
