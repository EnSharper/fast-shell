//! `install` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `install` の出力に合わせている (プログラム名は `install`)。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_install");

/// テスト用の一時ディレクトリ (テストごとに別の名前。失敗しても Drop で消す)。
struct TempDir(PathBuf);

impl TempDir {
    fn join(&self, p: impl AsRef<Path>) -> PathBuf {
        self.0.join(p)
    }
}

impl std::ops::Deref for TempDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn temp_dir(name: &str) -> TempDir {
    let dir = std::env::temp_dir().join(format!("fsh-install-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    TempDir(dir)
}

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(dir)
        .env("LC_ALL", "C")
        .env_remove("POSIXLY_CORRECT")
        .env_remove("VERSION_CONTROL")
        .env_remove("SIMPLE_BACKUP_SUFFIX");
    cmd
}

fn run_in(dir: &Path, args: &[&str]) -> (String, String, i32) {
    result(command(dir, args).stdin(Stdio::null()).output().unwrap())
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

fn fail(stderr: &str) -> (String, String, i32) {
    (String::new(), stderr.to_owned(), 1)
}

#[cfg(unix)]
fn mode(p: &Path) -> u32 {
    use std::os::unix::fs::MetadataExt;
    fs::symlink_metadata(p).unwrap().mode() & 0o7777
}

const TRY: &str = "Try 'install --help' for more information.\n";

#[test]
fn installs_a_file() {
    let d = temp_dir("file");
    fs::write(d.join("a"), "hello\n").unwrap();
    assert_eq!(run_in(&d, &["a", "b"]), ok(""));
    assert_eq!(fs::read(d.join("b")).unwrap(), b"hello\n");
    #[cfg(unix)]
    assert_eq!(mode(&d.join("b")), 0o755);
    // 既存のファイルは削除してから作る
    fs::write(d.join("a"), "x").unwrap();
    assert_eq!(
        run_in(&d, &["-v", "a", "b"]),
        ok("removed 'b'\n'a' -> 'b'\n")
    );
    assert_eq!(fs::read(d.join("b")).unwrap(), b"x");
}

#[test]
fn into_directory() {
    let d = temp_dir("dir");
    fs::write(d.join("a"), "1").unwrap();
    fs::write(d.join("b"), "2").unwrap();
    fs::create_dir(d.join("t")).unwrap();
    assert_eq!(
        run_in(&d, &["-v", "a", "b", "t"]),
        ok("'a' -> 't/a'\n'b' -> 't/b'\n")
    );
    assert_eq!(
        run_in(&d, &["-v", "-t", "t", "a"]),
        ok("removed 't/a'\n'a' -> 't/a'\n")
    );
    // コピー元のディレクトリは飛ばす
    assert_eq!(
        run_in(&d, &["t", "x"]),
        fail("install: omitting directory 't'\n")
    );
    // エラーの理由の文面は OS による (Windows では `The system cannot find ...`)
    #[cfg(unix)]
    {
        assert_eq!(
            run_in(&d, &["a", "b", "c"]),
            fail("install: target 'c': No such file or directory\n")
        );
        assert_eq!(
            run_in(&d, &["-t", "c", "a"]),
            fail("install: failed to access 'c': No such file or directory\n")
        );
    }
    #[cfg(windows)]
    {
        let (out, err, code) = run_in(&d, &["a", "b", "c"]);
        assert_eq!((out.as_str(), code), ("", 1));
        assert!(err.starts_with("install: target 'c': "), "{err}");
        let (out, err, code) = run_in(&d, &["-t", "c", "a"]);
        assert_eq!((out.as_str(), code), ("", 1));
        assert!(err.starts_with("install: failed to access 'c': "), "{err}");
    }
}

#[test]
fn usage_errors() {
    let d = temp_dir("usage");
    fs::write(d.join("a"), "").unwrap();
    assert_eq!(
        run_in(&d, &[]),
        fail(&format!("install: missing file operand\n{TRY}"))
    );
    assert_eq!(
        run_in(&d, &["a"]),
        fail(&format!(
            "install: missing destination file operand after 'a'\n{TRY}"
        ))
    );
    assert_eq!(
        run_in(&d, &["-T", "a", "b", "c"]),
        fail(&format!("install: extra operand 'c'\n{TRY}"))
    );
    assert_eq!(
        run_in(&d, &["-t", "x", "-T", "a"]),
        fail("install: cannot combine --target-directory (-t) and --no-target-directory (-T)\n")
    );
    assert_eq!(
        run_in(&d, &["-t", "x", "-t", "y", "a"]),
        fail("install: multiple target directories specified\n")
    );
    assert_eq!(
        run_in(&d, &["-ds", "x"]),
        fail("install: the strip option may not be used when installing a directory\n")
    );
    assert_eq!(
        run_in(&d, &["-d", "-t", "x", "y"]),
        fail("install: target directory not allowed when installing a directory\n")
    );
    assert_eq!(
        run_in(&d, &["-Cp", "a", "b"]),
        fail(&format!(
            "install: options --compare (-C) and --preserve-timestamps are mutually exclusive\n{TRY}"
        ))
    );
    assert_eq!(
        run_in(&d, &["-Cs", "a", "b"]),
        fail(&format!(
            "install: options --compare (-C) and --strip are mutually exclusive\n{TRY}"
        ))
    );
    assert_eq!(
        run_in(&d, &["-m", "x", "a", "b"]),
        fail("install: invalid mode 'x'\n")
    );
    assert_eq!(
        run_in(&d, &["--backup=bogus", "a", "b"]),
        fail(&format!(
            "install: invalid argument 'bogus' for 'backup type'\n\
             Valid arguments are:\n  \
             - 'none', 'off'\n  \
             - 'simple', 'never'\n  \
             - 'existing', 'nil'\n  \
             - 'numbered', 't'\n{TRY}"
        ))
    );
    assert_eq!(
        run_in(&d, &["-o", "no-such-user-xyz", "a", "b"]),
        fail("install: invalid user 'no-such-user-xyz'\n")
    );
    assert_eq!(
        run_in(&d, &["-g", "no-such-group-xyz", "a", "b"]),
        fail("install: invalid group 'no-such-group-xyz'\n")
    );
}

#[test]
fn warnings() {
    let d = temp_dir("warn");
    fs::write(d.join("a"), "").unwrap();
    assert_eq!(
        run_in(&d, &["--strip-program=x", "a", "b"]),
        (
            String::new(),
            "install: WARNING: ignoring --strip-program option as -s option was not specified\n"
                .to_owned(),
            0
        )
    );
    assert_eq!(
        run_in(&d, &["--preserve-context", "--context=x", "-Z", "a", "c"]),
        (
            String::new(),
            "install: WARNING: ignoring --preserve-context; this kernel is not SELinux-enabled\n\
             install: warning: ignoring --context; it requires an SELinux-enabled kernel\n"
                .to_owned(),
            0
        )
    );
}

#[test]
fn help_and_version() {
    fsh_testutil::assert_help(
        BIN,
        &["--help"],
        "Usage: install [OPTION]... [-T] SOURCE DEST\n",
    );
    fsh_testutil::assert_version(BIN, &["--version"], "install");
}

#[test]
fn make_directories() {
    let d = temp_dir("mkdir");
    assert_eq!(
        run_in(&d, &["-dv", "x/y/z", "x/w"]),
        ok("install: creating directory 'x'\n\
            install: creating directory 'x/y'\n\
            install: creating directory 'x/y/z'\n\
            install: creating directory 'x/w'\n")
    );
    assert!(d.join("x/y/z").is_dir());
    // 既にあれば何も表示しない
    assert_eq!(run_in(&d, &["-dv", "x/y"]), ok(""));
    fs::write(d.join("f"), "").unwrap();
    #[cfg(windows)]
    {
        let (out, err, code) = run_in(&d, &["-d", "f"]);
        assert_eq!((out.as_str(), code), ("", 1));
        assert!(
            err.starts_with("install: cannot create directory 'f': "),
            "{err}"
        );
    }
    #[cfg(unix)]
    {
        // エラーの理由の文面は OS による
        assert_eq!(
            run_in(&d, &["-d", "f"]),
            fail("install: cannot create directory 'f': File exists\n")
        );
        assert_eq!(
            run_in(&d, &["-d", "f/g/h"]),
            fail("install: cannot create directory 'f': Not a directory\n")
        );
        assert_eq!(run_in(&d, &["-d", "-m", "700", "x/y"]), ok(""));
        assert_eq!(mode(&d.join("x/y")), 0o700);
        assert_eq!(mode(&d.join("x")), 0o755);
        assert_eq!(run_in(&d, &["-d", "-m", "u=rwx,g=s", "s"]), ok(""));
        assert_eq!(mode(&d.join("s")), 0o2700);
    }
}

#[test]
fn make_leading_directories() {
    let d = temp_dir("leading");
    fs::write(d.join("a"), "1").unwrap();
    assert_eq!(
        run_in(&d, &["-Dv", "a", "x/y/z"]),
        ok("install: creating directory 'x'\n\
            install: creating directory 'x/y'\n\
            'a' -> 'x/y/z'\n")
    );
    assert_eq!(fs::read(d.join("x/y/z")).unwrap(), b"1");
    assert_eq!(
        run_in(&d, &["-Dv", "-t", "p/q", "a"]),
        ok("install: creating directory 'p'\n\
            install: creating directory 'p/q'\n\
            'a' -> 'p/q/a'\n")
    );
    #[cfg(unix)]
    {
        assert_eq!(
            run_in(&d, &["-D", "a", "a/b/c"]),
            fail("install: cannot create directory 'a': Not a directory\n")
        );
        assert_eq!(
            run_in(&d, &["-D", "-t", "a/b", "a"]),
            fail("install: failed to access 'a/b': Not a directory\n")
        );
    }
}

#[cfg(unix)]
#[test]
fn modes() {
    let d = temp_dir("modes");
    fs::write(d.join("a"), "1").unwrap();
    for (m, want) in [
        ("644", 0o644),
        ("u=rw,go=r", 0o644),
        ("+x", 0o111),
        ("4755", 0o4755),
        ("a=rX", 0o444),
    ] {
        assert_eq!(run_in(&d, &["-m", m, "a", "b"]), ok(""), "{m}");
        assert_eq!(mode(&d.join("b")), want, "{m}");
    }
}

#[test]
fn backups() {
    let d = temp_dir("backup");
    fs::write(d.join("a"), "new").unwrap();
    fs::write(d.join("b"), "old").unwrap();
    assert_eq!(
        run_in(&d, &["-bv", "a", "b"]),
        ok("'a' -> 'b' (backup: 'b~')\n")
    );
    assert_eq!(fs::read(d.join("b~")).unwrap(), b"old");
    assert_eq!(
        run_in(&d, &["--backup=numbered", "-v", "a", "b"]),
        ok("'a' -> 'b' (backup: 'b.~1~')\n")
    );
    // -S だけなら既定は existing (番号付きのバックアップがあれば番号付き)
    assert_eq!(
        run_in(&d, &["-S", ".bak", "-v", "a", "b"]),
        ok("'a' -> 'b' (backup: 'b.~2~')\n")
    );
    fs::write(d.join("c"), "old").unwrap();
    assert_eq!(
        run_in(&d, &["-S", ".bak", "-v", "a", "c"]),
        ok("'a' -> 'c' (backup: 'c.bak')\n")
    );
}

#[cfg(unix)]
#[test]
fn compare() {
    use std::os::unix::fs::MetadataExt;
    let d = temp_dir("compare");
    fs::write(d.join("a"), "same").unwrap();
    assert_eq!(run_in(&d, &["a", "b"]), ok(""));
    let ino = fs::metadata(d.join("b")).unwrap().ino();
    // 内容・所有者・モードが同じならコピーしない (i ノードが変わらない)
    assert_eq!(run_in(&d, &["-Cv", "a", "b"]), ok(""));
    assert_eq!(fs::metadata(d.join("b")).unwrap().ino(), ino);
    // モードが違えばコピーする
    assert_eq!(
        run_in(&d, &["-Cv", "-m", "644", "a", "b"]),
        ok("removed 'b'\n'a' -> 'b'\n")
    );
    // 内容が違えばコピーする
    fs::write(d.join("a"), "diff").unwrap();
    assert_eq!(
        run_in(&d, &["-Cv", "-m", "644", "a", "b"]),
        ok("removed 'b'\n'a' -> 'b'\n")
    );
    assert_eq!(fs::read(d.join("b")).unwrap(), b"diff");
    assert_eq!(
        run_in(&d, &["-C", "-m", "4755", "a", "b"]),
        (
            String::new(),
            "install: the --compare (-C) option is ignored when you specify a mode with \
             non-permission bits\n"
                .to_owned(),
            0
        )
    );
}

#[cfg(unix)]
#[test]
fn preserve_timestamps() {
    use std::os::unix::fs::MetadataExt;
    let d = temp_dir("times");
    fs::write(d.join("a"), "1").unwrap();
    let t = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    fs::File::options()
        .write(true)
        .open(d.join("a"))
        .unwrap()
        .set_modified(t)
        .unwrap();
    assert_eq!(run_in(&d, &["-p", "a", "b"]), ok(""));
    assert_eq!(fs::metadata(d.join("b")).unwrap().mtime(), 1_000_000_000);
    assert_eq!(run_in(&d, &["a", "c"]), ok(""));
    assert_ne!(fs::metadata(d.join("c")).unwrap().mtime(), 1_000_000_000);
    assert_eq!(
        run_in(&d, &["-p", "nonexist", "c"]),
        fail("install: cannot stat 'nonexist': No such file or directory\n")
    );
}

#[cfg(unix)]
#[test]
fn strip_program() {
    let d = temp_dir("strip");
    fs::write(d.join("a"), "1").unwrap();
    assert_eq!(
        run_in(&d, &["-s", "--strip-program=true", "a", "b"]),
        ok("")
    );
    assert!(d.join("b").exists());
    // strip が失敗したら作ったファイルを消す
    assert_eq!(
        run_in(&d, &["-s", "--strip-program=false", "a", "c"]),
        fail("install: strip process terminated abnormally\n")
    );
    assert!(!d.join("c").exists());
    assert_eq!(
        run_in(&d, &["-s", "--strip-program=./no-such-strip", "a", "c"]),
        fail(
            "install: cannot run './no-such-strip': No such file or directory\n\
             install: strip process terminated abnormally\n"
        )
    );
    // `-` で始まる名前には `./` を付けて渡す
    write_script(&d.join("s.sh"), "#!/bin/sh\necho \"$1\"\n");
    assert_eq!(
        run_script(&d, &["-s", "--strip-program=./s.sh", "a", "--", "-x"]),
        ok("./-x\n")
    );
}

#[cfg(unix)]
#[test]
fn numeric_owner_and_group() {
    let d = temp_dir("owner");
    fs::write(d.join("a"), "1").unwrap();
    assert_eq!(
        run_in(&d, &["-o", "-1", "a", "b"]),
        fail("install: invalid user '-1'\n")
    );
    assert_eq!(
        run_in(&d, &["-g", "4294967296", "a", "b"]),
        fail("install: invalid group '4294967296'\n")
    );
    // 自分の ID への変更は一般ユーザーでも成功する
    let (uid, gid) = own_ids(&d);
    assert_eq!(run_in(&d, &["-o", &uid, "-g", &gid, "a", "b"]), ok(""));
}

/// 自分の UID・GID (自分で作ったファイルの所有者から得る)。
#[cfg(unix)]
fn own_ids(d: &Path) -> (String, String) {
    use std::os::unix::fs::MetadataExt;
    fs::write(d.join("ids"), "").unwrap();
    let m = fs::metadata(d.join("ids")).unwrap();
    (m.uid().to_string(), m.gid().to_string())
}

#[cfg(unix)]
#[test]
fn write_error() {
    let d = temp_dir("full");
    fs::write(d.join("a"), "1").unwrap();
    let Ok(full) = fs::File::options().write(true).open("/dev/full") else {
        return;
    };
    let out = command(&d, &["-v", "a", "b"])
        .stdout(full)
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "install: write error: No space left on device\n"
    );
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn leading_directories_with_failing_first_file() {
    let d = temp_dir("leading-fail");
    fs::write(d.join("a"), "1").unwrap();
    // 最初のファイルで失敗しても、作ったディレクトリに残りをインストールする
    let (out, err, code) = run_in(&d, &["-Dv", "-t", "x/y", "nonexist", "a"]);
    assert_eq!(
        out,
        "install: creating directory 'x'\n\
         install: creating directory 'x/y'\n\
         'a' -> 'x/y/a'\n"
    );
    assert!(
        err.starts_with("install: cannot stat 'nonexist': "),
        "{err}"
    );
    assert_eq!(code, 1);
    assert_eq!(fs::read(d.join("x/y/a")).unwrap(), b"1");
}

#[cfg(target_os = "linux")]
#[test]
fn debug_output() {
    let d = temp_dir("debug");
    fs::write(d.join("a"), "1").unwrap();
    let (out, err, code) = run_in(&d, &["--debug", "a", "b"]);
    let mut lines = out.lines();
    assert_eq!(lines.next(), Some("'a' -> 'b'"));
    assert!(lines.next().unwrap().starts_with("copy offload: "), "{out}");
    assert_eq!((err.as_str(), code), ("", 0));
}

#[cfg(unix)]
#[test]
fn directory_owner_and_group() {
    use std::os::unix::fs::MetadataExt;
    let d = temp_dir("dir-owner");
    let (uid, gid) = own_ids(&d);
    assert_eq!(
        run_in(
            &d,
            &["-dv", "-o", &uid, "-g", &gid, "-m", "750", "x/y", "x"]
        ),
        ok("install: creating directory 'x'\ninstall: creating directory 'x/y'\n")
    );
    for p in ["x", "x/y"] {
        let m = fs::metadata(d.join(p)).unwrap();
        assert_eq!(
            (m.uid().to_string(), m.gid().to_string()),
            (uid.clone(), gid.clone())
        );
        assert_eq!(m.mode() & 0o7777, 0o750, "{p}");
    }
}

/// 既存のディレクトリへのシンボリックリンクは辿る (GNU と同じ)。
#[cfg(unix)]
#[test]
fn symlink_to_existing_directory() {
    let d = temp_dir("dir-link");
    fs::create_dir(d.join("real")).unwrap();
    std::os::unix::fs::symlink("real", d.join("l")).unwrap();
    assert_eq!(run_in(&d, &["-d", "-m", "700", "l"]), ok(""));
    assert_eq!(mode(&d.join("real")), 0o700);
    assert_eq!(
        run_in(&d, &["-dv", "l/n/m"]),
        ok("install: creating directory 'l/n'\ninstall: creating directory 'l/n/m'\n")
    );
    assert!(d.join("real/n/m").is_dir());
    fs::write(d.join("f"), "").unwrap();
    std::os::unix::fs::symlink("f", d.join("lf")).unwrap();
    let before = mode(&d.join("f"));
    assert_eq!(
        run_in(&d, &["-d", "lf"]),
        fail("install: cannot create directory 'lf': File exists\n")
    );
    // 通常のファイルへのリンクの先は変えない
    assert_eq!(mode(&d.join("f")), before);
}

/// `SIGCHLD` が無視された状態で起動しても、strip の終了を待てる (GNU と同じく既定に戻す)。
#[cfg(unix)]
#[test]
fn strip_with_sigchld_ignored() {
    use std::os::unix::process::CommandExt;
    let d = temp_dir("sigchld");
    fs::write(d.join("a"), "1").unwrap();
    let mut cmd = command(&d, &["-s", "--strip-program=true", "a", "b"]);
    // SAFETY: 子プロセスで exec の前に呼ぶ。signal は非同期シグナル安全な関数。
    unsafe {
        cmd.pre_exec(|| {
            libc::signal(libc::SIGCHLD, libc::SIG_IGN);
            Ok(())
        });
    }
    let r = result(cmd.stdin(Stdio::null()).output().unwrap());
    assert_eq!(r, ok(""));
    assert!(d.join("b").exists());
}

/// シバンの無い strip のプログラムは /bin/sh で実行する (`execvp` と同じ)。
#[cfg(unix)]
#[test]
fn strip_program_without_shebang() {
    let d = temp_dir("noshebang");
    fs::write(d.join("a"), "1").unwrap();
    write_script(&d.join("ns"), "echo \"ns $1\"\n");
    assert_eq!(
        run_script(&d, &["-s", "--strip-program=./ns", "a", "b"]),
        ok("ns b\n")
    );
    assert!(d.join("b").exists());
}

/// 実行できるスクリプトを書く (別の名前で書いて閉じてから名前を変える)。
#[cfg(unix)]
fn write_script(path: &Path, content: &str) {
    use std::os::unix::fs::PermissionsExt;
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, content).unwrap();
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755)).unwrap();
    fs::rename(&tmp, path).unwrap();
}

/// テストで書いたスクリプトを strip として実行する。並行する他のテストが子プロセスを作る間は
/// 書き込みの記述子が子に残り、実行が `ETXTBSY` で失敗しうるので、そのときは数回やり直す。
#[cfg(unix)]
fn run_script(dir: &Path, args: &[&str]) -> (String, String, i32) {
    let mut r = run_in(dir, args);
    for _ in 0..10 {
        if !r.1.contains("Text file busy") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        r = run_in(dir, args);
    }
    r
}

/// 更新時刻が 2038 年より後の項目 (32bit の glibc の `time_t` が 32 ビットの版の `stat` は `EOVERFLOW` に
/// なる)。
#[cfg(unix)]
#[test]
fn mtime_after_2038() {
    let dir = temp_dir("y2038");
    fs::create_dir(dir.join("d")).unwrap();
    let far = std::time::UNIX_EPOCH + std::time::Duration::from_secs(2_300_000_000);
    std::fs::File::open(dir.join("d"))
        .unwrap()
        .set_modified(far)
        .unwrap();
    assert_eq!(run_in(&dir, &["-d", "-m", "700", "d"]), ok(""));
}
