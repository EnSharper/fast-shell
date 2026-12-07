//! `ln` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `ln` の出力に合わせている。

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_ln");

/// テスト用の一時ディレクトリ (テストごとに別の名前)。
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fsh-ln-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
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

#[cfg(unix)]
fn run_with_input(dir: &Path, args: &[&str], input: &[u8]) -> (String, String, i32) {
    use std::io::Write;
    let mut child = command(dir, args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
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

/// エラー番号 `code` の OS のエラー文 (本体と同じく `fsh_common::io_error_message` で作る)。
fn os_error(code: i32) -> String {
    fsh_common::io_error_message(&std::io::Error::from_raw_os_error(code))
}

/// 存在しないファイルのエラー文 (`ENOENT`。Windows では ERROR_FILE_NOT_FOUND。どちらも 2)。
fn enoent() -> String {
    os_error(2)
}

/// 既にあるファイルのエラー文 (`EEXIST`)。
#[cfg(unix)]
fn eexist() -> String {
    os_error(17)
}

/// 既にあるファイルのエラー文 (ERROR_ALREADY_EXISTS)。
#[cfg(windows)]
fn eexist() -> String {
    os_error(183)
}

fn write(path: &Path, data: &str) {
    std::fs::write(path, data).unwrap();
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn usage_errors() {
    let dir = temp_dir("usage");
    write(&dir.join("a"), "A");
    let try_help = "Try 'ln --help' for more information.\n";
    let cases: [(&[&str], &str); 7] = [
        (&[], "ln: missing file operand"),
        (
            &["-T", "a"],
            "ln: missing destination file operand after 'a'",
        ),
        (&["-T", "a", "b", "c"], "ln: extra operand 'c'"),
        (&["-x"], "ln: invalid option -- 'x'"),
        (&["-b=x", "a"], "ln: invalid option -- '='"),
        (&["--foo", "--help"], "ln: unrecognized option '--foo'"),
        (&["-t"], "ln: option requires an argument -- 't'"),
    ];
    for (args, msg) in cases {
        assert_eq!(
            run_in(&dir, args),
            fail(&format!("{msg}\n{try_help}")),
            "{args:?}"
        );
    }
    let fatal: [(&[&str], String); 6] = [
        (
            &["-r", "a", "z"],
            "ln: cannot do --relative without --symbolic\n".to_owned(),
        ),
        (
            &["-t", ".", "-T", "a"],
            "ln: cannot combine --target-directory and --no-target-directory\n".to_owned(),
        ),
        (
            &["-t", "nonex", "a"],
            format!("ln: failed to access 'nonex': {}\n", enoent()),
        ),
        (
            &["-t", "a", "a"],
            "ln: target 'a' is not a directory\n".to_owned(),
        ),
        (
            &["-t", ".", "-t", ".", "a"],
            "ln: multiple target directories specified\n".to_owned(),
        ),
        (
            &["a", "a", "nonex"],
            format!("ln: target 'nonex': {}\n", enoent()),
        ),
    ];
    for (args, msg) in fatal {
        assert_eq!(run_in(&dir, args), fail(&msg), "{args:?}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn backup_type_errors() {
    let dir = temp_dir("backup-type");
    write(&dir.join("a"), "A");
    let valid = "Valid arguments are:\n  - 'none', 'off'\n  - 'simple', 'never'\n  \
                 - 'existing', 'nil'\n  - 'numbered', 't'\n\
                 Try 'ln --help' for more information.\n";
    assert_eq!(
        run_in(&dir, &["--backup=foo", "a", "b"]),
        fail(&format!(
            "ln: invalid argument 'foo' for 'backup type'\n{valid}"
        ))
    );
    let out = command(&dir, &["-b", "a", "c"])
        .env("VERSION_CONTROL", "bar")
        .output()
        .unwrap();
    assert_eq!(
        result(out),
        fail(&format!(
            "ln: invalid argument 'bar' for '$VERSION_CONTROL'\n{valid}"
        ))
    );
    // GNU と同じく、2 つのオペランドのリンクは方式の解釈より先に作る
    assert!(dir.join("b").exists() && dir.join("c").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn help_and_version() {
    let dir = temp_dir("help");
    let (out, err, code) = run_in(&dir, &["a", "--help", "--foo"]);
    assert!(out.starts_with("Usage: ln [OPTION]... [-T] TARGET LINK_NAME\n"));
    assert!(
        out.contains("\n  -s, --symbolic              make symbolic links instead of hard links\n")
    );
    assert_eq!((err.as_str(), code), ("", 0));
    let (out, _, code) = run_in(&dir, &["--vers"]);
    assert!(out.starts_with("ln (fast-shell) "));
    assert_eq!(code, 0);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn links_and_verbose() {
    use std::os::unix::fs::MetadataExt;
    let dir = temp_dir("links");
    write(&dir.join("a"), "A");
    write(&dir.join("b"), "B");
    std::fs::create_dir(dir.join("d")).unwrap();
    std::os::unix::fs::symlink("d", dir.join("sd")).unwrap();
    assert_eq!(run_in(&dir, &["-v", "a", "z"]), ok("'z' => 'a'\n"));
    let ino = |p: &str| std::fs::symlink_metadata(dir.join(p)).unwrap().ino();
    assert_eq!(ino("a"), ino("z"));
    assert_eq!(run_in(&dir, &["-sv", "a", "y"]), ok("'y' -> 'a'\n"));
    assert_eq!(std::fs::read_link(dir.join("y")).unwrap(), Path::new("a"));
    assert_eq!(run_in(&dir, &["-fv", "a", "b"]), ok("'b' => 'a'\n"));
    assert_eq!(ino("a"), ino("b"));
    assert_eq!(
        run_in(&dir, &["-sfbv", "a", "y"]),
        ok("'y~' ~ 'y' -> 'a'\n")
    );
    assert_eq!(
        run_in(&dir, &["-t", "d", "-v", "a", "b"]),
        ok("'d/a' => 'a'\n'd/b' => 'b'\n")
    );
    // ディレクトリへのシンボリックリンクはディレクトリとして扱う (-n なら置き換える)
    assert_eq!(
        run_in(&dir, &["-sv", "a", "sd"]),
        fail(&format!(
            "ln: failed to create symbolic link 'sd/a': {}\n",
            eexist()
        ))
    );
    assert_eq!(run_in(&dir, &["-nsfv", "a", "sd"]), ok("'sd' -> 'a'\n"));
    assert_eq!(std::fs::read_link(dir.join("sd")).unwrap(), Path::new("a"));
    // 現在のディレクトリへの作成
    std::fs::create_dir(dir.join("e")).unwrap();
    assert_eq!(
        run_in(&dir.join("e"), &["-sv", "../a"]),
        ok("'./a' -> '../a'\n")
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ハードリンクの作成・置き換え・エラー (Windows でも特権なしで作れる)。
#[test]
fn hard_links() {
    let dir = temp_dir("hard");
    write(&dir.join("a"), "A");
    write(&dir.join("b"), "B");
    std::fs::create_dir(dir.join("d")).unwrap();
    assert_eq!(run_in(&dir, &["-v", "a", "z"]), ok("'z' => 'a'\n"));
    assert_eq!(read(&dir.join("z")), "A");
    assert_eq!(run_in(&dir, &["-fv", "a", "b"]), ok("'b' => 'a'\n"));
    assert_eq!(read(&dir.join("b")), "A");
    // 置き換えに使った一時的な名前 (CuXXXXXX) は残らない
    let names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert!(names.iter().all(|n| !n.starts_with("Cu")), "{names:?}");
    assert_eq!(run_in(&dir, &["-t", "d", "a", "b"]), ok(""));
    assert_eq!(read(&dir.join("d/b")), "A");
    let cases: [(&[&str], String); 5] = [
        (
            &["d", "q"],
            "ln: d: hard link not allowed for directory\n".to_owned(),
        ),
        (
            &["a", "a"],
            format!("ln: failed to create hard link 'a': {}\n", eexist()),
        ),
        (
            &["-f", "a", "a"],
            "ln: 'a' and 'a' are the same file\n".to_owned(),
        ),
        (
            &["nonex", "z"],
            format!("ln: failed to access 'nonex': {}\n", enoent()),
        ),
        (
            &["-fT", "a", "d"],
            "ln: d: cannot overwrite directory\n".to_owned(),
        ),
    ];
    for (args, msg) in cases {
        assert_eq!(run_in(&dir, args), fail(&msg), "{args:?}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Windows: ディレクトリへのシンボリックリンクを -n -f で置き換える (シンボリックリンクを
/// 作る権限が無ければ飛ばす)。
#[cfg(windows)]
#[test]
fn replace_dir_symlink() {
    let dir = temp_dir("dir-symlink");
    write(&dir.join("a"), "A");
    std::fs::create_dir(dir.join("d")).unwrap();
    if std::os::windows::fs::symlink_dir("d", dir.join("dl")).is_err() {
        std::fs::remove_dir_all(&dir).unwrap();
        return;
    }
    assert_eq!(run_in(&dir, &["-snfv", "a", "dl"]), ok("'dl' -> 'a'\n"));
    assert_eq!(std::fs::read_link(dir.join("dl")).unwrap(), Path::new("a"));
    assert_eq!(read(&dir.join("dl")), "A");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 32bit の glibc でも 2 GiB 以上のファイルを扱える (LFS の fstatat64・readdir64)。
#[cfg(target_os = "linux")]
#[test]
fn large_files() {
    let dir = temp_dir("large");
    write(&dir.join("small"), "S");
    for name in ["big", "big2"] {
        use std::os::unix::fs::MetadataExt;
        let f = std::fs::File::create(dir.join(name)).unwrap();
        // 疎なファイルにする (ディスクを使わない)。作れないファイルシステムでは飛ばす
        let sparse =
            f.set_len(3 << 30).is_ok() && f.metadata().is_ok_and(|m| m.blocks() * 512 < 1 << 20);
        if !sparse {
            drop(f);
            std::fs::remove_dir_all(&dir).unwrap();
            return;
        }
    }
    std::fs::create_dir(dir.join("dst")).unwrap();
    assert_eq!(run_in(&dir, &["-f", "-t", "dst", "big", "small"]), ok(""));
    assert_eq!(run_in(&dir, &["-sf", "small", "big2"]), ok(""));
    assert_eq!(
        run_in(&dir, &["-sv", "--backup=numbered", "small", "big"]),
        ok("'big.~1~' ~ 'big' -> 'small'\n")
    );
    assert_eq!(
        std::fs::metadata(dir.join("big.~1~")).unwrap().len(),
        3 << 30
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn link_errors() {
    let dir = temp_dir("errors");
    write(&dir.join("a"), "A");
    std::fs::create_dir(dir.join("d")).unwrap();
    let cases: [(&[&str], String); 6] = [
        (
            &["d", "q"],
            "ln: d: hard link not allowed for directory\n".to_owned(),
        ),
        (
            &["-s", "a", ""],
            format!("ln: failed to create symbolic link '': {}\n", enoent()),
        ),
        (
            &["a", "a"],
            format!("ln: failed to create hard link 'a': {}\n", eexist()),
        ),
        (
            &["-f", "a", "a"],
            "ln: 'a' and 'a' are the same file\n".to_owned(),
        ),
        (
            &["-sf", "a", "a"],
            "ln: 'a' and 'a' are the same file\n".to_owned(),
        ),
        (
            &["nonex", "z"],
            format!("ln: failed to access 'nonex': {}\n", enoent()),
        ),
    ];
    for (args, msg) in cases {
        assert_eq!(run_in(&dir, args), fail(&msg), "{args:?}");
    }
    // 空の値のシンボリックリンクは Linux では ENOENT (macOS の symlink(2) は作れる)
    #[cfg(target_os = "linux")]
    assert_eq!(
        run_in(&dir, &["-s", "", "e"]),
        fail(&format!(
            "ln: failed to create symbolic link 'e' -> '': {}\n",
            enoent()
        ))
    );
    assert_eq!(
        run_in(&dir, &["-fT", "a", "d"]),
        fail("ln: d: cannot overwrite directory\n")
    );
    assert_eq!(
        run_in(&dir, &["-s", "x", "nodir/y"]),
        fail(&format!(
            "ln: failed to create symbolic link 'nodir/y': {}\n",
            enoent()
        ))
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn backups() {
    let dir = temp_dir("backups");
    write(&dir.join("a"), "A");
    write(&dir.join("b"), "B");
    assert_eq!(
        run_in(&dir, &["--backup=t", "-fv", "a", "b"]),
        ok("'b.~1~' ~ 'b' => 'a'\n")
    );
    assert_eq!(read(&dir.join("b.~1~")), "B");
    write(&dir.join("b.~9~"), "9");
    assert_eq!(
        run_in(&dir, &["--backup=existing", "-v", "a", "b"]),
        ok("'b.~10~' ~ 'b' => 'a'\n")
    );
    write(&dir.join("c"), "C");
    assert_eq!(
        run_in(&dir, &["-S", ".bak", "-v", "a", "c"]),
        ok("'c.bak' ~ 'c' => 'a'\n")
    );
    write(&dir.join("e"), "E");
    let out = command(&dir, &["-bv", "a", "e"])
        .env("SIMPLE_BACKUP_SUFFIX", "+")
        .output()
        .unwrap();
    assert_eq!(result(out), ok("'e+' ~ 'e' => 'a'\n"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn dest_set_protects_new_links() {
    let dir = temp_dir("dest-set");
    for d in ["a", "b", "c"] {
        std::fs::create_dir(dir.join(d)).unwrap();
    }
    write(&dir.join("a/f"), "A");
    write(&dir.join("b/f"), "B");
    assert_eq!(
        run_in(&dir, &["-f", "a/f", "b/f", "c"]),
        fail("ln: will not overwrite just-created 'c/f' with 'b/f'\n")
    );
    assert_eq!(read(&dir.join("c/f")), "A");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn interactive() {
    let dir = temp_dir("interactive");
    write(&dir.join("a"), "A");
    write(&dir.join("b"), "B");
    assert_eq!(
        run_with_input(&dir, &["-i", "a", "b"], b"n\n"),
        fail("ln: replace 'b'? ")
    );
    assert_eq!(read(&dir.join("b")), "B");
    assert_eq!(
        run_with_input(&dir, &["-iv", "a", "b"], b"y\n"),
        ("'b' => 'a'\n".to_owned(), "ln: replace 'b'? ".to_owned(), 0)
    );
    assert_eq!(read(&dir.join("b")), "A");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn relative() {
    let dir = temp_dir("relative");
    std::fs::create_dir_all(dir.join("a/b")).unwrap();
    std::fs::create_dir(dir.join("x")).unwrap();
    write(&dir.join("a/b/f"), "F");
    std::os::unix::fs::symlink("a/b", dir.join("la")).unwrap();
    assert_eq!(
        run_in(&dir, &["-rsv", "a/b/f", "x/l"]),
        ok("'x/l' -> '../a/b/f'\n")
    );
    assert_eq!(read(&dir.join("x/l")), "F");
    // シンボリックリンクを解決してから相対パスにする
    assert_eq!(
        run_in(&dir, &["-rsv", "la/f", "x/"]),
        ok("'x/f' -> '../a/b/f'\n")
    );
    assert_eq!(
        run_in(&dir, &["-rsv", "x", "a/b/c"]),
        ok("'a/b/c' -> '../../x'\n")
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn posixly_correct() {
    let dir = temp_dir("posix");
    write(&dir.join("a"), "A");
    let out = command(&dir, &["a", "z", "-s"])
        .env("POSIXLY_CORRECT", "1")
        .output()
        .unwrap();
    assert_eq!(
        result(out),
        fail(&format!("ln: target '-s': {}\n", enoent()))
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    let dir = temp_dir("write-error");
    write(&dir.join("a"), "A");
    let full = std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap();
    let out = command(&dir, &["-v", "a", "z"])
        .stdout(full)
        .output()
        .unwrap();
    assert_eq!(
        result(out),
        fail(&format!("ln: write error: {}\n", os_error(28)))
    );
    assert!(dir.join("z").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

// 一時的な診断 (CI の Windows で確かめた後に消す)
#[cfg(windows)]
#[test]
fn diag_windows_dir_symlink() {
    use std::os::windows::fs::MetadataExt;
    let dir = temp_dir("diag");
    write(&dir.join("a"), "A");
    std::fs::create_dir(dir.join("d")).unwrap();
    let dl = dir.join("dl");
    if std::os::windows::fs::symlink_dir("d", &dl).is_err() {
        return;
    }
    let e1 = std::os::windows::fs::symlink_file("a", &dl).map_err(|e| e.raw_os_error());
    let e1h = std::fs::hard_link(dir.join("a"), &dl).map_err(|e| e.raw_os_error());
    write(&dir.join("t"), "T");
    let e2 = std::fs::rename(dir.join("t"), &dl).map_err(|e| e.raw_os_error());
    let m = std::fs::symlink_metadata(&dl).unwrap();
    let info = (m.file_type().is_symlink(), m.is_dir(), m.file_attributes());
    let e3 = std::fs::remove_dir(&dl).map_err(|e| e.raw_os_error());
    let e4 = std::fs::rename(dir.join("t"), &dl).map_err(|e| e.raw_os_error());
    let out = run_in(&dir, &["-snfv", "a", "dl"]);
    panic!("DIAG symlink={e1:?} hardlink={e1h:?} rename={e2:?} meta={info:?} remove_dir={e3:?} rename2={e4:?} ln={out:?}");
}
