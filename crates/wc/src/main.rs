//! `wc`: 行数・単語数・文字数・バイト数・最大表示幅を数える (GNU coreutils 互換)。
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
mod classify;
mod count;
#[cfg(target_arch = "x86_64")]
mod utf8block;

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, BufRead, BufReader, BufWriter, IsTerminal, Read, Write};

use args::{Command, Options, TotalMode};
use count::{Config, Counts};
use fsh_common::osstr;
use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::{io_error_message, is_broken_pipe, locale, InFile, IN_BUF_SIZE, OUT_BUF_SIZE};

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
    let cmd = match args::parse(std::env::args_os().skip(1), posixly_correct, utf8) {
        Ok(cmd) => cmd,
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
    };
    let result = match cmd {
        Command::Help => write_stdout(HELP.as_bytes()).map(|()| true),
        Command::Version => write_stdout(fsh_common::version_text(PROG).as_bytes()).map(|()| true),
        Command::Run(opts) => run(opts, utf8, posixly_correct),
    };
    match result {
        Ok(true) => 0,
        Ok(false) => 1,
        // `wc ... | head` のように読み手が先に終了した場合は静かに終了する
        Err(e) if is_broken_pipe(&e) => 0,
        // GNU (close_stream) と同じく原因は表示しない (起動時に標準出力が閉じていた場合を除く)
        Err(_) => {
            fsh_common::report_close_stdout_write_error(PROG);
            1
        }
    }
}

