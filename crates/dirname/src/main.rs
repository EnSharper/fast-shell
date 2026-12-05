//! `dirname`: ファイル名から最後の要素を取り除いたディレクトリ部分を出力する (GNU coreutils 互換)。
//!
//! 起動時間を短くするため、Rust の標準の起動処理 (`lang_start`) を省いて `#![no_main]` で
//! C の `main` を直接定義する (`true` と同じ。理由は README を参照)。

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

use std::io::Write;

use args::Command;
use fsh_common::{io_error_message, is_broken_pipe};

const PROG: &str = "dirname";

const HELP: &str = "\
Usage: dirname [OPTION] NAME...
Output each NAME with its last non-slash component and trailing slashes
removed; if NAME contains no /'s, output '.' (meaning the current directory).

  -z, --zero     end each output line with NUL, not newline
      --help        display this help and exit
      --version     output version information and exit

Examples:
  dirname /usr/bin/          -> \"/usr\"
  dirname dir1/str dir2/str  -> \"dir1\" followed by \"dir2\"
  dirname stdio.h            -> \".\"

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
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let out = match args::parse(std::env::args_os().skip(1), posixly_correct) {
        Ok(Command::Help) => HELP.as_bytes().to_vec(),
        Ok(Command::Version) => {
            format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).into_bytes()
        }
        Ok(Command::Run(opts)) => {
            let mut out = Vec::new();
            for name in &opts.names {
                let name = fsh_common::osstr::to_bytes(name);
                out.extend_from_slice(dir_name(&name));
                out.push(opts.line_end);
            }
            out
        }
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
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

/// `name` のディレクトリ部分。無ければ `.`。
fn dir_name(name: &[u8]) -> &[u8] {
    match dir_len(name) {
        0 => b".",
        len => &name[..len],
    }
}

/// gnulib の `dir_len` (POSIX のファイル名。`/` だけを区切りとし、`//` を特別な根としない)。
///
/// 最後の要素とその前の余分な `/` を除いた長さ。先頭の `/` (根) は残す。
fn dir_len(name: &[u8]) -> usize {
    let prefix_len = usize::from(name.first() == Some(&b'/'));
    let mut len = last_component(name);
    while prefix_len < len && name[len - 1] == b'/' {
        len -= 1;
    }
    len
}

/// gnulib の `last_component`。最後の要素の開始位置 (末尾の `/` は要素に含める)。
///
/// 根 (`/`、`///`) や空文字列では末尾の位置を返す。
fn last_component(name: &[u8]) -> usize {
    let mut base = name.iter().position(|&c| c != b'/').unwrap_or(name.len());
    let mut last_was_slash = false;
    for (i, &c) in name.iter().enumerate().skip(base) {
        if c == b'/' {
            last_was_slash = true;
        } else if last_was_slash {
            base = i;
            last_was_slash = false;
        }
    }
    base
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dir_names() {
        let cases: &[(&str, &str)] = &[
            ("", "."),
            ("/", "/"),
            ("//", "/"),
            ("///", "/"),
            ("a", "."),
            ("a/", "."),
            ("a//", "."),
            ("/a", "/"),
            ("//a", "/"),
            ("///a//", "/"),
            ("a/b", "a"),
            ("a//b//", "a"),
            ("a/b/c", "a/b"),
            ("a//b//c", "a//b"),
            ("/usr/bin/", "/usr"),
            ("./", "."),
            ("a/.", "a"),
            ("..", "."),
            ("../x", ".."),
            ("dir\\file", "."),
        ];
        for &(name, want) in cases {
            assert_eq!(dir_name(name.as_bytes()), want.as_bytes(), "{name:?}");
        }
    }
}
