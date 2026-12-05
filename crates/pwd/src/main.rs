//! `pwd`: 現在のディレクトリの絶対パスを出力する (GNU coreutils 互換)。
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
use std::path::Path;

use args::Command;
use fsh_common::{io_error_message, is_broken_pipe, osstr};

const PROG: &str = "pwd";

const HELP: &str = "\
Usage: pwd [OPTION]...
Print the full filename of the current working directory.

  -L, --logical   use PWD from environment, even if it contains symlinks
  -P, --physical  avoid all symlinks
      --help        display this help and exit
      --version     output version information and exit

If no option is specified, -P is assumed.

NOTE: your shell may have its own version of pwd, which usually supersedes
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
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let out = match args::parse(std::env::args_os().skip(1), posixly_correct) {
        Ok(Command::Help) => HELP.as_bytes().to_vec(),
        Ok(Command::Version) => {
            format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).into_bytes()
        }
        Ok(Command::Run(opts)) => {
            if opts.has_operands {
                fsh_common::report_error(PROG, "ignoring non-option arguments");
            }
            let logical = if opts.logical { logical_getcwd() } else { None };
            let mut wd = match logical {
                Some(wd) => wd,
                None => match physical_getcwd() {
                    Ok(wd) => wd,
                    Err(msg) => {
                        fsh_common::report_error_bytes(PROG, &msg);
                        return 1;
                    }
                },
            };
            wd.push(b'\n');
            wd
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

/// `$PWD` が `pwd -L` の出力に使えるならその値を返す (GNU の `logical_getcwd`)。
///
/// `/` で始まり、`.` / `..` の要素を含まず、`.` と同じディレクトリを指す場合だけ使う。
fn logical_getcwd() -> Option<Vec<u8>> {
    let wd = std::env::var_os("PWD")?;
    let bytes = osstr::to_bytes(&wd);
    if !is_valid_logical_name(&bytes) {
        return None;
    }
    same_directory(Path::new(&wd), Path::new(".")).then(|| bytes.into_owned())
}

/// `$PWD` の文字列としての検査: `/` で始まり、`/.` や `/..` の要素を含まない。
fn is_valid_logical_name(wd: &[u8]) -> bool {
    if wd.first() != Some(&b'/') {
        return false;
    }
    let mut rest = wd;
    while let Some(pos) = rest.windows(2).position(|w| w == b"/.") {
        let after = &rest[pos + 2..];
        let component_end = |s: &[u8]| s.is_empty() || s[0] == b'/';
        if component_end(after) || (after[0] == b'.' && component_end(&after[1..])) {
            return false;
        }
        rest = &rest[pos + 1..];
    }
    true
}

/// `a` と `b` が (シンボリックリンクをたどって) 同じディレクトリか。
#[cfg(unix)]
fn same_directory(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

/// `a` と `b` が同じディレクトリか (Windows では正規化したパスで比べる)。
#[cfg(not(unix))]
fn same_directory(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// シンボリックリンクを含まない現在のディレクトリの絶対パス。失敗したらエラーメッセージを返す。
///
/// `getcwd` が失敗した場合 (Unix) は、GNU の `robust_getcwd` と同じく `..` をたどって組み立てる。
fn physical_getcwd() -> Result<Vec<u8>, Vec<u8>> {
    match std::env::current_dir() {
        Ok(wd) => Ok(osstr::to_bytes(wd.as_os_str()).into_owned()),
        #[cfg(unix)]
        Err(_) => robust::getcwd().map_err(String::into_bytes),
        #[cfg(not(unix))]
        Err(e) => Err(io_error_message(&e).into_bytes()),
    }
}

/// GNU の `robust_getcwd`: `getcwd` が使えない場合 (削除されたディレクトリ等) に、
/// 根に着くまで `..` に移動しながら、親ディレクトリの中から i ノードが一致する名前を探す。
#[cfg(unix)]
mod robust {
    use std::fs::{self, Metadata};
    use std::io;
    use std::os::unix::fs::{DirEntryExt, MetadataExt};

    use fsh_common::io_error_message;
    use fsh_common::locale;
    use fsh_common::quote::locale_quote;

    /// 組み立てた絶対パス。失敗したらエラーメッセージ (`pwd: ` の後ろ) を返す。
    pub fn getcwd() -> Result<Vec<u8>, String> {
        let utf8 = locale::ctype_is_utf8();
        let root = fs::metadata("/")
            .map_err(|e| format!("failed to get attributes of '/': {}", io_error_message(&e)))?;
        let mut dot = fs::metadata(".")
            .map_err(|e| format!("failed to stat '.': {}", io_error_message(&e)))?;
        // 根に近い側から並べた要素 (見つけた順は逆)
        let mut names: Vec<Vec<u8>> = Vec::new();
        let mut height = 1;
        while !same_inode(&dot, &root) {
            let (name, parent) = find_dir_entry(&dot, &locale_quote(&nth_parent(height), utf8))?;
            names.push(name);
            dot = parent;
            height += 1;
        }
        let mut wd = Vec::new();
        for name in names.iter().rev() {
            wd.push(b'/');
            wd.extend_from_slice(name);
        }
        if wd.is_empty() {
            wd.push(b'/');
        }
        Ok(wd)
    }

    fn same_inode(a: &Metadata, b: &Metadata) -> bool {
        a.dev() == b.dev() && a.ino() == b.ino()
    }

    /// `n` 個の `..` を `/` でつないだもの (エラーメッセージ用)。
    fn nth_parent(n: usize) -> String {
        vec![".."; n].join("/")
    }

    /// 現在のディレクトリ (`dot`) の名前を親ディレクトリから探し、親に移動する。
    /// 名前と親の属性を返す。`quoted_parent` はエラーメッセージに使う親の名前 (`'../..'` 等)。
    fn find_dir_entry(dot: &Metadata, quoted_parent: &str) -> Result<(Vec<u8>, Metadata), String> {
        let with_errno =
            |what: &str, e: &io::Error| format!("{what} {quoted_parent}: {}", io_error_message(e));
        let dir = fs::read_dir("..").map_err(|e| with_errno("cannot open directory", &e))?;
        std::env::set_current_dir("..").map_err(|e| with_errno("failed to chdir to", &e))?;
        let parent = fs::metadata(".").map_err(|e| with_errno("failed to stat", &e))?;
        // 親と別のデバイスなら d_ino は使えないので lstat で調べる
        let use_lstat = parent.dev() != dot.dev();
        for entry in dir {
            let entry = entry.map_err(|e| with_errno("reading directory", &e))?;
            let mut ino = entry.ino();
            let mut ent_dev = None;
            if ino == 0 || use_lstat {
                // 調べられない要素は飛ばす
                // GNU と同じく、移動後の現在のディレクトリ (親) からの相対名で lstat する
                // (`DirEntry::metadata` は Apple 向けの古い std では `../名前` を lstat してしまう)
                let Ok(meta) = fs::symlink_metadata(entry.file_name()) else {
                    continue;
                };
                ino = meta.ino();
                ent_dev = Some(meta.dev());
            }
            if ino != dot.ino() {
                continue;
            }
            if !use_lstat || ent_dev == Some(dot.dev()) {
                return Ok((
                    fsh_common::osstr::to_bytes(&entry.file_name()).into_owned(),
                    parent,
                ));
            }
        }
        Err(format!(
            "couldn't find directory entry in {quoted_parent} with matching i-node"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 子プロセスで実行する [`robust_getcwd_in_child`] の目印の環境変数。
    #[cfg(target_os = "linux")]
    const CHILD_ENV: &str = "FSH_PWD_ROBUST_GETCWD_CHILD";

    /// `..` をたどる方法でも `getcwd` と同じ結果になる。
    ///
    /// `robust::getcwd` は現在のディレクトリを変えるため、テストのバイナリ自身を子プロセスとして
    /// 起動して実行する (他のテストに影響させない)。
    /// macOS は firmlink (`/Users` → `/System/Volumes/Data/Users`) のため `..` をたどると結果が異なる。
    #[cfg(target_os = "linux")]
    #[test]
    fn robust_getcwd_matches_getcwd() {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::robust_getcwd_in_child",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD_ENV, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "{stdout}{}",
            String::from_utf8_lossy(&out.stderr)
        );
        // 本体の名前が変わって 0 件しか実行されなくても libtest は成功を返すため、件数も確かめる
        assert!(stdout.contains("test result: ok. 1 passed"), "{stdout}");
    }

    /// [`robust_getcwd_matches_getcwd`] から子プロセスとして呼ばれる本体。
    /// 祖先のディレクトリが読めない環境 (GNU でも失敗する) では確かめずに終える。
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "robust_getcwd_matches_getcwd が子プロセスで実行する"]
    fn robust_getcwd_in_child() {
        if std::env::var_os(CHILD_ENV).is_none() {
            return;
        }
        let expected = std::fs::canonicalize(".").unwrap();
        match robust::getcwd() {
            Ok(wd) => assert_eq!(wd, osstr::to_bytes(expected.as_os_str()).into_owned()),
            Err(msg) if msg.contains("Permission denied") => {
                eprintln!("skipped: {msg}");
            }
            Err(msg) => panic!("{msg}"),
        }
    }

    #[test]
    fn logical_name_validation() {
        for ok in ["/", "/a", "/a/b", "/a/.b", "/a/..b", "/.a", "//a", "/a/b/"] {
            assert!(is_valid_logical_name(ok.as_bytes()), "{ok}");
        }
        for ng in [
            "", "a", "./a", "/.", "/..", "/a/.", "/a/./b", "/a/../b", "/a/..", "/a/.b/..",
        ] {
            assert!(!is_valid_logical_name(ng.as_bytes()), "{ng}");
        }
    }
}
