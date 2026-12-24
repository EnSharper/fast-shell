//! `csplit`: ファイルを文脈 (行番号・正規表現) で分割する (GNU coreutils 互換)。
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
mod format;
mod input;
mod signals;
mod split;

use args::{Command, Options};
use format::Suffix;
use fsh_common::out::Out;
use fsh_common::quote::{locale_quote_bytes, shell_quote, Style};
use fsh_common::regex::{Regex, Syntax};
use fsh_common::xstrtol::{xstrtoimax, xstrtoumax, Status};
use fsh_common::{io_error_message, locale, osstr};
use input::Input;
use split::{Control, Exit, Naming, Splitter};

const PROG: &str = "csplit";

const HELP: &str = "\
Usage: csplit [OPTION]... FILE PATTERN...
Output pieces of FILE separated by PATTERN(s) to files 'xx00', 'xx01', ...,
and output byte counts of each piece to standard output.

Read standard input if FILE is -

Mandatory arguments to long options are mandatory for short options too.
  -b, --suffix-format=FORMAT  use sprintf FORMAT instead of %02d
  -f, --prefix=PREFIX        use PREFIX instead of 'xx'
  -k, --keep-files           do not remove output files on errors
      --suppress-matched     suppress the lines matching PATTERN
  -n, --digits=DIGITS        use specified number of digits instead of 2
  -s, --quiet, --silent      do not print counts of output file sizes
  -z, --elide-empty-files    suppress empty output files
      --help        display this help and exit
      --version     output version information and exit

Each PATTERN may be:
  INTEGER            copy up to but not including specified line number
  /REGEXP/[OFFSET]   copy up to but not including a matching line
  %REGEXP%[OFFSET]   skip to, but not including a matching line
  {INTEGER}          repeat the previous pattern specified number of times
  {*}                repeat the previous pattern as many times as possible

A line OFFSET is an integer optionally preceded by '+' or '-'

fast-shell: <https://github.com/EnSharper/fast-shell>
";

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
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let utf8 = locale::ctype_is_utf8();
    let cmd = match args::parse(std::env::args_os().skip(1), posixly_correct, utf8) {
        Ok(cmd) => cmd,
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
    };
    let mut out = match fsh_common::stdout_file() {
        Ok(file) => Out::new(PROG, file),
        Err(e) => {
            fsh_common::report_error(PROG, format!("standard output: {}", io_error_message(&e)));
            return 1;
        }
    };
    let ok = match cmd {
        Command::Help => {
            let _ = out.write(HELP.as_bytes());
            true
        }
        Command::Version => {
            let _ = out.write(fsh_common::version_text(PROG).as_bytes());
            true
        }
        Command::Fatal(msg) => {
            fsh_common::report_error(PROG, msg);
            false
        }
        Command::Run(opts) => {
            let (o, ok) = run(opts, out, utf8);
            out = o;
            ok
        }
    };
    // GNU の close_stdout と同じく、終了時に書き込みエラーを報告する
    match out.flush() {
        Ok(()) if ok => 0,
        Ok(()) => 1,
        // 読み手が先に終了した場合は静かに終了する
        Err(e) if fsh_common::is_broken_pipe(&e) => i32::from(!ok),
        Err(e) => {
            fsh_common::report_write_error(PROG, &e);
            1
        }
    }
}

/// オペランドを処理して分割する。標準出力と、成功したかを返す。
fn run(opts: Options, mut out: Out, utf8: bool) -> (Out, bool) {
    let operands: Vec<Vec<u8>> = opts
        .operands
        .iter()
        .map(|s| osstr::to_bytes(s).into_owned())
        .collect();
    if operands.len() < 2 {
        let msg = match operands.last() {
            None => "missing operand".to_owned(),
            Some(last) => format!("missing operand after {}", locale_quote_bytes(last, utf8)),
        };
        fsh_common::getopt::report_usage_error(PROG, &fsh_common::getopt::UsageError(msg));
        return (out, false);
    }
    let suffix = match &opts.suffix {
        Some(fmt) => match Suffix::parse(fmt) {
            Ok(s) => s,
            Err(msg) => {
                fsh_common::report_error(PROG, msg);
                return (out, false);
            }
        },
        None => Suffix::digits(opts.digits),
    };
    let name = &opts.operands[0];
    let file = match fsh_common::open_input(name) {
        Ok(f) => f,
        Err(e) => {
            fsh_common::report_error(
                PROG,
                format!(
                    "cannot open {} for reading: {}",
                    shell_quote(&operands[0], Style::Always, utf8),
                    io_error_message(&e)
                ),
            );
            return (out, false);
        }
    };
    let controls = match parse_patterns(&operands[1..], utf8, &mut out) {
        Ok(c) => c,
        Err(()) => return (out, false),
    };
    let naming = Naming {
        prefix: opts.prefix.clone(),
        suffix,
    };
    let mut sp = Splitter::new(Input::new(file), controls, naming, out, utf8);
    sp.keep_files = opts.keep_files;
    sp.quiet = opts.quiet;
    sp.elide_empty = opts.elide_empty;
    sp.suppress_matched = opts.suppress_matched;
    let result = sp.run();
    if result.is_err() {
        // GNU は、途中で終了するときは入力を閉じない
        fsh_common::closeout::ignore_stdin();
    }
    let ok = match result {
        Ok(()) | Err(Exit::Success) => true,
        Err(Exit::Die) => false,
        Err(Exit::Fatal) => {
            sp.cleanup();
            false
        }
    };
    (sp.stdout, ok)
}

