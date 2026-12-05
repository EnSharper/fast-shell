//! `echo`: 引数を空白で区切って標準出力に書き出す (GNU coreutils 互換)。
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

use std::borrow::Cow;
use std::io::Write;

use fsh_common::{io_error_message, is_broken_pipe, osstr};

const PROG: &str = "echo";

const HELP: &str = "\
Usage: echo [SHORT-OPTION]... [STRING]...
  or:  echo LONG-OPTION
Echo the STRING(s) to standard output.

  -n             do not output the trailing newline
  -e             enable interpretation of backslash escapes
  -E             disable interpretation of backslash escapes (default)
      --help        display this help and exit
      --version     output version information and exit

If -e is in effect, the following sequences are recognized:

  \\\\      backslash
  \\a      alert (BEL)
  \\b      backspace
  \\c      produce no further output
  \\e      escape
  \\f      form feed
  \\n      new line
  \\r      carriage return
  \\t      horizontal tab
  \\v      vertical tab
  \\0NNN   byte with octal value NNN (1 to 3 digits)
  \\xHH    byte with hexadecimal value HH (1 to 2 digits)

NOTE: your shell may have its own version of echo, which usually supersedes
the version described here.  Please refer to your shell's documentation
for details about the options it supports.

NOTE: printf(1) is a preferred alternative,
which does not have issues outputting option-like strings.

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

/// 他のコマンドと同じく SIGPIPE を無視し、読み手が終了したら EPIPE で静かに終了する。
fn ignore_sigpipe() {
    #[cfg(unix)]
    // SAFETY: SIGPIPE の処理を SIG_IGN (無視) にするだけで、ハンドラは登録しない。
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
}

/// コマンド本体。終了コードを返す。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn run() -> i32 {
    ignore_sigpipe();
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let args: Vec<Cow<'_, [u8]>> = args.iter().map(|a| osstr::to_bytes(a)).collect();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let out = match render(&args, posixly_correct) {
        Rendered::Help => Cow::Borrowed(HELP.as_bytes()),
        Rendered::Version => {
            Cow::Owned(format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).into_bytes())
        }
        Rendered::Text(text) => Cow::Owned(text),
    };
    // GNU の close_stdout と同じく、書き込みに失敗したら終了コード 1
    match fsh_common::stdout_file().and_then(|mut f| f.write_all(&out)) {
        Ok(()) => 0,
        // 読み手が先に終了した場合は静かに終了する (SIGPIPE が無視されている場合だけ起きる)
        Err(e) if is_broken_pipe(&e) => 0,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            1
        }
    }
}

/// 出力する内容。
#[derive(Debug, PartialEq, Eq)]
enum Rendered {
    Help,
    Version,
    Text(Vec<u8>),
}

/// 引数 (プログラム名を除く) から出力する内容を作る (GNU の echo.c の `main` と同じ解釈)。
///
/// - オプションとみなすのは、先頭から続く `-` で始まり `e`・`E`・`n` だけからなる引数
///   (`-` 単独や `-x`、`--` は文字列)。`--help` / `--version` は引数が 1 つのときだけ。
/// - `POSIXLY_CORRECT` があれば、最初の引数がちょうど `-n` のときだけオプションを解釈し、
///   `-E` があってもエスケープを常に解釈する。
fn render<A: AsRef<[u8]>>(args: &[A], posixly_correct: bool) -> Rendered {
    let allow_options = !posixly_correct || args.first().is_some_and(|a| a.as_ref() == b"-n");
    if allow_options {
        if let [arg] = args {
            match arg.as_ref() {
                b"--help" => return Rendered::Help,
                b"--version" => return Rendered::Version,
                _ => {}
            }
        }
    }

    let mut newline = true;
    let mut escapes = false;
    let mut rest = args;
    if allow_options {
        while let Some((first, tail)) = rest.split_first() {
            let flags = match first.as_ref() {
                [b'-', flags @ ..]
                    if !flags.is_empty() && flags.iter().all(|c| b"eEn".contains(c)) =>
                {
                    flags
                }
                _ => break,
            };
            for &c in flags {
                match c {
                    b'e' => escapes = true,
                    b'E' => escapes = false,
                    _ => newline = false,
                }
            }
            rest = tail;
        }
    }

    let mut out = Vec::with_capacity(rest.iter().map(|a| a.as_ref().len() + 1).sum::<usize>());
    for (i, arg) in rest.iter().enumerate() {
        if i > 0 {
            out.push(b' ');
        }
        if escapes || posixly_correct {
            if unescape(arg.as_ref(), &mut out) {
                // `\c`: それ以降は (末尾の改行も) 出力しない
                return Rendered::Text(out);
            }
        } else {
            out.extend_from_slice(arg.as_ref());
        }
    }
    if newline {
        out.push(b'\n');
    }
    Rendered::Text(out)
}

