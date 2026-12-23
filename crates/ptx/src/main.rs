//! `ptx`: 入力の語の順列索引 (KWIC 索引) を出力する (GNU coreutils 互換)。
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
mod ptx;

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read};

use args::{Format, Options, Outcome};
use fsh_common::getopt::{report_usage_error, UsageError};
use fsh_common::out::Out;
use fsh_common::quote::{locale_quote_bytes, shell_quote_os, Style};
use fsh_common::regex::{Regex, Syntax};
use fsh_common::OutFile;
use fsh_common::{io_error_message, locale, osstr};
use ptx::{Config, FindError, OutputError, Ptx, WordMatcher, WordTable};

const PROG: &str = "ptx";

const HELP: &str = "\
Usage: ptx [OPTION]... [INPUT]...   (without -G)
  or:  ptx -G [OPTION]... [INPUT [OUTPUT]]
Output a permuted index, including context, of the words in the input files.

With no FILE, or when FILE is -, read standard input.

Mandatory arguments to long options are mandatory for short options too.
  -A, --auto-reference           output automatically generated references
  -G, --traditional              behave more like System V 'ptx'
  -F, --flag-truncation=STRING   use STRING for flagging line truncations.
                                 The default is '/'
  -M, --macro-name=STRING        macro name to use instead of 'xx'
  -O, --format=roff              generate output as roff directives
  -R, --right-side-refs          put references at right, not counted in -w
  -S, --sentence-regexp=REGEXP   for end of lines or end of sentences
  -T, --format=tex               generate output as TeX directives
  -W, --word-regexp=REGEXP       use REGEXP to match each keyword
  -b, --break-file=FILE          word break characters in this FILE
  -f, --ignore-case              fold lower case to upper case for sorting
  -g, --gap-size=NUMBER          gap size in columns between output fields
  -i, --ignore-file=FILE         read ignore word list from FILE
  -o, --only-file=FILE           read only word list from this FILE
  -r, --references               first field of each line is a reference
  -t, --typeset-mode               - not implemented -
  -w, --width=NUMBER             output width in columns, reference excluded
      --help        display this help and exit
      --version     output version information and exit

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// GNU 拡張モードの既定の文の区切り (GNU emacs の文末と同じ)。
const SENTENCE_REGEX: &[u8] = b"[.?!][]\"')}]*\\($\\|\t\\|  \\)[ \t\n]*";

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
    let utf8 = locale::ctype_is_utf8();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    match args::parse(std::env::args_os().skip(1), posixly_correct, utf8) {
        Outcome::Run(opts) => run(*opts, utf8),
        Outcome::Usage(e) => {
            report_usage_error(PROG, &e);
            1
        }
        Outcome::Fatal(msg) => fail(msg),
        Outcome::Help => finish_simple(fsh_common::write_stdout(HELP.as_bytes())),
        Outcome::Version => finish_simple(fsh_common::write_stdout(
            fsh_common::version_text(PROG).as_bytes(),
        )),
    }
}

fn finish_simple(r: io::Result<()>) -> i32 {
    match r {
        Ok(()) => 0,
        Err(e) => write_failure(&e),
    }
}

/// `ptx: MSG` を出して終了コード 1 にする。
fn fail(msg: impl std::fmt::Display) -> i32 {
    fsh_common::report_error(PROG, msg);
    1
}

/// 書き込みエラーの終了処理 (GNU の `close_stdout`)。
fn write_failure(e: &io::Error) -> i32 {
    if fsh_common::report_write_failure(PROG, e) {
        1
    } else {
        0
    }
}

/// `ptx: FILE: MSG` を出して終了コード 1 にする (GNU の `error (EXIT_FAILURE, errno, "%s", quotef (name))`)。
fn file_failure(name: &OsStr, e: &io::Error, utf8: bool) -> i32 {
    fail(format!(
        "{}: {}",
        shell_quote_os(name, Style::IfNeeded, utf8),
        io_error_message(e)
    ))
}

