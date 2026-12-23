//! `mkdir` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `mkdir` の出力に合わせている。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_mkdir");

const TRY_HELP: &str = "Try 'mkdir --help' for more information.\n";

/// テスト用の一時ディレクトリ (テストごとに別の名前)。
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fsh-mkdir-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// テストで作ったディレクトリを削除する。root でない実行でも消せるよう、Unix では先に
/// ディレクトリの権限を `u+rwx` に戻す (`-m 0` などで作ったものは読めず、中を消せないため)。
fn remove_tree(dir: &Path) {
    #[cfg(unix)]
    restore_permissions(dir);
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
fn restore_permissions(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = std::fs::symlink_metadata(dir) else {
        return;
    };
    if !meta.is_dir() {
        return;
    }
    let mode = meta.permissions().mode();
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode | 0o700));
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            restore_permissions(&entry.path());
        }
    }
}

fn run_env(dir: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(dir)
        .env("LC_ALL", "C")
        .env_remove("POSIXLY_CORRECT");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().unwrap()
}

fn run_in(dir: &Path, args: &[&str]) -> Output {
    run_env(dir, args, &[])
}

/// (標準出力, 標準エラー, 終了コード)
fn result(out: Output) -> (String, String, i32) {
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn ok(stdout: &str) -> (String, String, i32) {
    (stdout.to_owned(), String::new(), 0)
}

fn fail(stdout: &str, stderr: &str) -> (String, String, i32) {
    (stdout.to_owned(), stderr.to_owned(), 1)
}

/// エラー番号 `code` の OS のエラー文 (本体と同じく `fsh_common::io_error_message` で作る)。
#[cfg(unix)]
fn os_error(code: i32) -> String {
    fsh_common::io_error_message(&std::io::Error::from_raw_os_error(code))
}

fn is_dir(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_dir())
}

#[test]
fn usage_errors() {
    let dir = temp_dir("usage");
    let cases: [(&[&str], &str); 6] = [
        (&[], "mkdir: missing operand"),
        (&["-p", "-m", "700"], "mkdir: missing operand"),
        (&["-x", "a"], "mkdir: invalid option -- 'x'"),
        (&["a", "-m"], "mkdir: option requires an argument -- 'm'"),
        (&["--foo", "--help"], "mkdir: unrecognized option '--foo'"),
        (
            &["--ver", "a"],
            "mkdir: option '--ver' is ambiguous; possibilities: '--verbose' '--version'",
        ),
    ];
    for (args, msg) in cases {
        assert_eq!(
            result(run_in(&dir, args)),
            fail("", &format!("{msg}\n{TRY_HELP}")),
            "{args:?}"
        );
    }
    // 不正なモードはオペランドの検査の後で、何も作らない
    assert_eq!(
        result(run_in(&dir, &["-m", "foo", "a"])),
        fail("", "mkdir: invalid mode 'foo'\n")
    );
    assert_eq!(
        result(run_env(
            &dir,
            &["-m", "u=ry", "a"],
            &[("LC_ALL", "C.UTF-8")]
        )),
        fail("", "mkdir: invalid mode \u{2018}u=ry\u{2019}\n")
    );
    assert!(!dir.join("a").exists());
    // --context=CTX は警告だけ表示して続ける (解析の途中で出す)
    assert_eq!(
        result(run_in(&dir, &["--context=x"])),
        fail(
            "",
            &format!(
                "mkdir: warning: ignoring --context; it requires an SELinux/SMACK-enabled kernel\n\
                 mkdir: missing operand\n{TRY_HELP}"
            )
        )
    );
    remove_tree(&dir);
}

#[test]
fn help_and_version() {
    fsh_testutil::assert_help(
        BIN,
        &["--help", "--foo"],
        "Usage: mkdir [OPTION]... DIRECTORY...\n\
         Create the DIRECTORY(ies), if they do not already exist.\n\n",
    );
    fsh_testutil::assert_version(BIN, &["--vers"], "mkdir");
}