/// パターンを解析する (GNU の `parse_patterns`)。エラーならメッセージを表示して `Err`。
fn parse_patterns(args: &[Vec<u8>], utf8: bool, out: &mut Out) -> Result<Vec<Control>, ()> {
    let fail = |msg: String| {
        fsh_common::report_error(PROG, msg);
        Err(())
    };
    let mut controls = Vec::new();
    let mut last_val: u64 = 0;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let mut c = Control {
            offset: 0,
            lines_required: 0,
            repeat: 0,
            repeat_forever: false,
            ignore: false,
            regex: None,
            arg: arg.clone(),
        };
        if let Some(&delim @ (b'/' | b'%')) = arg.first() {
            let Some(close) = arg[1..].iter().rposition(|&b| b == delim) else {
                let mut msg = arg.clone();
                msg.extend_from_slice(
                    format!(": closing delimiter '{}' missing", char::from(delim)).as_bytes(),
                );
                fsh_common::report_error_bytes(PROG, &msg);
                return Err(());
            };
            let close = close + 1;
            c.ignore = delim == b'%';
            match Regex::new(&arg[1..close], Syntax::POSIX_BASIC_LENIENT, utf8) {
                Ok(re) => c.regex = Some(re),
                Err(e) => {
                    out.report_error(format!(
                        "{}: invalid regular expression: {e}",
                        locale_quote_bytes(arg, utf8)
                    ));
                    return Err(());
                }
            }
            let rest = &arg[close + 1..];
            if !rest.is_empty() {
                // xstrtoimax (num, nullptr, 10, &p->offset, "") != LONGINT_OK
                let r = xstrtoimax(rest, Some(""));
                if r.status != Status::Ok {
                    return fail(format!(
                        "{}: integer expected after delimiter",
                        locale_quote_bytes(arg, utf8)
                    ));
                }
                c.offset = r.value;
            }
        } else {
            let r = xstrtoumax(arg, Some(""));
            if r.status != Status::Ok || r.value > i64::MAX as u64 {
                return fail(format!(
                    "{}: invalid pattern",
                    locale_quote_bytes(arg, utf8)
                ));
            }
            let val = r.value;
            if val == 0 {
                let mut msg = arg.clone();
                msg.extend_from_slice(b": line number must be greater than zero");
                fsh_common::report_error_bytes(PROG, &msg);
                return Err(());
            }
            if val < last_val {
                return fail(format!(
                    "line number {} is smaller than preceding line number, {last_val}",
                    locale_quote_bytes(arg, utf8)
                ));
            }
            if val == last_val {
                fsh_common::report_error(
                    PROG,
                    format!(
                        "warning: line number {} is the same as preceding line number",
                        locale_quote_bytes(arg, utf8)
                    ),
                );
            }
            last_val = val;
            c.lines_required = val;
        }
        if let Some(next) = args.get(i + 1).filter(|a| a.first() == Some(&b'{')) {
            i += 1;
            parse_repeat_count(next, &mut c, utf8)?;
        }
        controls.push(c);
        i += 1;
    }
    Ok(controls)
}

/// `{N}` / `{*}` を解析する (GNU の `parse_repeat_count`)。
fn parse_repeat_count(arg: &[u8], c: &mut Control, utf8: bool) -> Result<(), ()> {
    if arg.last() != Some(&b'}') || arg.len() < 2 {
        fsh_common::report_error(
            PROG,
            format!(
                "{}: '}}' is required in repeat count",
                locale_quote_bytes(arg, utf8)
            ),
        );
        return Err(());
    }
    let inner = &arg[1..arg.len() - 1];
    if inner == b"*" {
        c.repeat_forever = true;
        return Ok(());
    }
    let r = xstrtoumax(inner, Some(""));
    if r.status != Status::Ok || r.value > i64::MAX as u64 {
        // GNU は末尾の `}` を消した引数を引用し、その後に `}` を付ける
        fsh_common::report_error(
            PROG,
            format!(
                "{}}}: integer required between '{{' and '}}'",
                locale_quote_bytes(&arg[..arg.len() - 1], utf8)
            ),
        );
        return Err(());
    }
    c.repeat = r.value;
    Ok(())
}