/// ファイル (`None` は標準入力) の内容をすべて読む (gnulib の `read_file`・`fread_file`)。
///
/// メモリを確保できなければ、GNU (`ENOMEM`) と同じ `Cannot allocate memory` のエラーにする。
fn read_input(name: Option<&OsStr>) -> io::Result<Vec<u8>> {
    let mut file = match name {
        None => fsh_common::stdin_file()?,
        Some(name) => match fsh_common::open_input(name)? {
            Some(f) => f,
            None => return Err(fsh_common::is_a_directory()),
        },
    };
    let mut data = Vec::new();
    if let Ok(Some(meta)) = fsh_common::regular_file_metadata(&file) {
        let size = usize::try_from(meta.len()).unwrap_or(usize::MAX);
        data.try_reserve(size.saturating_add(1))
            .map_err(|_| fsh_common::out_of_memory())?;
    }
    file.read_to_end(&mut data).map_err(|e| match e.kind() {
        io::ErrorKind::OutOfMemory => fsh_common::out_of_memory(),
        _ => e,
    })?;
    Ok(data)
}

/// 入力の名前: 空か `-` なら標準入力 (`None`)。
fn input_name(arg: &OsString) -> Option<&OsStr> {
    (!arg.is_empty() && arg != "-").then_some(arg.as_os_str())
}

/// GNU の `compile_regex`。
fn compile(pattern: &[u8], ignore_case: bool, utf8: bool) -> Result<Box<Regex>, String> {
    let r = if ignore_case {
        Regex::new_toupper(pattern, Syntax::EMACS, utf8)
    } else {
        Regex::new(pattern, Syntax::EMACS, utf8)
    };
    r.map(Box::new)
        .map_err(|e| format!("{e} (for regexp {})", locale_quote_bytes(pattern, utf8)))
}

/// 語の表のファイルを読む (空なら `None`)。
fn word_table(name: &OsString, fold: bool, utf8: bool) -> Result<Option<WordTable>, i32> {
    let data = read_input(input_name(name)).map_err(|e| file_failure(stdin_or(name), &e, utf8))?;
    let t = WordTable::new(&data, fold);
    Ok((!t.is_empty()).then_some(t))
}

/// エラーメッセージに出す名前 (標準入力は `-`)。
fn stdin_or(name: &OsString) -> &OsStr {
    input_name(name).unwrap_or(OsStr::new("-"))
}

