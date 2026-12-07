//! `dircolors`: `LS_COLORS` 環境変数を設定するコマンドを出力する (GNU coreutils 互換)。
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
mod db;
mod fnmatch;
mod parse;

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read, Write};

use args::{Command, Mode, Syntax};
use fsh_common::quote::{shell_quote, Style};
use fsh_common::{io_error_message, is_broken_pipe, locale, osstr, stdfds};

pub(crate) const PROG: &str = "dircolors";

const HELP: &str = "\
Usage: dircolors [OPTION]... [FILE]
Output commands to set the LS_COLORS environment variable.

Determine format of output:
  -b, --sh, --bourne-shell    output Bourne shell code to set LS_COLORS
  -c, --csh, --c-shell        output C shell code to set LS_COLORS
  -p, --print-database        output defaults
      --print-ls-colors       output fully escaped colors for display
      --help        display this help and exit
      --version     output version information and exit

If FILE is specified, read it to determine which colors to use for which
file types and extensions.  Otherwise, a precompiled database is used.
For details on the format of these files, run 'dircolors --print-database'.

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// C の `main`。標準の起動処理を経ずに呼ばれる。
#[cfg(not(test))]
#[no_mangle]
pub extern "C" fn main(
    _argc: std::ffi::c_int,
    _argv: *const *const std::ffi::c_char,
) -> std::ffi::c_int {
    run()
}

/// コマンド本体。終了コードを返す。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn run() -> i32 {
    // 他のコマンドと同じく SIGPIPE を無視し、読み手が終了したら EPIPE で静かに終了する
    fsh_common::signal::ignore_sigpipe();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let utf8 = locale::ctype_is_utf8();
    let opts = match args::parse(std::env::args_os().skip(1), posixly_correct, utf8) {
        Ok(Command::Run(opts)) => opts,
        Ok(Command::Help) => return write_output(HELP.as_bytes()),
        Ok(Command::Version) => {
            let version = format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION"));
            return write_output(version.as_bytes());
        }
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
    };

    let (syntax, print_ls_colors) = match opts.mode {
        Mode::PrintDatabase => return write_output(db::DATABASE),
        Mode::LsColors => (None, true),
        Mode::Shell(Some(syntax)) => (Some(syntax), false),
        Mode::Shell(None) => match guess_shell_syntax() {
            Some(syntax) => (Some(syntax), false),
            None => {
                fsh_common::report_error(
                    PROG,
                    "no SHELL environment variable, and no shell type option given",
                );
                return 1;
            }
        },
    };

    let term = std::env::var_os("TERM").filter(|t| !t.is_empty());
    let term = term.as_deref().map_or(b"none".into(), osstr::to_bytes);
    let colorterm = std::env::var_os("COLORTERM").unwrap_or_default();
    let colorterm = osstr::to_bytes(&colorterm);
    let env = parse::Env {
        term: &term,
        colorterm: &colorterm,
        utf8,
        posix: posixly_correct,
        print_ls_colors,
    };

    let (ok, body) = match &opts.file {
        None => {
            let mut parser = parse::Parser::new(env, "<internal>");
            for line in db::DATABASE.split(|&c| c == b'\n') {
                if !line.is_empty() {
                    parser.line(line);
                }
            }
            (parser.ok(), parser.output())
        }
        Some(name) => {
            let display = shell_quote(&osstr::to_bytes(name), Style::IfNeeded, utf8);
            let mut parser = parse::Parser::new(env, &display);
            parse_file(name, &display, &mut parser);
            (parser.ok(), parser.output())
        }
    };
    if !ok {
        return 1;
    }

    let mut out = Vec::with_capacity(body.len() + 40);
    match syntax {
        _ if print_ls_colors => {}
        Some(Syntax::Bourne) => out.extend_from_slice(b"LS_COLORS='"),
        _ => out.extend_from_slice(b"setenv LS_COLORS '"),
    }
    out.extend_from_slice(&body);
    match syntax {
        _ if print_ls_colors => {}
        Some(Syntax::Bourne) => out.extend_from_slice(b"';\nexport LS_COLORS\n"),
        _ => out.extend_from_slice(b"'\n"),
    }
    write_output(&out)
}

