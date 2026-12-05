//! `basename`: ファイル名から先頭のディレクトリ部分 (と接尾辞) を取り除いて出力する
//! (GNU coreutils 互換)。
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
use fsh_common::{io_error_message, is_broken_pipe, locale, osstr};

const PROG: &str = "basename";

const HELP: &str = "\
Usage: basename NAME [SUFFIX]
  or:  basename OPTION... NAME...
Print NAME with any leading directory components removed.
If specified, also remove a trailing SUFFIX.

Mandatory arguments to long options are mandatory for short options too.
  -a, --multiple       support multiple arguments and treat each as a NAME
  -s, --suffix=SUFFIX  remove a trailing SUFFIX; implies -a
  -z, --zero           end each output line with NUL, not newline
      --help        display this help and exit
      --version     output version information and exit

Examples:
  basename /usr/bin/sort          -> \"sort\"
  basename include/stdio.h .h     -> \"stdio\"
  basename -s .h include/stdio.h  -> \"stdio\"
  basename -a any/str1 any/str2   -> \"str1\" followed by \"str2\"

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
    // ロケールはエラーメッセージ (extra operand) の引用符にだけ使う
    let out = match args::parse(std::env::args_os().skip(1), locale::ctype_is_utf8()) {
        Ok(Command::Help) => HELP.as_bytes().to_vec(),
        Ok(Command::Version) => {
            format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).into_bytes()
        }
        Ok(Command::Run(opts)) => {
            let suffix = opts.suffix.as_deref().map(osstr::to_bytes);
            let mut out = Vec::new();
            for name in &opts.names {
                let name = osstr::to_bytes(name);
                out.extend_from_slice(base_name_without_suffix(&name, suffix.as_deref()));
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

/// GNU の `perform_basename`: 最後の要素を取り出し、末尾の `/` を除き、接尾辞を取り除く。
///
/// 接尾辞は名前全体と同じなら取り除かない。結果が根 (`/`) なら接尾辞を扱わない。
fn base_name_without_suffix<'a>(name: &'a [u8], suffix: Option<&[u8]>) -> &'a [u8] {
    let name = strip_trailing_slashes(base_name(name));
    match suffix {
        Some(suffix)
            if name.first() != Some(&b'/')
                && name.len() > suffix.len()
                && name.ends_with(suffix) =>
        {
            &name[..name.len() - suffix.len()]
        }
        _ => name,
    }
}

/// gnulib の `base_name` (POSIX のファイル名。`/` だけを区切りとし、`//` を特別な根としない)。
///
/// 最後の要素 (末尾の連続する `/` は 1 つにまとめて残す)。根なら `/`、空文字列なら空。
fn base_name(name: &[u8]) -> &[u8] {
    let base = last_component(name);
    if base < name.len() {
        let rest = &name[base..];
        let len = base_len(rest);
        let len = len + usize::from(rest.get(len) == Some(&b'/'));
        &rest[..len]
    } else {
        &name[..base_len(name)]
    }
}

/// gnulib の `strip_trailing_slashes`。末尾の `/` を取り除く (根の `/` は残す)。
fn strip_trailing_slashes(name: &[u8]) -> &[u8] {
    let base = match last_component(name) {
        b if b == name.len() => 0,
        b => b,
    };
    &name[..base + base_len(&name[base..])]
}

/// gnulib の `base_len`。末尾の `/` を除いた長さ (ただし 1 文字は残す)。
fn base_len(name: &[u8]) -> usize {
    let mut len = name.len();
    while len > 1 && name[len - 1] == b'/' {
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

    fn basename(name: &str, suffix: Option<&str>) -> String {
        let r = base_name_without_suffix(name.as_bytes(), suffix.map(str::as_bytes));
        String::from_utf8(r.to_vec()).unwrap()
    }

    #[test]
    fn base_names() {
        let cases: &[(&str, &str)] = &[
            ("", ""),
            ("/", "/"),
            ("//", "/"),
            ("///", "/"),
            ("a", "a"),
            ("a/", "a"),
            ("a//", "a"),
            ("/a", "a"),
            ("//a//", "a"),
            ("a/b", "b"),
            ("a//b//", "b"),
            ("/usr/bin/sort", "sort"),
            ("./", "."),
            ("a/.", "."),
            ("dir\\file", "dir\\file"),
        ];
        for &(name, want) in cases {
            assert_eq!(basename(name, None), want, "{name:?}");
        }
    }

    #[test]
    fn suffixes() {
        assert_eq!(basename("include/stdio.h", Some(".h")), "stdio");
        assert_eq!(basename("a/b.h/", Some(".h")), "b");
        // 名前全体と同じ接尾辞は取り除かない
        assert_eq!(basename("a/.h", Some(".h")), ".h");
        assert_eq!(basename(".h", Some("x.h")), ".h");
        assert_eq!(basename("abc", Some("")), "abc");
        assert_eq!(basename("abc", Some("bc")), "a");
        assert_eq!(basename("abc", Some("bd")), "abc");
        assert_eq!(basename("", Some("")), "");
        // 根は接尾辞を扱わない
        assert_eq!(basename("//", Some("/")), "/");
        assert_eq!(basename("/", Some("")), "/");
    }
}
