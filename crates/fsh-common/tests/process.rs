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
    let s = run(|| in_child(&d, &path, "eacces")).unwrap();
    assert!(s.success(), "{s:?}");
}

/// PATH の空の要素では `./` を付けずに候補にする (glibc の execvp と同じく、シバンの無いスクリプトの
/// `$0` が `prog` になる)。macOS は OS の libc の挙動になる (下を参照)。
#[test]
fn script_in_path_empty_element() {
    let d = dir("empty");
    write(&d.join("prog0"), "printf %s \"$0\" > out\n", 0o755);
    let s = run(|| in_child(&d, ":/usr/bin:/bin", "empty")).unwrap();
    assert!(s.success(), "{s:?}");
    // macOS では posix_spawnp 自身が ENOEXEC のときに /bin/sh で実行し直し (FreeBSD 由来で、
    // execvP と同じく空の要素を `.` として扱う)、こちらの探し直しは通らない。GNU (execlp) も同じ
    // `./prog0` になる
    let want: &[u8] = if cfg!(target_vendor = "apple") {
        b"./prog0"
    } else {
        b"prog0"
    };
    assert_eq!(std::fs::read(d.join("out")).unwrap(), want);
}

/// PATH は子の環境ではなく呼び出したプロセスの PATH から探すので、`cwd` で PATH を `path` にした
/// このテストの実行ファイルを起動し、[`process_child`] で `mode` の検査をする。
fn in_child(cwd: &Path, path: &str, mode: &str) -> io::Result<ExitStatus> {
    Command::new("/bin/sh")
        .arg("-c")
        .arg(format!(
            "cd '{}' && PATH='{path}' exec '{}' --exact process_child --nocapture",
            cwd.display(),
            std::env::current_exe().unwrap().display()
        ))
        .env("FSH_PROCESS_TEST_CHILD", mode)
        .status()
}

/// [`in_child`] が起動した子のプロセスでだけ試す。
#[test]
fn process_child() {
    match std::env::var("FSH_PROCESS_TEST_CHILD").as_deref() {
        Ok("eacces") => {
            let s = run(|| Command::new("prog").arg("3").status()).unwrap();
            assert_eq!(s.code(), Some(5));
        }
        Ok("empty") => {
            let s = run(|| Command::new("prog0").status()).unwrap();
            assert!(s.success(), "{s:?}");
        }
        _ => {}
    }
}