/// バックスラッシュのエスケープを解釈して `out` に追加する。`\c` に出会ったら真を返す。
///
/// 8 進数は `\0` の後に 3 桁まで、`\1`〜`\7` は全体で 3 桁まで読み、
/// 256 以上は下位 8 ビットになる (GNU の `unsigned char` と同じ)。
/// 認識できないエスケープ (`\x` の後が 16 進数でない場合も) は `\` ごと出力する。
fn unescape(s: &[u8], out: &mut Vec<u8>) -> bool {
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        i += 1;
        // 末尾の `\` はそのまま
        if c != b'\\' || i == s.len() {
            out.push(c);
            continue;
        }
        let e = s[i];
        i += 1;
        let byte = match e {
            b'a' => 0x07,
            b'b' => 0x08,
            b'c' => return true,
            b'e' => 0x1b,
            b'f' => 0x0c,
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'v' => 0x0b,
            b'\\' => b'\\',
            b'x' => match s.get(i).copied().and_then(hex_value) {
                Some(high) => {
                    i += 1;
                    match s.get(i).copied().and_then(hex_value) {
                        Some(low) => {
                            i += 1;
                            high * 16 + low
                        }
                        None => high,
                    }
                }
                None => {
                    out.extend_from_slice(b"\\x");
                    continue;
                }
            },
            b'0'..=b'7' => {
                // `\0` の後は 3 桁まで、`\1`〜`\7` はその桁を含めて 3 桁まで
                let (mut value, max_digits) = if e == b'0' { (0u8, 3) } else { (e - b'0', 2) };
                for _ in 0..max_digits {
                    match s.get(i) {
                        Some(&d @ b'0'..=b'7') => {
                            value = value.wrapping_mul(8).wrapping_add(d - b'0');
                            i += 1;
                        }
                        _ => break,
                    }
                }
                value
            }
            other => {
                out.push(b'\\');
                other
            }
        };
        out.push(byte);
    }
    false
}

/// 16 進数の 1 桁の値。
fn hex_value(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(args: &[&str], posixly_correct: bool) -> Vec<u8> {
        match render(args, posixly_correct) {
            Rendered::Text(t) => t,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn esc(s: &str) -> Vec<u8> {
        let mut out = Vec::new();
        unescape(s.as_bytes(), &mut out);
        out
    }

    #[test]
    fn options() {
        assert_eq!(text(&[], false), b"\n");
        assert_eq!(text(&["a", "b"], false), b"a b\n");
        assert_eq!(text(&["-n", "a"], false), b"a");
        assert_eq!(text(&["-nE", "-e", "a\\tb"], false), b"a\tb");
        assert_eq!(text(&["-e", "-E", "a\\tb"], false), b"a\\tb\n");
        // オプションでないものが出たら、以降はすべて文字列
        assert_eq!(text(&["-", "-n"], false), b"- -n\n");
        assert_eq!(text(&["-nx", "-n"], false), b"-nx -n\n");
        assert_eq!(text(&["--", "-n"], false), b"-- -n\n");
        assert_eq!(text(&["a", "-n"], false), b"a -n\n");
        assert_eq!(render(&["--help"], false), Rendered::Help);
        assert_eq!(render(&["--version"], false), Rendered::Version);
        assert_eq!(text(&["--help", "x"], false), b"--help x\n");
        assert_eq!(text(&["--he"], false), b"--he\n");
    }

    #[test]
    fn posixly_correct() {
        assert_eq!(text(&["-e", "a\\tb"], true), b"-e a\tb\n");
        assert_eq!(text(&["-n", "-E", "a\\tb"], true), b"a\tb");
        assert_eq!(text(&["-nE", "x"], true), b"-nE x\n");
        assert_eq!(text(&["--help"], true), b"--help\n");
    }

    #[test]
    fn escapes() {
        assert_eq!(
            esc("\\a\\b\\e\\f\\n\\r\\t\\v\\\\"),
            b"\x07\x08\x1b\x0c\n\r\t\x0b\\"
        );
        assert_eq!(esc("\\q\\"), b"\\q\\");
        assert_eq!(esc("\\x41\\x4g\\xg\\x"), b"A\x04g\\xg\\x");
        assert_eq!(esc("\\0101\\01010\\0\\08"), b"AA0\x00\x008");
        assert_eq!(esc("\\101\\1010\\18\\777"), b"AA0\x018\xff");
        assert_eq!(esc("\\0777"), b"\xff");
        assert_eq!(text(&["-e", "a\\cb", "c"], false), b"a");
        assert_eq!(text(&["-e", "a", "b\\c"], false), b"a b");
    }
}