#[test]
fn creates_directories() {
    let dir = temp_dir("basic");
    std::fs::write(dir.join("f"), "").unwrap();
    assert_eq!(
        result(run_in(&dir, &["-v", "a", "x y", "-Z", "--context"])),
        ok("mkdir: created directory 'a'\nmkdir: created directory 'x y'\n")
    );
    assert!(is_dir(&dir.join("a")) && is_dir(&dir.join("x y")));
    // 失敗しても残りのオペランドは処理する
    #[cfg(unix)]
    assert_eq!(
        result(run_in(&dir, &["-v", "a", "n/x", "f/x", "b"])),
        fail(
            "mkdir: created directory 'b'\n",
            &format!(
                "mkdir: cannot create directory 'a': {}\n\
                 mkdir: cannot create directory 'n/x': {}\n\
                 mkdir: cannot create directory 'f/x': {}\n",
                os_error(libc::EEXIST),
                os_error(libc::ENOENT),
                os_error(libc::ENOTDIR),
            )
        )
    );
    // POSIXLY_CORRECT なら最初のオペランド以降はオペランド
    assert_eq!(
        result(run_env(&dir, &["c", "-v"], &[("POSIXLY_CORRECT", "1")])),
        ok("")
    );
    assert!(is_dir(&dir.join("-v")));
    remove_tree(&dir);
}

#[test]
fn parents() {
    let dir = temp_dir("parents");
    std::fs::write(dir.join("f"), "").unwrap();
    assert_eq!(
        result(run_in(&dir, &["-pv", "a/b/../c/./d", "a//e//"])),
        ok("mkdir: created directory 'a'\n\
            mkdir: created directory 'a/b'\n\
            mkdir: created directory 'a/b/../c'\n\
            mkdir: created directory 'a/b/../c/./d'\n\
            mkdir: created directory 'a//e//'\n")
    );
    assert!(is_dir(&dir.join("a/c/d")) && is_dir(&dir.join("a/e")));
    // 既存のディレクトリはエラーにしない
    assert_eq!(result(run_in(&dir, &["-pv", "a/c", ".", "a"])), ok(""));
    // 途中がファイルなら、その途中のディレクトリの名前でエラーにする
    #[cfg(unix)]
    assert_eq!(
        result(run_in(&dir, &["-pv", "f/x/y", "f", "g/h"])),
        fail(
            "mkdir: created directory 'g'\nmkdir: created directory 'g/h'\n",
            &format!(
                "mkdir: cannot create directory 'f': {}\n\
                 mkdir: cannot create directory 'f': {}\n",
                os_error(libc::ENOTDIR),
                os_error(libc::EEXIST),
            )
        )
    );
    remove_tree(&dir);
}

/// PATH_MAX を超える深さでも、途中のディレクトリへ移りながら作る。
#[cfg(unix)]
#[test]
fn deep_parents() {
    let dir = temp_dir("deep");
    let long: Vec<String> = (0..120)
        .map(|i| format!("{i:03}{}", "x".repeat(60)))
        .collect();
    let long = long.join("/");
    assert_eq!(result(run_in(&dir, &["-p", &long])), ok(""));
    // 作業ディレクトリを辿って確かめる
    let mut cur = dir.clone();
    for part in long.split('/').take(3) {
        cur.push(part);
        assert!(is_dir(&cur));
    }
    std::fs::remove_dir_all(&dir).unwrap_or_else(|_| {
        let _ = Command::new("rm").arg("-rf").arg(&dir).status();
    });
}

#[cfg(unix)]
fn mode_of(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

/// umask を設定してから実行する。
#[cfg(unix)]
fn run_umask(dir: &Path, umask: &str, args: &str) -> Output {
    Command::new("sh")
        .arg("-c")
        .arg(format!("umask {umask} && exec \"$0\" {args}"))
        .arg(BIN)
        .current_dir(dir)
        .env("LC_ALL", "C")
        .output()
        .unwrap()
}

/// (umask, 引数, 作られるディレクトリとそのモード)
#[cfg(unix)]
type ModeCase = (&'static str, &'static str, &'static [(&'static str, u32)]);

