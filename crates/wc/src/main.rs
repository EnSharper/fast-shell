//! `wc`: 行数・単語数・文字数・バイト数・最大表示幅を数える (GNU coreutils 互換)。

mod args;
mod count;

use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::process::ExitCode;

use args::{Command, Options, TotalMode, UsageError};
use count::{Config, Counts};
use fsh_common::osstr;
use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::{io_error_message, is_broken_pipe, locale, IN_BUF_SIZE, OUT_BUF_SIZE};

const PROG: &str = "wc";

const HELP: &str = "\
Usage: wc [OPTION]... [FILE]...
  or:  wc [OPTION]... --files0-from=F
Print newline, word, and byte counts for each FILE, and a total line if
more than one FILE is specified.  A word is a non-zero-length sequence of
printable characters delimited by white space.

With no FILE, or when FILE is -, read standard input.

The options below may be used to select which counts are printed, always in
the following order: newline, word, character, byte, maximum line length.
  -c, --bytes            print the byte counts
  -m, --chars            print the character counts
  -l, --lines            print the newline counts
      --files0-from=F    read input from the files specified by
                           NUL-terminated names in file F;
                           If F is - then read names from standard input
  -L, --max-line-length  print the maximum display width
  -w, --words            print the word counts
      --total=WHEN       when to print a line with total counts;
                           WHEN can be: auto, always, only, never
      --help        display this help and exit
      --version     output version information and exit

fast-shell: <https://github.com/EnSharper/fast-shell>
";

fn main() -> ExitCode {
    let utf8 = locale::ctype_is_utf8();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let cmd = match args::parse(std::env::args_os().skip(1), posixly_correct, utf8) {
        Ok(cmd) => cmd,
        Err(UsageError(msg)) => {
            fsh_common::report_error(PROG, msg);
            eprintln!("Try '{PROG} --help' for more information.");
            return ExitCode::FAILURE;
        }
    };
    let result = match cmd {
        Command::Help => write_stdout(HELP.as_bytes()).map(|()| true),
        Command::Version => {
            write_stdout(format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).as_bytes())
                .map(|()| true)
        }
        Command::Run(opts) => run(opts, utf8, posixly_correct),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        // `wc ... | head` のように読み手が先に終了した場合は静かに終了する
        Err(e) if is_broken_pipe(&e) => ExitCode::SUCCESS,
        Err(e) => {
            fsh_common::report_error(PROG, format_args!("write error: {}", io_error_message(&e)));
            ExitCode::FAILURE
        }
    }
}

fn write_stdout(data: &[u8]) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(data)?;
    out.flush()
}

/// 処理対象の 1 入力。
enum Input {
    /// オプション無しで読む標準入力 (名前を表示しない)。
    StdinUnnamed,
    /// ファイル名 (`-` は標準入力)。
    Named(OsString),
    /// `--files0-from` で長さ 0 の名前が指定された (`F:N:` の位置情報付き)。
    ZeroLengthName(Option<String>),
    /// `--files0-from=-` の中で `-` が指定された。
    StdinInList,
}

/// コマンド本体。全入力を正常に処理できたら `Ok(true)`。
/// `Err` は標準出力への書き込みエラー。
fn run(opts: Options, utf8: bool, posixly_correct: bool) -> io::Result<bool> {
    let mut ok = true;
    let (inputs, list_is_streamed) = match &opts.files0_from {
        Some(list) => match read_files0(list, utf8) {
            Ok(r) => r,
            Err(msg) => {
                fsh_common::report_error(PROG, msg);
                return Ok(false);
            }
        },
        None if opts.files.is_empty() => (vec![Input::StdinUnnamed], false),
        None => (opts.files.iter().cloned().map(named_input).collect(), false),
    };

    let cfg = Config {
        lines: opts.lines,
        words: opts.words,
        chars: opts.chars,
        bytes: opts.bytes,
        max_line_length: opts.max_line_length,
        utf8,
        posixly_correct,
    };
    let num_counts = [
        cfg.lines,
        cfg.words,
        cfg.chars,
        cfg.bytes,
        cfg.max_line_length,
    ]
    .iter()
    .filter(|&&b| b)
    .count();
    let width = if opts.total == TotalMode::Only
        || list_is_streamed
        || (inputs.len() == 1 && num_counts == 1)
    {
        1
    } else {
        number_width(&inputs)
    };

    let stdout = io::stdout();
    let mut out = BufWriter::with_capacity(OUT_BUF_SIZE, stdout.lock());
    let mut buf = vec![0u8; IN_BUF_SIZE];
    let mut total = Counts::default();
    let print_each = opts.total != TotalMode::Only;

    // エラーを出す前に標準出力を書き出し、出力の順序を保つ
    let report = |out: &mut BufWriter<_>, msg: String| -> io::Result<()> {
        out.flush()?;
        fsh_common::report_error(PROG, msg);
        Ok(())
    };

    for input in &inputs {
        let (name, file) = match input {
            Input::ZeroLengthName(pos) => {
                let msg = match pos {
                    Some(pos) => format!("{pos}: invalid zero-length file name"),
                    None => "invalid zero-length file name".to_owned(),
                };
                report(&mut out, msg)?;
                ok = false;
                continue;
            }
            Input::StdinInList => {
                report(
                    &mut out,
                    "when reading file names from stdin, no file name of '-' allowed".to_owned(),
                )?;
                ok = false;
                continue;
            }
            Input::StdinUnnamed => (None, fsh_common::stdin_file()),
            Input::Named(name) if name == "-" => (Some(name), fsh_common::stdin_file()),
            Input::Named(name) => (Some(name), File::open(name)),
        };
        let mut file = match file {
            Ok(f) => f,
            Err(e) => {
                let shown = name.map_or_else(|| "-".to_owned(), |n| quote_name(n, utf8));
                report(&mut out, format!("{shown}: {}", io_error_message(&e)))?;
                ok = false;
                continue;
            }
        };
        let (counts, err) = count::count(&mut file, &cfg, &mut buf);
        if let Some(e) = err {
            let shown = name.map_or_else(|| "-".to_owned(), |n| quote_name(n, utf8));
            report(&mut out, format!("{shown}: {}", io_error_message(&e)))?;
            ok = false;
        }
        if print_each {
            write_counts(
                &mut out,
                &counts,
                &cfg,
                width,
                name.map(OsString::as_os_str),
                utf8,
            )?;
        }
        total.add(&counts);
    }

    let print_total = match opts.total {
        TotalMode::Auto => inputs.len() > 1,
        TotalMode::Always | TotalMode::Only => true,
        TotalMode::Never => false,
    };
    if print_total {
        let label = (opts.total != TotalMode::Only).then(|| OsStr::new("total"));
        write_counts(&mut out, &total, &cfg, width, label, utf8)?;
    }
    out.flush()?;
    Ok(ok)
}

