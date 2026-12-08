//! 各コマンドの統合テスト (`crates/<command>/tests/`) で共有する補助関数。
//!
//! dev-dependency としてだけ使う。製品のコードからは使わない。

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

/// fast-shell の版。各コマンドはワークスペースの版を継承しているので、
/// `--version` の出力に含まれる版と一致する。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// 標準出力を UTF-8 の文字列として取り出す (UTF-8 でなければ panic する)。
pub fn stdout_of(out: &Output) -> String {
    String::from_utf8(out.stdout.clone()).unwrap()
}

/// 標準エラーを UTF-8 の文字列として取り出す (UTF-8 でなければ panic する)。
pub fn stderr_of(out: &Output) -> String {
    String::from_utf8(out.stderr.clone()).unwrap()
}

/// `dir` を空の状態で作り直して返す (前回の実行の残りは消す)。
///
/// 通常は [`workdir!`] から使う。
pub fn fresh_dir(dir: PathBuf) -> PathBuf {
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// テスト用の空の作業ディレクトリ `$CARGO_TARGET_TMPDIR/<パッケージ名>-<name>` を作り直して返す。
///
/// `CARGO_TARGET_TMPDIR` と `CARGO_PKG_NAME` は呼び出し側 (統合テスト) のものを使う。
/// 後片付けはしない (失敗したテストの中身を調べられるように残す。次回の実行で消える)。
#[macro_export]
macro_rules! workdir {
    ($name:expr) => {
        $crate::fresh_dir(
            ::std::path::Path::new(::core::env!("CARGO_TARGET_TMPDIR")).join(::std::format!(
                "{}-{}",
                ::core::env!("CARGO_PKG_NAME"),
                $name
            )),
        )
    };
}

/// コマンドの実行結果 (標準出力・標準エラーは UTF-8 の文字列にしたもの)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub stdout: String,
    pub stderr: String,
    pub code: Option<i32>,
}

impl Outcome {
    /// `Output` を文字列にする (UTF-8 でなければ panic する)。
    pub fn from_output(out: &Output) -> Self {
        Outcome {
            stdout: stdout_of(out),
            stderr: stderr_of(out),
            code: out.status.code(),
        }
    }
}

/// `bin args` を空の一時ディレクトリで実行する。
///
/// - 標準入力は `/dev/null` (Windows では NUL)。標準出力は `stdout` (`None` ならパイプ)。
/// - `LC_ALL=C` にし、`POSIXLY_CORRECT` を外す。
/// - 実行後、そのディレクトリにファイルが作られていないことを確かめてから消す。
///   失敗した (panic した) ときは、調べられるよう一時ディレクトリを残す。
pub fn run_isolated(bin: &str, args: &[&str], stdout: Option<fs::File>) -> Outcome {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "fsh-testutil-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let dir = fresh_dir(dir);
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .current_dir(&dir)
        .env("LC_ALL", "C")
        .env_remove("POSIXLY_CORRECT")
        .stdin(Stdio::null());
    if let Some(file) = stdout {
        cmd.stdout(file);
    }
    let out = cmd.output().unwrap();
    let left: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert!(left.is_empty(), "{bin} {args:?} created {left:?}");
    fs::remove_dir(&dir).unwrap();
    Outcome::from_output(&out)
}

/// `bin args` がヘルプを表示して成功することを確かめ、その出力を返す。
///
/// 終了コードが 0・標準エラーが空・標準出力が `usage` で始まることを確かめる
/// (実行のしかたは [`run_isolated`])。
pub fn assert_help(bin: &str, args: &[&str], usage: &str) -> String {
    assert_help_status(bin, args, usage, 0)
}

/// [`assert_help`] と同じだが、終了コードが `code` であることを確かめる (`false --help` など)。
pub fn assert_help_status(bin: &str, args: &[&str], usage: &str, code: i32) -> String {
    let out = run_isolated(bin, args, None);
    assert_eq!(
        (out.stderr.as_str(), out.code),
        ("", Some(code)),
        "{args:?}"
    );
    assert!(out.stdout.starts_with(usage), "{args:?}: {}", out.stdout);
    out.stdout
}

/// `bin args` が版を表示して成功することを確かめる。
///
/// 標準出力が `"<prog> (fast-shell) <版>\n"` と一致し、標準エラーが空で、
/// 終了コードが 0 であることを確かめる (実行のしかたは [`run_isolated`])。
pub fn assert_version(bin: &str, args: &[&str], prog: &str) {
    assert_version_status(bin, args, prog, 0);
}

/// [`assert_version`] と同じだが、終了コードが `code` であることを確かめる (`false --version` など)。
pub fn assert_version_status(bin: &str, args: &[&str], prog: &str, code: i32) {
    assert_eq!(
        run_isolated(bin, args, None),
        Outcome {
            stdout: version_line(prog),
            stderr: String::new(),
            code: Some(code),
        },
        "{args:?}"
    );
}

/// `--version` の出力 (`"<prog> (fast-shell) <版>\n"`)。
pub fn version_line(prog: &str) -> String {
    format!("{prog} (fast-shell) {VERSION}\n")
}

/// 書き込むと ENOSPC で失敗する `/dev/full` を書き込み用に開く。
///
/// `/dev/full` が無いシステム (macOS など) では panic するので、呼び出し側のテストは
/// `#[cfg(target_os = "linux")]` などで限定するか、[`has_dev_full`] で確かめる。
#[cfg(unix)]
pub fn dev_full() -> fs::File {
    fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap()
}

/// `/dev/full` があるか。
#[cfg(unix)]
pub fn has_dev_full() -> bool {
    std::path::Path::new("/dev/full").exists()
}

/// 標準出力を `/dev/full` にして `bin args` を実行し、GNU の close_stdout と同じく
/// `"<prog>: write error: No space left on device\n"` を表示して終了コード 1 で終わることを確かめる
/// (実行のしかたは [`run_isolated`])。
#[cfg(unix)]
pub fn assert_write_error(bin: &str, args: &[&str], prog: &str) {
    assert_write_error_status(bin, args, prog, 1);
}

/// [`assert_write_error`] と同じだが、終了コードが `code` であることを確かめる
/// (`env` の 125、`expr` の 3 など)。
#[cfg(unix)]
pub fn assert_write_error_status(bin: &str, args: &[&str], prog: &str, code: i32) {
    let out = run_isolated(bin, args, Some(dev_full()));
    assert_eq!(
        (out.stderr, out.code),
        (
            format!("{prog}: write error: No space left on device\n"),
            Some(code)
        ),
        "{args:?}"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_dir_recreates() {
        let dir = std::env::temp_dir().join(format!("fsh-testutil-self-{}", std::process::id()));
        let dir = fresh_dir(dir);
        fs::write(dir.join("f"), "x").unwrap();
        let dir = fresh_dir(dir);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn version_line_format() {
        assert_eq!(version_line("cat"), format!("cat (fast-shell) {VERSION}\n"));
    }
}