#[cfg(unix)]
#[test]
fn modes() {
    let dir = temp_dir("modes");
    let cases: [ModeCase; 12] = [
        ("022", "a1", &[("a1", 0o755)]),
        ("077", "a2", &[("a2", 0o700)]),
        // -m は umask に関係なく指定どおり (作成後に設定し直す)
        ("077", "-m 755 a3", &[("a3", 0o755)]),
        ("022", "-m 777 a4", &[("a4", 0o777)]),
        ("022", "-m 1777 a5", &[("a5", 0o1777)]),
        ("022", "-m 2750 a6", &[("a6", 0o2750)]),
        // 対象を省いた記号形式には umask が掛かる
        ("027", "-m +w a7", &[("a7", 0o777)]),
        ("022", "-m u=rwx,go= a8", &[("a8", 0o700)]),
        // -p の途中のディレクトリは -m の影響を受けず、所有者の書き込み・実行は必ず付く
        (
            "277",
            "-p -m 700 b/c/d",
            &[("b", 0o700), ("b/c", 0o700), ("b/c/d", 0o700)],
        ),
        ("022", "-p -m 0 e/f", &[("e", 0o755), ("e/f", 0)]),
        // 既存の親の下に特殊なビット付きで作る
        ("022", "-p -m 1777 a1/x", &[("a1/x", 0o1777)]),
        ("077", "-pm 2750 a1/y", &[("a1/y", 0o2750)]),
    ];
    for (umask, args, expect) in cases {
        let out = run_umask(&dir, umask, args);
        assert_eq!(result(out), ok(""), "{args}");
        for (name, mode) in expect {
            assert_eq!(mode_of(&dir.join(name)), *mode, "{args}: {name}");
        }
    }
    // 既存のディレクトリは -p でもモードを変えない
    let out = run_umask(&dir, "022", "-p -m 700 a1");
    assert_eq!(result(out), ok(""));
    assert_eq!(mode_of(&dir.join("a1")), 0o755);
    remove_tree(&dir);
}

/// 標準出力が閉じている・書けない場合は、作成を続けて終了コード 1。
#[cfg(unix)]
#[test]
fn write_errors() {
    let dir = temp_dir("write");
    let out = Command::new("sh")
        .arg("-c")
        .arg("exec \"$0\" -v a b >&-")
        .arg(BIN)
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(
        result(out),
        fail("", "mkdir: write error: Bad file descriptor\n")
    );
    assert!(is_dir(&dir.join("a")) && is_dir(&dir.join("b")));
    // -v が無ければ標準出力を使わない
    let out = Command::new("sh")
        .arg("-c")
        .arg("exec \"$0\" c >&-")
        .arg(BIN)
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(result(out), ok(""));
    if fsh_testutil::has_dev_full() {
        let out = Command::new("sh")
            .arg("-c")
            .arg("exec \"$0\" -v d >/dev/full")
            .arg(BIN)
            .current_dir(&dir)
            .output()
            .unwrap();
        assert_eq!(
            result(out),
            fail(
                "",
                &format!("mkdir: write error: {}\n", os_error(libc::ENOSPC))
            )
        );
    }
    remove_tree(&dir);
}

/// 作業ディレクトリが読めない (保存できない) 場合は、GNU と同じく子プロセスで処理する。
/// root は読めてしまうため、root でない場合だけ確かめる。
#[cfg(unix)]
#[test]
fn unreadable_cwd() {
    use std::os::unix::fs::PermissionsExt;
    // SAFETY: geteuid は常に成功する。
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let dir = temp_dir("cwd");
    let cw = dir.join("cw");
    std::fs::create_dir(&cw).unwrap();
    std::fs::set_permissions(&cw, std::fs::Permissions::from_mode(0o333)).unwrap();
    assert_eq!(
        result(run_in(&cw, &["-pv", "a/b", "c/d"])),
        ok("mkdir: created directory 'a'\n\
            mkdir: created directory 'a/b'\n\
            mkdir: created directory 'c'\n\
            mkdir: created directory 'c/d'\n")
    );
    assert!(is_dir(&cw.join("a/b")) && is_dir(&cw.join("c/d")));
    // 子の書き込みの失敗は、親が最後に一度だけ表示する
    if fsh_testutil::has_dev_full() {
        let out = Command::new("sh")
            .arg("-c")
            .arg("exec \"$0\" -pv x/y z/w >/dev/full")
            .arg(BIN)
            .current_dir(&cw)
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        assert_eq!(
            result(out),
            fail(
                "",
                &format!("mkdir: write error: {}\n", os_error(libc::ENOSPC))
            )
        );
    }
    remove_tree(&dir);
}

/// 更新時刻が 2038 年より後の項目 (32bit の glibc の `time_t` が 32 ビットの版の `stat` は `EOVERFLOW` に
/// なる)。
#[cfg(unix)]
#[test]
fn mtime_after_2038() {
    let dir = temp_dir("y2038");
    std::fs::create_dir(dir.join("d")).unwrap();
    let far = std::time::UNIX_EPOCH + std::time::Duration::from_secs(2_300_000_000);
    std::fs::File::open(dir.join("d"))
        .unwrap()
        .set_modified(far)
        .unwrap();
    assert_eq!(result(run_in(&dir, &["-m", "700", "-p", "d"])), ok(""));
}