fn named_input(name: OsString) -> Input {
    if name.is_empty() {
        Input::ZeroLengthName(None)
    } else {
        Input::Named(name)
    }
}

/// エラーメッセージ用にファイル名をクォートする。
fn quote_name(name: &OsStr, utf8: bool) -> String {
    shell_quote_os(name, Style::IfNeeded, utf8)
}

/// `--files0-from` の一覧を読む。戻り値の真偽値は、一覧が通常ファイル以外
/// (パイプ等) から読まれたかどうか (GNU はこの場合に桁揃えを行わない)。
fn read_files0(list: &OsStr, utf8: bool) -> Result<(Vec<Input>, bool), String> {
    let from_stdin = list == "-";
    let cannot_open = |e: io::Error| {
        format!(
            "cannot open {} for reading: {}",
            shell_quote_os(list, Style::Always, utf8),
            io_error_message(&e)
        )
    };
    let mut file = if from_stdin {
        fsh_common::stdin_file().map_err(cannot_open)?
    } else {
        File::open(list).map_err(cannot_open)?
    };
    let is_regular = matches!(fsh_common::regular_file_metadata(&file), Ok(Some(_)));
    let mut data = Vec::new();
    file.read_to_end(&mut data).map_err(|e| {
        format!(
            "{}: read error: {}",
            shell_quote_os(list, Style::IfNeeded, utf8),
            io_error_message(&e)
        )
    })?;

    let list_shown = quote_name(list, utf8);
    let mut names: Vec<&[u8]> = data.split(|&b| b == 0).collect();
    // 末尾の NUL の後ろの空要素は名前ではない
    if names.last().is_some_and(|n| n.is_empty()) {
        names.pop();
    }
    let inputs = names
        .into_iter()
        .enumerate()
        .map(|(i, name)| {
            if name.is_empty() {
                Input::ZeroLengthName(Some(format!("{list_shown}:{}", i + 1)))
            } else if from_stdin && name == b"-" {
                Input::StdinInList
            } else {
                Input::Named(osstr::from_bytes(name))
            }
        })
        .collect();
    Ok((inputs, !is_regular))
}

/// 数値の表示桁数を求める (GNU と同じ規則)。
///
/// 通常ファイルのサイズの合計の桁数を使い、通常ファイル以外 (標準入力のパイプ等)
/// が含まれる場合は最低 7 桁にする。
fn number_width(inputs: &[Input]) -> usize {
    let mut regular_total = 0u64;
    let mut min_width = 1;
    for input in inputs {
        // Ok(Some(サイズ)): 通常ファイル、Ok(None): それ以外、Err: stat 失敗 (無視する)
        let regular_len = match input {
            Input::StdinUnnamed => stdin_regular_len(),
            Input::Named(name) if name == "-" => stdin_regular_len(),
            Input::Named(name) => fs::metadata(name).map(|m| m.is_file().then_some(m.len())),
            Input::ZeroLengthName(_) | Input::StdinInList => continue,
        };
        match regular_len {
            Ok(Some(len)) => regular_total = regular_total.saturating_add(len),
            Ok(None) => min_width = 7,
            Err(_) => {}
        }
    }
    let mut width = 1;
    while regular_total >= 10 {
        regular_total /= 10;
        width += 1;
    }
    width.max(min_width)
}

/// 標準入力が通常ファイルならそのサイズを返す。
fn stdin_regular_len() -> io::Result<Option<u64>> {
    let file = fsh_common::stdin_file()?;
    Ok(fsh_common::regular_file_metadata(&file)?.map(|m| m.len()))
}

/// 1 行分のカウントを出力する。
fn write_counts<W: Write>(
    out: &mut W,
    c: &Counts,
    cfg: &Config,
    width: usize,
    name: Option<&OsStr>,
    utf8: bool,
) -> io::Result<()> {
    let values = [
        (cfg.lines, c.lines),
        (cfg.words, c.words),
        (cfg.chars, c.chars),
        (cfg.bytes, c.bytes),
        (cfg.max_line_length, c.max_line_length),
    ];
    let mut first = true;
    for (_, v) in values.iter().filter(|(enabled, _)| *enabled) {
        if !first {
            out.write_all(b" ")?;
        }
        first = false;
        write!(out, "{v:>width$}")?;
    }
    if let Some(name) = name {
        out.write_all(b" ")?;
        let bytes = osstr::to_bytes(name);
        // 改行を含む名前は 1 行に収まるようクォートする (GNU と同じ)
        if bytes.contains(&b'\n') {
            out.write_all(quote_name(name, utf8).as_bytes())?;
        } else {
            out.write_all(&bytes)?;
        }
    }
    out.write_all(b"\n")
}