/// `SHELL` の最後の要素が `csh`・`tcsh` なら C shell、それ以外なら Bourne shell。
/// `SHELL` が未設定か空なら `None`。
fn guess_shell_syntax() -> Option<Syntax> {
    let shell = std::env::var_os("SHELL").filter(|s| !s.is_empty())?;
    let shell = osstr::to_bytes(&shell);
    match last_component(&shell) {
        b"csh" | b"tcsh" => Some(Syntax::C),
        _ => Some(Syntax::Bourne),
    }
}

/// gnulib の `last_component` (末尾の区切りは残る。`/bin/csh/` は `csh/`)。
fn last_component(name: &[u8]) -> &[u8] {
    let is_slash = |c: u8| c == b'/' || (cfg!(windows) && c == b'\\');
    let mut base = 0;
    // Windows のドライブ名 (`C:`) は飛ばす
    if cfg!(windows) && name.len() >= 2 && name[1] == b':' && name[0].is_ascii_alphabetic() {
        base = 2;
    }
    while base < name.len() && is_slash(name[base]) {
        base += 1;
    }
    let mut last_was_slash = false;
    for (i, &c) in name.iter().enumerate().skip(base) {
        if is_slash(c) {
            last_was_slash = true;
        } else if last_was_slash {
            base = i;
            last_was_slash = false;
        }
    }
    &name[base..]
}

/// ファイル `name` (`-` は標準入力) を行ごとに `parser` に渡す (GNU の `dc_parse_file`)。
fn parse_file(name: &OsStr, display: &str, parser: &mut parse::Parser<'_>) {
    let file = match fsh_common::open_input(name) {
        Ok(file) => file,
        Err(e) => {
            fsh_common::report_error(PROG, format!("{display}: {}", io_error_message(&e)));
            parser.fail();
            return;
        }
    };
    let result = match file {
        Some(file) => read_lines(file, parser),
        // Windows のディレクトリ。Unix (開けるが読むと EISDIR) と同じ結果にする
        None => Err(fsh_common::is_a_directory()),
    };
    if let Err(e) = result {
        fsh_common::report_error(
            PROG,
            format!("{display}: read error: {}", io_error_message(&e)),
        );
        parser.fail();
    }
    // GNU は読み終えた標準入力を閉じる。起動時に閉じていた標準入力は閉じられない
    if name == "-" {
        if let Some(e) = stdfds::closed_error(0) {
            fsh_common::report_error(PROG, format!("{display}: {}", io_error_message(&e)));
            parser.fail();
        }
    }
}

/// `file` を読み、改行で区切った行 (改行を除く) を順に `parser` に渡す。
/// 最後の改行の後ろに残ったものも 1 行として渡す (GNU の `getline` と同じ)。
fn read_lines(mut file: File, parser: &mut parse::Parser<'_>) -> io::Result<()> {
    let mut buf = vec![0u8; fsh_common::IN_BUF_SIZE];
    // `buf[..len]` に読んだデータ、`buf[..start]` は処理済み
    let mut len = 0;
    loop {
        if len == buf.len() {
            buf.resize(buf.len() * 2, 0);
        }
        let n = match file.read(&mut buf[len..]) {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                if len > 0 {
                    parser.line(&buf[..len]);
                }
                return Err(e);
            }
        };
        if n == 0 {
            if len > 0 {
                parser.line(&buf[..len]);
            }
            return Ok(());
        }
        let end = len + n;
        let mut start = 0;
        for nl in memchr::memchr_iter(b'\n', &buf[len..end]) {
            parser.line(&buf[start..len + nl]);
            start = len + nl + 1;
        }
        // 途中の行を先頭に詰める
        buf.copy_within(start..end, 0);
        len = end - start;
    }
}

/// `data` を標準出力に書いて終了コードを返す。書き込みに失敗したら GNU の `close_stdout` と
/// 同じく `write error` を表示して 1 を返す。
fn write_output(data: &[u8]) -> i32 {
    match fsh_common::stdout_file().and_then(|mut f| f.write_all(data)) {
        Ok(()) => 0,
        // 読み手が先に終了した場合は静かに終了する
        Err(e) if is_broken_pipe(&e) => 0,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_components() {
        assert_eq!(last_component(b"/bin/csh"), b"csh");
        assert_eq!(last_component(b"tcsh"), b"tcsh");
        assert_eq!(last_component(b"/bin/csh/"), b"csh/");
        assert_eq!(last_component(b"///"), b"");
        assert_eq!(last_component(b"a//b"), b"b");
    }
}
