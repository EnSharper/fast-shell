//! `printenv`: 環境変数の値を出力する (GNU coreutils 互換)。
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

use std::io::Write;

use args::{Command, Options};
use fsh_common::{io_error_message, is_broken_pipe, osstr};

const PROG: &str = "printenv";

/// 使い方のエラーと書き込みエラーの終了コード (GNU の `PRINTENV_FAILURE`)。
const EXIT_TROUBLE: i32 = 2;

const HELP: &str = "\
Usage: printenv [OPTION]... [VARIABLE]...
Print the values of the specified environment VARIABLE(s).
If no VARIABLE is specified, print name and value pairs for them all.

  -0, --null     end each output line with NUL, not newline
      --help        display this help and exit
      --version     output version information and exit

NOTE: your shell may have its own version of printenv, which usually supersedes
the version described here.  Please refer to your shell's documentation
for details about the options it supports.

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
    let (out, status) = match args::parse(std::env::args_os().skip(1)) {
        Ok(Command::Help) => (HELP.as_bytes().to_vec(), 0),
        Ok(Command::Version) => (
            format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).into_bytes(),
            0,
        ),
        Ok(Command::Run(opts)) => print_env(&opts),
        Err(e) => {
            if e.0.is_empty() {
                // `-i`・`-u NAME`: GNU は getopt のメッセージ無しで usage を呼ぶ
                let _ = writeln!(
                    std::io::stderr().lock(),
                    "Try '{PROG} --help' for more information."
                );
            } else {
                fsh_common::getopt::report_usage_error(PROG, &e);
            }
            return EXIT_TROUBLE;
        }
    };
    // GNU の close_stdout と同じく、書き込みに失敗したら終了コード 2 (exit_failure)
    match fsh_common::stdout_file().and_then(|mut f| f.write_all(&out)) {
        Ok(()) => status,
        // 読み手が先に終了した場合は静かに終了する (SIGPIPE が無視されている場合だけ起きる)
        Err(e) if is_broken_pipe(&e) => status,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            EXIT_TROUBLE
        }
    }
}

/// 出力する内容と終了コード (指定した変数が 1 つでも無ければ 1)。
fn print_env(opts: &Options) -> (Vec<u8>, i32) {
    let mut out = Vec::new();
    if opts.names.is_empty() {
        for entry in env::entries() {
            out.extend_from_slice(&entry);
            out.push(opts.line_end);
        }
        return (out, 0);
    }
    let mut matches = 0;
    for name in &opts.names {
        let name = osstr::to_bytes(name);
        // `printenv a=b` は (環境に `a=b=c` があっても) 何も出力しない
        if name.contains(&b'=') {
            continue;
        }
        let found = env::lookup(&name, |value| {
            out.extend_from_slice(value);
            out.push(opts.line_end);
        });
        matches += usize::from(found);
    }
    let status = if matches == opts.names.len() { 0 } else { 1 };
    (out, status)
}

/// 環境変数の読み出し。
#[cfg(unix)]
mod env {
    use std::borrow::Cow;
    use std::ffi::{c_char, CStr};

    /// 環境 (`environ`) の各要素を、`=` の無いものも含めてそのまま返す (GNU と同じ)。
    pub fn entries() -> Vec<Cow<'static, [u8]>> {
        let mut list = Vec::new();
        let mut p = environ();
        if p.is_null() {
            return list;
        }
        // SAFETY: `environ` は NUL 終端の文字列へのポインタの、ヌルポインタで終わる配列。
        // このプロセスは単一スレッドで環境を変更しないため、終了まで有効なまま。
        unsafe {
            while !(*p).is_null() {
                list.push(Cow::Borrowed(CStr::from_ptr(*p).to_bytes()));
                p = p.add(1);
            }
        }
        list
    }

    /// `name` (空でなく `=` を含まない) の値をすべて (重複していれば環境の順に) `found` に渡す。
    /// 1 つでも見つかれば真。
    pub fn lookup(name: &[u8], mut found: impl FnMut(&[u8])) -> bool {
        let mut matched = false;
        if name.is_empty() {
            return false;
        }
        for entry in entries() {
            if let Some(value) = entry
                .strip_prefix(name)
                .and_then(|rest| rest.strip_prefix(b"="))
            {
                found(value);
                matched = true;
            }
        }
        matched
    }

    #[cfg(not(target_vendor = "apple"))]
    fn environ() -> *const *const c_char {
        extern "C" {
            static environ: *const *const c_char;
        }
        // SAFETY: libc が定義する `environ` を読むだけ (書き換えない)。
        unsafe { environ }
    }

    #[cfg(target_vendor = "apple")]
    fn environ() -> *const *const c_char {
        // SAFETY: `_NSGetEnviron` は `environ` へのポインタを返す (ヌルにならない)。
        unsafe { (*libc::_NSGetEnviron()).cast_const().cast() }
    }
}

/// 環境変数の読み出し (Windows)。変数名の大文字・小文字を区別しない。
#[cfg(not(unix))]
mod env {
    use std::borrow::Cow;

    use fsh_common::osstr;

    /// 環境の各要素を `NAME=VALUE` の形で返す。
    pub fn entries() -> Vec<Cow<'static, [u8]>> {
        std::env::vars_os()
            .map(|(k, v)| {
                let mut entry = osstr::to_bytes(&k).into_owned();
                entry.push(b'=');
                entry.extend_from_slice(&osstr::to_bytes(&v));
                Cow::Owned(entry)
            })
            .collect()
    }

    /// `name` (空でなく `=` を含まない) の値を `found` に渡す。見つかれば真。
    pub fn lookup(name: &[u8], mut found: impl FnMut(&[u8])) -> bool {
        if name.is_empty() {
            return false;
        }
        match std::env::var_os(osstr::from_bytes(name)) {
            Some(value) => {
                found(&osstr::to_bytes(&value));
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_requires_exact_name() {
        // テストの実行環境には PATH がある前提
        let mut values = Vec::new();
        assert!(env::lookup(b"PATH", |v| values.push(v.to_vec())));
        assert!(!values.is_empty());
        assert!(!env::lookup(b"", |_| {}));
        assert!(!env::lookup(b"FSH_PRINTENV_SURELY_UNSET_VARIABLE", |_| {}));
    }

    #[test]
    fn names_with_equals_are_silent_failures() {
        let opts = Options {
            line_end: b'\n',
            names: vec!["PATH=x".into()],
        };
        assert_eq!(print_env(&opts), (Vec::new(), 1));
    }
}
