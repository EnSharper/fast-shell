//! `mv` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `mv` の出力に合わせている。すべてのテストはテストごとに作る
//! 一時ディレクトリの中で、相対名だけを使って実行する (別のファイルシステムへの移動のテストだけ
//! `/dev/shm` の下にも一時ディレクトリを作る)。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_mv");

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

fn temp_dir_in(parent: &Path, name: &str) -> TempDir {
    let dir = parent.join(format!("fsh-mv-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    TempDir(dir)
}

fn temp_dir(name: &str) -> TempDir {
    temp_dir_in(&std::env::temp_dir(), name)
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

fn run_with_input(dir: &Path, args: &[&str], input: &[u8]) -> (String, String, i32) {
    use std::io::Write;
    let mut child = command(dir, args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // mv は標準入力を読まずに終わることがある (`-if` など) ので、書き込みの失敗 (EPIPE) は無視する
    let _ = child.stdin.take().unwrap().write_all(input);
    result(child.wait_with_output().unwrap())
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

/// 理由が OS のエラー文になるエラー。Unix では `prefix` と GNU の理由 (`reason`) まで比べ、
/// それ以外 (Windows のエラー文は異なる) では `prefix` で始まることと終了コードだけ比べる。
#[track_caller]
fn assert_fail_os(got: (String, String, i32), prefix: &str, reason: &str) {
    if cfg!(unix) {
        assert_eq!(got, fail(&format!("{prefix}{reason}\n")));
    } else {
        assert_eq!((got.0.as_str(), got.2), ("", 1), "{got:?}");
        assert!(got.1.starts_with(prefix), "{got:?}");
    }
}

const TRY: &str = "Try 'mv --help' for more information.\n";

fn read(p: impl AsRef<Path>) -> String {
    fs::read_to_string(p).unwrap()
}

#[test]
fn renames_files_and_directories() {
    let d = temp_dir("rename");
    fs::write(d.join("a"), "A").unwrap();
    fs::create_dir(d.join("d")).unwrap();
    assert_eq!(run_in(&d, &["-v", "a", "b"]), ok("renamed 'a' -> 'b'\n"));
    assert!(!d.join("a").exists());
    assert_eq!(read(d.join("b")), "A");
    // 最後のオペランドがディレクトリならその中へ
    assert_eq!(run_in(&d, &["-v", "b", "d"]), ok("renamed 'b' -> 'd/b'\n"));
    assert_eq!(run_in(&d, &["d", "e"]), ok(""));
    assert_eq!(read(d.join("e/b")), "A");
    // 既存のファイルは置き換える
    fs::write(d.join("x"), "X").unwrap();
    assert_eq!(run_in(&d, &["x", "e/b"]), ok(""));
    assert_eq!(read(d.join("e/b")), "X");
}

#[test]
fn usage_errors() {
    let d = temp_dir("usage");
    fs::write(d.join("a"), "").unwrap();
    fs::write(d.join("b"), "").unwrap();
    assert_eq!(
        run_in(&d, &[]),
        fail(&format!("mv: missing file operand\n{TRY}"))
    );
    assert_eq!(
        run_in(&d, &["a"]),
        fail(&format!(
            "mv: missing destination file operand after 'a'\n{TRY}"
        ))
    );
    assert_eq!(
        run_in(&d, &["-T", "a", "b", "c"]),
        fail(&format!("mv: extra operand 'c'\n{TRY}"))
    );
    assert_eq!(
        run_in(&d, &["-t", "d", "-T", "a"]),
        fail("mv: cannot combine --target-directory (-t) and --no-target-directory (-T)\n")
    );
    assert_eq!(
        run_in(&d, &["-t", "d", "-t", "e", "a"]),
        fail("mv: multiple target directories specified\n")
    );
    assert_eq!(
        run_in(&d, &["-bn", "a", "b"]),
        fail(&format!(
            "mv: options --backup and --no-clobber are mutually exclusive\n{TRY}"
        ))
    );
    assert_eq!(
        run_in(&d, &["--update=bad", "a", "b"]),
        fail(&format!(
            "mv: invalid argument 'bad' for '--update'\nValid arguments are:\n  - 'all'\n  - 'none'\n  - 'older'\n{TRY}"
        ))
    );
    assert_eq!(
        run_in(&d, &["--backup=bad", "a", "b"]),
        fail(&format!(
            "mv: invalid argument 'bad' for 'backup type'\nValid arguments are:\n  - 'none', 'off'\n  - 'simple', 'never'\n  - 'existing', 'nil'\n  - 'numbered', 't'\n{TRY}"
        ))
    );
    assert_eq!(
        run_in(&d, &["-k", "a", "b"]),
        fail(&format!("mv: invalid option -- 'k'\n{TRY}"))
    );
    assert_eq!(
        run_in(&d, &["--context=x", "a", "b"]),
        fail(&format!(
            "mv: option '--context' doesn't allow an argument\n{TRY}"
        ))
    );
    // 何も変えていない
    assert!(d.join("a").exists() && d.join("b").exists());
}

#[test]
fn target_errors() {
    let d = temp_dir("target");
    fs::write(d.join("a"), "").unwrap();
    fs::write(d.join("b"), "").unwrap();
    assert_fail_os(
        run_in(&d, &["a", "b", "c"]),
        "mv: target 'c': ",
        "No such file or directory",
    );
    assert_fail_os(
        run_in(&d, &["a", "b", "b"]),
        "mv: target 'b': ",
        "Not a directory",
    );
    assert_fail_os(
        run_in(&d, &["-t", "nosuch", "a"]),
        "mv: target directory 'nosuch': ",
        "No such file or directory",
    );
    assert_fail_os(
        run_in(&d, &["-t", "a", "b"]),
        "mv: target directory 'a': ",
        "Not a directory",
    );
    assert_fail_os(
        run_in(&d, &["nosuch", "x"]),
        "mv: cannot stat 'nosuch': ",
        "No such file or directory",
    );
    // 末尾の `/` の扱いは OS による
    if cfg!(unix) {
        assert_eq!(
            run_in(&d, &["a", "b/"]),
            fail("mv: cannot stat 'b/': Not a directory\n")
        );
    }
}

#[test]
fn directory_errors() {
    let d = temp_dir("dirs");
    fs::create_dir_all(d.join("d/sub")).unwrap();
    fs::create_dir_all(d.join("e/d/x")).unwrap();
    fs::write(d.join("f"), "").unwrap();
    assert_eq!(
        run_in(&d, &["d", "d/sub"]),
        fail("mv: cannot move 'd' to a subdirectory of itself, 'd/sub/d'\n")
    );
    // Windows の MoveFileExW は空でないディレクトリを置き換えるとき別のエラーで失敗する
    assert_fail_os(
        run_in(&d, &["d", "e"]),
        if cfg!(unix) {
            "mv: cannot overwrite 'e/d': "
        } else {
            "mv: cannot "
        },
        "Directory not empty",
    );
    assert_eq!(
        run_in(&d, &["-T", "d", "f"]),
        fail("mv: cannot overwrite non-directory 'f' with directory 'd'\n")
    );
    assert_eq!(
        run_in(&d, &["-T", "f", "d"]),
        fail("mv: cannot overwrite directory 'd' with non-directory\n")
    );
    assert_eq!(
        run_in(&d, &["f", "f"]),
        fail("mv: 'f' and 'f' are the same file\n")
    );
    // 複数のエラーがあっても残りは処理する
    fs::write(d.join("g"), "").unwrap();
    assert_fail_os(
        run_in(&d, &["nosuch", "g", "e"]),
        "mv: cannot stat 'nosuch': ",
        "No such file or directory",
    );
    assert!(d.join("e/g").exists());
}

#[test]
fn no_clobber_update_and_interactive() {
    let d = temp_dir("noclobber");
    fs::write(d.join("a"), "A").unwrap();
    fs::write(d.join("b"), "B").unwrap();
    // 上流の 9.4 と同じく -n は置き換えずに失敗とする
    assert_eq!(
        run_in(&d, &["-n", "a", "b"]),
        fail("mv: not replacing 'b'\n")
    );
    assert_eq!(run_in(&d, &["--update=none", "a", "b"]), ok(""));
    assert_eq!(read(d.join("b")), "B");
    // GNU 9.4 は断ったら終了コード 1
    assert_eq!(
        run_with_input(&d, &["-i", "a", "b"], b"n\n"),
        fail("mv: overwrite 'b'? ")
    );
    assert_eq!(read(d.join("b")), "B");
    // 後の -f が -i を打ち消す
    assert_eq!(run_with_input(&d, &["-if", "a", "b"], b"n\n"), ok(""));
    assert_eq!(read(d.join("b")), "A");
}

#[test]
fn update_older() {
    let d = temp_dir("update");
    fs::write(d.join("old"), "old").unwrap();
    fs::write(d.join("new"), "new").unwrap();
    let past = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(946_684_800);
    fs::File::options()
        .write(true)
        .open(d.join("old"))
        .unwrap()
        .set_modified(past)
        .unwrap();
    assert_eq!(run_in(&d, &["-u", "old", "new"]), ok(""));
    assert_eq!(read(d.join("new")), "new");
    assert!(d.join("old").exists());
    assert_eq!(
        run_in(&d, &["-uv", "new", "old"]),
        ok("renamed 'new' -> 'old'\n")
    );
    assert_eq!(read(d.join("old")), "new");
}

#[test]
fn backups() {
    let d = temp_dir("backup");
    fs::write(d.join("a"), "A").unwrap();
    fs::write(d.join("b"), "B").unwrap();
    assert_eq!(
        run_in(&d, &["-bv", "a", "b"]),
        ok("renamed 'a' -> 'b' (backup: 'b~')\n")
    );
    assert_eq!(read(d.join("b~")), "B");
    fs::write(d.join("c"), "C").unwrap();
    assert_eq!(
        run_in(&d, &["--backup=t", "-v", "c", "b"]),
        ok("renamed 'c' -> 'b' (backup: 'b.~1~')\n")
    );
    assert_eq!(read(d.join("b.~1~")), "A");
    // 番号付きのバックアップがあれば -S でも番号付き (既定は existing)
    fs::write(d.join("e"), "E").unwrap();
    assert_eq!(
        run_in(&d, &["-S", ".bak", "-v", "e", "b"]),
        ok("renamed 'e' -> 'b' (backup: 'b.~2~')\n")
    );
    assert_eq!(read(d.join("b.~2~")), "C");
    fs::write(d.join("g"), "G").unwrap();
    assert_eq!(
        run_in(&d, &["--backup=simple", "-S", ".bak", "-v", "g", "b"]),
        ok("renamed 'g' -> 'b' (backup: 'b.bak')\n")
    );
    assert_eq!(read(d.join("b.bak")), "E");
    // バックアップすると元が失われる
    assert_eq!(
        run_in(&d, &["-b", "b~", "b"]),
        fail("mv: backing up 'b' might destroy source;  'b~' not moved\n")
    );
}

#[test]
fn target_directory_options() {
    let d = temp_dir("tdir");
    fs::create_dir(d.join("t")).unwrap();
    fs::create_dir(d.join("e")).unwrap();
    fs::write(d.join("a"), "").unwrap();
    fs::write(d.join("b"), "").unwrap();
    assert_eq!(
        run_in(&d, &["-v", "-t", "t", "a", "b"]),
        ok("renamed 'a' -> 't/a'\nrenamed 'b' -> 't/b'\n")
    );
    // -T: 空のディレクトリを置き換える
    assert_eq!(run_in(&d, &["-Tv", "t", "e"]), ok("renamed 't' -> 'e'\n"));
    assert!(d.join("e/a").exists() && !d.join("t").exists());
    // --strip-trailing-slashes
    assert_eq!(
        run_in(&d, &["--strip-trailing-slashes", "-v", "e/", "f/"]),
        ok("renamed 'e' -> 'f'\n")
    );
    // ディレクトリの中への移動でも元の名前から末尾の `/` を除く
    fs::create_dir_all(d.join("g/x")).unwrap();
    fs::create_dir(d.join("h")).unwrap();
    assert_eq!(
        run_in(&d, &["--strip-trailing-slashes", "-v", "g/x/", "h/"]),
        ok("renamed 'g/x' -> 'h/x'\n")
    );
}

#[test]
fn verbose_in_utf8_locale() {
    let d = temp_dir("utf8");
    fs::write(d.join("ファイル"), "").unwrap();
    let out = command(&d, &["-v", "ファイル", "x y"])
        .env("LC_ALL", "C.UTF-8")
        .output()
        .unwrap();
    assert_eq!(result(out), ok("renamed 'ファイル' -> 'x y'\n"));
}

#[test]
fn posixly_correct_operands() {
    let d = temp_dir("posix");
    fs::write(d.join("a"), "").unwrap();
    let out = command(&d, &["a", "b", "-v"])
        .env("POSIXLY_CORRECT", "1")
        .output()
        .unwrap();
    assert_fail_os(
        result(out),
        "mv: target '-v': ",
        "No such file or directory",
    );
}

#[test]
fn help_and_version() {
    let help =
        fsh_testutil::assert_help(BIN, &["--help"], "Usage: mv [OPTION]... [-T] SOURCE DEST\n");
    assert!(
        help.contains("  -n, --no-clobber             do not overwrite an existing file\n"),
        "{help}"
    );
    fsh_testutil::assert_version(BIN, &["--version"], "mv");
}

/// `/dev/shm` が一時ディレクトリと別のファイルシステムなら、その間の移動 (コピーして元を削除する)
/// を確かめる。
#[cfg(target_os = "linux")]
#[test]
fn cross_file_system_move() {
    use std::os::unix::fs::MetadataExt;
    let shm = Path::new("/dev/shm");
    let d = temp_dir("xdev");
    let Ok(meta) = fs::metadata(shm) else {
        return;
    };
    if meta.dev() == fs::metadata(&*d).unwrap().dev() {
        return;
    }
    let s = temp_dir_in(shm, "xdev");
    fs::create_dir_all(d.join("t/sub")).unwrap();
    fs::write(d.join("t/sub/f"), "F").unwrap();
    std::os::unix::fs::symlink("sub/f", d.join("t/link")).unwrap();
    fs::write(d.join("a"), "A").unwrap();
    let s_str = s.to_str().unwrap();
    let (out, err, code) = run_in(&d, &["-v", "a", s_str]);
    assert_eq!(
        (out, err, code),
        ok(&format!("copied 'a' -> '{s_str}/a'\nremoved 'a'\n"))
    );
    assert_eq!(read(s.join("a")), "A");
    assert!(!d.join("a").exists());
    // ディレクトリの木
    let (_, err, code) = run_in(&d, &["t", s_str]);
    assert_eq!((err.as_str(), code), ("", 0));
    assert!(!d.join("t").exists());
    assert_eq!(read(s.join("t/sub/f")), "F");
    assert_eq!(fs::read_link(s.join("t/link")).unwrap(), Path::new("sub/f"));
    // 戻す (作る先の既存のファイルは置き換える)
    fs::write(d.join("a"), "old").unwrap();
    let src = format!("{s_str}/a");
    assert_eq!(run_in(&d, &[&src, "a"]), ok(""));
    assert_eq!(read(d.join("a")), "A");
    assert!(!s.join("a").exists());
    // --no-copy では名前の変更の失敗で終わる
    let (_, err, code) = run_in(&d, &["--no-copy", "a", s_str]);
    assert_eq!(
        (err, code),
        (
            format!("mv: cannot move 'a' to '{s_str}/a': Invalid cross-device link\n"),
            1
        )
    );
    // 空でないディレクトリは置き換えられない
    fs::create_dir_all(d.join("t/sub")).unwrap();
    let (_, err, code) = run_in(&d, &["t", s_str]);
    assert_eq!(
        (err, code),
        (
            format!("mv: inter-device move failed: 't' to '{s_str}/t'; unable to remove target: Directory not empty\n"),
            1
        )
    );

    fs::remove_dir_all(d.join("t")).unwrap();
    fs::remove_dir_all(s.join("t")).unwrap();

    // 途中でコピーに失敗したら元を削除しない (読めないファイル。root は読めるので調べない)
    // SAFETY: geteuid は引数を取らず、失敗しない。
    if unsafe { libc::geteuid() } != 0 {
        use std::os::unix::fs::PermissionsExt;
        fs::create_dir_all(d.join("t/sub")).unwrap();
        fs::write(d.join("t/sub/f"), "F").unwrap();
        fs::write(d.join("t/u"), "U").unwrap();
        fs::set_permissions(d.join("t/u"), fs::Permissions::from_mode(0o000)).unwrap();
        let (_, err, code) = run_in(&d, &["t", s_str]);
        assert_eq!(
            (err.as_str(), code),
            ("mv: cannot open 't/u' for reading: Permission denied\n", 1)
        );
        assert_eq!(read(d.join("t/sub/f")), "F");
        assert!(d.join("t/u").exists());
        fs::set_permissions(d.join("t/u"), fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(read(d.join("t/u")), "U");
        fs::remove_dir_all(d.join("t")).unwrap();
        let _ = fs::remove_dir_all(s.join("t"));
    }

    // 書き込みの失敗 (RLIMIT_FSIZE を超える。uid に依らない) でも元を削除しない
    {
        use std::os::unix::process::CommandExt;
        fs::write(d.join("big"), vec![b'x'; 200_000]).unwrap();
        let mut cmd = command(&d, &["big", s_str]);
        // SAFETY: fork と exec の間では async-signal-safe な setrlimit・signal だけを呼ぶ
        // (メモリの確保やロックは行わない)。
        unsafe {
            cmd.pre_exec(|| {
                let lim = libc::rlimit {
                    rlim_cur: 100_000,
                    rlim_max: 100_000,
                };
                if libc::setrlimit(libc::RLIMIT_FSIZE, &lim) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::signal(libc::SIGXFSZ, libc::SIG_IGN) == libc::SIG_ERR {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let (_, err, code) = result(cmd.stdin(Stdio::null()).output().unwrap());
        assert_eq!(
            (err, code),
            (
                format!("mv: error writing '{s_str}/big': File too large\n"),
                1
            )
        );
        assert_eq!(fs::metadata(d.join("big")).unwrap().len(), 200_000);
    }
}