/// コマンド本体 (GNU の `main` の後半)。
fn run(opts: Options, utf8: bool) -> i32 {
    // 入力ファイル。伝統モードでは 2 つ目のオペランドが出力ファイルになる
    let stdin_arg = [OsString::from("-")];
    let mut output: Option<OutFile> = None;
    let inputs: &[OsString] = if opts.operands.is_empty() {
        &stdin_arg
    } else if opts.gnu_extensions {
        &opts.operands
    } else {
        if let Some(name) = opts.operands.get(1) {
            match File::create(name) {
                Ok(f) => {
                    fsh_common::closeout::ignore_stdout();
                    output = Some(f.into());
                }
                Err(e) => return file_failure(name, &e, utf8),
            }
        }
        if let Some(extra) = opts.operands.get(2) {
            report_usage_error(
                PROG,
                &UsageError(format!(
                    "extra operand {}",
                    locale_quote_bytes(&osstr::to_bytes(extra), utf8)
                )),
            );
            return 1;
        }
        &opts.operands[..1]
    };

    let format = opts.format.unwrap_or(if opts.gnu_extensions {
        Format::Dumb
    } else {
        Format::Roff
    });

    // GNU の `initialize_regex`
    let context_pattern: Option<&[u8]> = match &opts.sentence_regex {
        Some(s) if s.is_empty() => None,
        Some(s) => Some(s),
        None if opts.gnu_extensions && !opts.input_reference => Some(SENTENCE_REGEX),
        None => Some(b"\n"),
    };
    let context_regex = match context_pattern {
        Some(p) => match compile(p, opts.ignore_case, utf8) {
            Ok(re) => Some(re),
            Err(msg) => return fail(msg),
        },
        None => None,
    };
    let mut word = match &opts.word_regex {
        Some(p) => match compile(p, opts.ignore_case, utf8) {
            Ok(re) => WordMatcher::Regex(re),
            Err(msg) => return fail(msg),
        },
        None => {
            let mut map = Box::new([false; 256]);
            for (c, m) in map.iter_mut().enumerate() {
                *m = if opts.gnu_extensions {
                    (c as u8).is_ascii_alphabetic()
                } else {
                    !matches!(c as u8, b' ' | b'\t' | b'\n')
                };
            }
            WordMatcher::Fastmap(map)
        }
    };

    // GNU の `digest_break_file`
    if let Some(name) = &opts.break_file {
        let data = match read_input(input_name(name)) {
            Ok(d) => d,
            Err(e) => return file_failure(stdin_or(name), &e, utf8),
        };
        if let WordMatcher::Fastmap(map) = &mut word {
            map.fill(true);
            for &c in &data {
                map[usize::from(c)] = false;
            }
            if !opts.gnu_extensions {
                for c in *b" \t\n" {
                    map[usize::from(c)] = false;
                }
            }
        }
    }
    let ignore = match opts
        .ignore_file
        .as_ref()
        .map(|n| word_table(n, opts.ignore_case, utf8))
    {
        Some(Err(code)) => return code,
        Some(Ok(t)) => t,
        None => None,
    };
    let only = match opts
        .only_file
        .as_ref()
        .map(|n| word_table(n, opts.ignore_case, utf8))
    {
        Some(Err(code)) => return code,
        Some(Ok(t)) => t,
        None => None,
    };

    let context_display = context_pattern.map(<[u8]>::to_vec).unwrap_or_default();
    let mut ptx = Ptx::new(Config {
        gnu_extensions: opts.gnu_extensions,
        auto_reference: opts.auto_reference,
        input_reference: opts.input_reference,
        right_reference: opts.right_reference,
        ignore_case: opts.ignore_case,
        line_width: opts.line_width,
        gap_size: opts.gap_size,
        truncation: opts.truncation,
        macro_name: opts.macro_name,
        format,
        context_regex,
        word,
        ignore,
        only,
    });

    for arg in inputs {
        let name = input_name(arg);
        let data = match read_input(name) {
            Ok(d) => d,
            Err(e) => return file_failure(stdin_or(arg), &e, utf8),
        };
        let display = name
            .map(|n| osstr::to_bytes(n).into_owned())
            .unwrap_or_default();
        match ptx.add_file(display, data) {
            Ok(()) => {}
            Err(FindError::Matcher) => return matcher_failure(),
            Err(FindError::ZeroLength) => {
                return fail(format!(
                    "error: regular expression has a match of length zero: {}",
                    locale_quote_bytes(&context_display, utf8)
                ))
            }
        }
    }

    let file = match output {
        Some(f) => f,
        None => match fsh_common::stdout_file() {
            Ok(f) => f,
            Err(e) => return write_failure(&e),
        },
    };
    let mut out = Out::new(PROG, file);
    let result = ptx.output(&mut out);
    match result {
        Ok(()) => finish_simple(out.close()),
        Err(OutputError::Io(e)) => write_failure(&e),
        Err(OutputError::Matcher) => {
            if let Err(e) = out.flush() {
                return write_failure(&e);
            }
            matcher_failure()
        }
    }
}

/// GNU の `matcher_error` (`errno` はメモリ不足の ENOMEM。文言は glibc のもの)。
fn matcher_failure() -> i32 {
    fail("error in regular expression matcher: Cannot allocate memory")
}

#[cfg(test)]
mod tests {
    #[test]
    fn help_has_no_trailing_whitespace() {
        for line in super::HELP.lines() {
            assert_eq!(line, line.trim_end());
        }
    }
}
