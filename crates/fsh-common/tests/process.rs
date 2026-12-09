//! `fsh_common::process` のうち、実行ファイルを作って試すテスト。
//!
//! `/tmp` が `noexec` の環境でも動くよう、`CARGO_TARGET_TMPDIR` (target の下) に作る
//! (単体テストではこの変数が定義されないため、結合テストにしている)。

#![cfg(unix)]

use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use fsh_common::process::{Command, ExitStatus};

/// テストごとの空のディレクトリ。
fn dir(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("fsh-process-{name}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn write(path: &Path, body: &str, mode: u32) {
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// 書いた直後の実行ファイルは、並行するテストの fork した子が書き込み用の fd を持っている間
/// `ETXTBSY` になりうるので、数回やり直す。
fn run(mut f: impl FnMut() -> io::Result<ExitStatus>) -> io::Result<ExitStatus> {
    for _ in 0..20 {
        match f() {
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            r => return r,
        }
    }
    f()
}

#[test]
fn script_without_shebang() {
    let d = dir("script");
    let path = d.join("noshebang");
    write(&path, "exit 7\n", 0o755);
    // execvp と同じく /bin/sh で実行し直す
    let s = run(|| Command::new(&path).status()).unwrap();
    assert_eq!(s.code(), Some(7));
    // execv と同じく実行し直さない
    let e = run(|| Command::new(&path).search_path(false).status())
        .err()
        .unwrap();
    assert_eq!(e.raw_os_error(), Some(libc::ENOEXEC));
}

/// PATH の中で実行できない (EACCES) 候補は飛ばし、最初に ENOEXEC になった候補を /bin/sh に渡す
/// (glibc の execvp と同じ)。引数もそのまま渡る。
#[test]
fn script_in_path_skips_eacces() {
    let d = dir("path");
    let (a, b, c) = (d.join("a"), d.join("b"), d.join("c"));
    for x in [&a, &b, &c] {
        std::fs::create_dir(x).unwrap();
    }
    write(&a.join("prog"), "exit 1\n", 0o644);
    write(&b.join("prog"), "exit $(($1 + 2))\n", 0o755);
    write(&c.join("prog"), "exit 9\n", 0o755);
    let path = format!("{}:{}:{}", a.display(), b.display(), c.display());
    // PATH は子の環境ではなく、この (テストの) プロセスの PATH から探すので、別のプロセスで試す
    let s = run(|| {
        Command::new("/bin/sh")
            .arg("-c")
            .arg(format!(
                "PATH='{path}' exec {} --exact process_child --nocapture",
                std::env::current_exe().unwrap().display()
            ))
            .env("FSH_PROCESS_TEST_CHILD", "1")
            .status()
    })
    .unwrap();
    assert!(s.success(), "{s:?}");
}

/// [`script_in_path_skips_eacces`] が起動した子のプロセスでだけ試す。
#[test]
fn process_child() {
    if std::env::var_os("FSH_PROCESS_TEST_CHILD").is_none() {
        return;
    }
    let s = run(|| Command::new("prog").arg("3").status()).unwrap();
    assert_eq!(s.code(), Some(5));
}
