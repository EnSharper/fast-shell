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

use std::borrow::Cow;
use std::io::Write;

use args::Command;
use fsh_common::{filename, io_error_message, is_broken_pipe, locale, osstr};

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

/// コマンド本体。終了コードを返す。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn run() -> i32 {
    // 他のコマンドと同じく SIGPIPE を無視し、読み手が終了したら EPIPE で静かに終了する
    fsh_common::signal::ignore_sigpipe();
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
                out.extend_from_slice(&base_name_without_suffix(&name, suffix.as_deref()));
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

/// GNU の `perform_basename`: 最後の要素を取り出し、末尾の区切りを除き、接尾辞を取り除く。
///
/// 接尾辞は名前全体と同じなら取り除かない。結果が根 (`/`) やドライブ名で始まる (Windows の `C:\`)
/// なら接尾辞を扱わない (GNU の `IS_RELATIVE_FILE_NAME` と `FILE_SYSTEM_PREFIX_LEN`)。
fn base_name_without_suffix<'a>(name: &'a [u8], suffix: Option<&[u8]>) -> Cow<'a, [u8]> {
    let base = base_name(name);
    let mut len = filename::strip_trailing_slashes_len(&base);
    let stripped = &base[..len];
    if let Some(suffix) = suffix {
        if !stripped.first().copied().is_some_and(filename::is_slash)
            && filename::prefix_len(stripped) == 0
            && stripped.len() > suffix.len()
            && stripped.ends_with(suffix)
        {
            len -= suffix.len();
        }
    }
    match base {
        Cow::Borrowed(b) => Cow::Borrowed(&b[..len]),
        Cow::Owned(mut v) => {
            v.truncate(len);
            Cow::Owned(v)
        }
    }
}

/// gnulib の `base_name`: 最後の要素 (末尾の連続する区切りは 1 つにまとめて残す)。
/// 最後の要素が無ければ (根・空文字列) 名前全体の `base_len` まで。
///
/// 最後の要素がドライブ名の形で始まる (Windows の `a\b:c`) なら、ドライブ名と紛れないよう
/// 先頭に `./` を付ける (`./b:c`)。
fn base_name(name: &[u8]) -> Cow<'_, [u8]> {
    let base = filename::last_component_offset(name);
    if base < name.len() {
        let rest = &name[base..];
        let len = filename::base_len(rest);
        let len = len + usize::from(rest.get(len).copied().is_some_and(filename::is_slash));
        if filename::prefix_len(rest) != 0 {
            let mut p = Vec::with_capacity(2 + len);
            p.extend_from_slice(b"./");
            p.extend_from_slice(&rest[..len]);
            Cow::Owned(p)
        } else {
            Cow::Borrowed(&rest[..len])
        }
    } else {
        Cow::Borrowed(&name[..filename::base_len(name)])
    }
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
        ];
        for &(name, want) in cases {
            assert_eq!(basename(name, None), want, "{name:?}");
        }
        // Windows では gnulib と同じく `\` も区切りとし、ドライブ名を飛ばす
        let cases: &[(&str, &str, &str)] = &[
            // (名前, Unix, Windows)
            ("dir\\file", "dir\\file", "file"),
            ("C:\\a\\b.h", "C:\\a\\b.h", "b.h"),
            ("C:\\a\\", "C:\\a\\", "a"),
            ("C:\\", "C:\\", "C:\\"),
            ("C:a", "C:a", "a"),
            ("C:", "C:", "C:"),
            ("\\\\", "\\\\", "\\"),
            // 最後の要素がドライブ名の形なら `./` を付ける (gnulib の `base_name`)
            ("a\\b:c", "a\\b:c", "./b:c"),
            ("a/b:c", "b:c", "./b:c"),
            ("C:\\x\\d:e\\", "C:\\x\\d:e\\", "./d:e"),
        ];
        for &(name, unix, windows) in cases {
            let want = if cfg!(windows) { windows } else { unix };
            assert_eq!(basename(name, None), want, "{name:?}");
        }
        // ドライブ名で始まる結果は接尾辞を扱わない
        let want = if cfg!(windows) { "C:" } else { "C" };
        assert_eq!(basename("C:", Some(":")), want);
        // `./` を付けた結果は相対名なので、接尾辞を取り除く
        let want = if cfg!(windows) { "./b:" } else { "b:" };
        assert_eq!(basename("a/b:c", Some("c")), want);
        let want = if cfg!(windows) { "./b:c" } else { "b:c" };
        assert_eq!(basename("a/b:c", Some("./b:c")), want);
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