fn write_stdout(data: &[u8]) -> io::Result<()> {
    fsh_common::write_stdout(data)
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

/// 入力の列。`--files0-from` の一覧が通常ファイル以外 (パイプ等) なら、
/// GNU と同様に名前を 1 つ読むたびに処理する (一覧全体を待たない)。
enum Inputs {
    List(std::vec::IntoIter<Input>),
    Stream(Files0Stream),
}

impl Inputs {
    /// 次の入力。`Err` は一覧の読み込みエラー (メッセージ)。
    fn next(&mut self) -> Option<Result<Input, String>> {
        match self {
            Inputs::List(it) => it.next().map(Ok),
            Inputs::Stream(stream) => stream.next(),
        }
    }
}

/// パイプ等から逐次読む `--files0-from` の一覧。
struct Files0Stream {
    reader: BufReader<InFile>,
    from_stdin: bool,
    /// エラーメッセージ用の一覧の名前
    list_shown: String,
    /// 読んだ名前の数 (エラーメッセージの位置表示用)
    index: usize,
    done: bool,
    token: Vec<u8>,
}

impl Files0Stream {
    fn next(&mut self) -> Option<Result<Input, String>> {
        if self.done {
            return None;
        }
        self.token.clear();
        match self.reader.read_until(0, &mut self.token) {
            Ok(0) => {
                self.done = true;
                None
            }
            Ok(_) => {
                if self.token.last() == Some(&0) {
                    self.token.pop();
                } else {
                    // NUL で終わらない最後の名前
                    self.done = true;
                }
                self.index += 1;
                Some(Ok(list_entry(
                    &self.token,
                    self.index,
                    &self.list_shown,
                    self.from_stdin,
                )))
            }
            Err(e) => {
                self.done = true;
                Some(Err(format!(
                    "{}: read error: {}",
                    self.list_shown,
                    io_error_message(&e)
                )))
            }
        }
    }
}

/// `--files0-from` の一覧の 1 要素 (`index` は 1 始まり) を入力に変換する。
fn list_entry(name: &[u8], index: usize, list_shown: &str, from_stdin: bool) -> Input {
    if name.is_empty() {
        Input::ZeroLengthName(Some(format!("{list_shown}:{index}")))
    } else if from_stdin && name == b"-" {
        Input::StdinInList
    } else {
        Input::Named(osstr::from_bytes(name))
    }
}

/// コマンド本体。全入力を正常に処理できたら `Ok(true)`。
/// `Err` は標準出力への書き込みエラー。
fn run(opts: Options, utf8: bool, posixly_correct: bool) -> io::Result<bool> {
    let mut ok = true;
    let mut inputs = match &opts.files0_from {
        Some(list) => match open_files0(list, utf8) {
            Ok(inputs) => inputs,
            Err(msg) => {
                fsh_common::report_error(PROG, msg);
                return Ok(false);
            }
        },
        None if opts.files.is_empty() => Inputs::List(vec![Input::StdinUnnamed].into_iter()),
        None => Inputs::List(
            opts.files
                .iter()
                .cloned()
                .map(named_input)
                .collect::<Vec<_>>()
                .into_iter(),
        ),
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
    // 一覧を逐次読む場合は入力の数が事前に分からないので桁揃えしない (GNU と同じ)
    let width = match &inputs {
        _ if opts.total == TotalMode::Only => 1,
        Inputs::Stream(_) => 1,
        Inputs::List(list) if list.len() == 1 && num_counts == 1 => 1,
        Inputs::List(list) => number_width(list.as_slice()),
    };

    // `io::stdout()` は書き込みの EBADF を握りつぶすため使わない
    let stdout = fsh_common::stdout_file()?;
    // 端末への出力 (GNU の行バッファリングに相当) と、一覧を逐次読む場合は
    // 1 行ごとに書き出す。後者は一覧を待つ間に結果が溜まったままにならないように。
    let flush_each = stdout.is_terminal() || matches!(inputs, Inputs::Stream(_));
    let mut out = BufWriter::with_capacity(OUT_BUF_SIZE, stdout);
    let mut buf = vec![0u8; IN_BUF_SIZE];
    let mut total = Counts::default();
    let mut num_inputs = 0usize;
    let print_each = opts.total != TotalMode::Only;

    // エラーを出す前に標準出力を書き出し、出力の順序を保つ
    let report = |out: &mut BufWriter<_>, msg: String| -> io::Result<()> {
        flush_midway(out)?;
        fsh_common::report_error(PROG, msg);
        Ok(())
    };

    while let Some(input) = inputs.next() {
        let input = match input {
            Ok(input) => input,
            Err(msg) => {
                report(&mut out, msg)?;
                ok = false;
                break;
            }
        };
        num_inputs += 1;
        let (name, file) = match &input {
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
            Input::Named(name) => (Some(name), InFile::open(name)),
        };
        // 名前の無い標準入力は GNU と同じく 'standard input' と表示する
        let shown = || name.map_or_else(|| "'standard input'".to_owned(), |n| quote_name(n, utf8));
        let mut file = match file {
            Ok(f) => f,
            // Windows ではディレクトリを開くとアクセス拒否になる。Unix と同じく
            // 「Is a directory」のエラーと 0 のカウントを出力する。
            // (Unix で権限の無いディレクトリは GNU と同じく Permission denied のみ)
            Err(e)
                if cfg!(windows)
                    && e.kind() == io::ErrorKind::PermissionDenied
                    && name.is_some_and(|n| fs::metadata(n).is_ok_and(|m| m.is_dir())) =>
            {
                report(&mut out, format!("{}: Is a directory", shown()))?;
                ok = false;
                if print_each {
                    let name = name.map(OsString::as_os_str);
                    write_counts(&mut out, &Counts::default(), &cfg, width, name, utf8)?;
                    if flush_each {
                        flush_midway(&mut out)?;
                    }
                }
                continue;
            }
            Err(e) => {
                report(&mut out, format!("{}: {}", shown(), io_error_message(&e)))?;
                ok = false;
                continue;
            }
        };
        let (counts, err) = count::count(&mut file, &cfg, &mut buf);
        if let Some(e) = err {
            report(&mut out, format!("{}: {}", shown(), io_error_message(&e)))?;
            ok = false;
        }
        if print_each {
            let name = name.map(OsString::as_os_str);
            write_counts(&mut out, &counts, &cfg, width, name, utf8)?;
            if flush_each {
                flush_midway(&mut out)?;
            }
        }
        total.add(&counts);
    }

    let print_total = match opts.total {
        TotalMode::Auto => num_inputs > 1,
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

/// 処理の途中で標準出力を書き出す。
///
/// EPIPE (読み手が終了) なら `Err` を返して静かに終了させる。それ以外の書き込みエラーは
/// 無視して処理を続け、後続のエラーメッセージも表示する。書けなかったデータは
/// `BufWriter` に残るので、最後の flush で改めて "write error" として報告される (GNU と同じ)。
///
/// ただし残ったデータがバッファ (`OUT_BUF_SIZE`) を超えると、次の書き込み自体が
/// エラーになって処理が打ち切られる (残りの入力は処理しない)。GNU は最後まで処理を
/// 続けるが、書き込めない状態で大量の入力を処理するまれな場合だけの差であり、
/// 終了コード (1) と "write error" の表示は同じ。
fn flush_midway<W: Write>(out: &mut W) -> io::Result<()> {
    match out.flush() {
        Err(e) if is_broken_pipe(&e) => Err(e),
        _ => Ok(()),
    }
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

/// `--files0-from` の一覧を開く。
///
/// 通常ファイルなら全体を読んで名前の一覧にする (桁揃えの計算に全ファイルが必要)。
/// それ以外 (パイプ等) は逐次読む。
fn open_files0(list: &OsStr, utf8: bool) -> Result<Inputs, String> {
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
        InFile::open(list).map_err(cannot_open)?
    };
    let list_shown = quote_name(list, utf8);
    let meta = fsh_common::regular_file_metadata(&file);
    // GNU が一覧を閉じて確かめるのは、全体を先に読む大きさの通常ファイルだけ
    if from_stdin && !matches!(&meta, Ok(Some(m)) if m.len() <= 10 * 1024 * 1024) {
        fsh_common::closeout::ignore_stdin();
    }
    if !matches!(meta, Ok(Some(_))) {
        return Ok(Inputs::Stream(Files0Stream {
            reader: BufReader::new(file),
            from_stdin,
            list_shown,
            index: 0,
            done: false,
            token: Vec::new(),
        }));
    }

    let mut data = Vec::new();
    file.read_to_end(&mut data)
        .map_err(|e| format!("{list_shown}: read error: {}", io_error_message(&e)))?;
    let mut names: Vec<&[u8]> = data.split(|&b| b == 0).collect();
    // 末尾の NUL の後ろの空要素は名前ではない
    if names.last().is_some_and(|n| n.is_empty()) {
        names.pop();
    }
    let inputs: Vec<Input> = names
        .into_iter()
        .enumerate()
        .map(|(i, name)| list_entry(name, i + 1, &list_shown, from_stdin))
        .collect();
    Ok(Inputs::List(inputs.into_iter()))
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
    // 起動時に閉じていた標準入力は、GNU と同じく fstat の失敗として扱う
    // (埋めた `/dev/null` を文字デバイスとして数えない)
    if let Some(e) = fsh_common::stdfds::closed_error(0) {
        return Err(e);
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// flush で常に指定のエラーを返す書き込み先。
    struct FailingWriter(io::ErrorKind);

    impl Write for FailingWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::from(self.0))
        }
    }

    #[test]
    fn flush_midway_stops_only_on_broken_pipe() {
        let err = flush_midway(&mut FailingWriter(io::ErrorKind::BrokenPipe)).unwrap_err();
        assert!(is_broken_pipe(&err));
        assert!(flush_midway(&mut FailingWriter(io::ErrorKind::Other)).is_ok());
    }
}
