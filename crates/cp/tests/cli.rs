//! `cp` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 (上流) の `cp` の出力に合わせている。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_cp");

/// テスト用の一時ディレクトリ (テストごとに別の名前)。
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fsh-cp-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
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

const TRY: &str = "Try 'cp --help' for more information.\n";

#[test]
fn copies_a_file() {
    let d = temp_dir("file");
    fs::write(d.join("a"), "hello\n").unwrap();
    assert_eq!(run_in(&d, &["a", "b"]), ok(""));
    assert_eq!(fs::read(d.join("b")).unwrap(), b"hello\n");
    // 既存のファイルは上書きする
    fs::write(d.join("a"), "x").unwrap();
    assert_eq!(run_in(&d, &["-v", "a", "b"]), ok("'a' -> 'b'\n"));
    assert_eq!(fs::read(d.join("b")).unwrap(), b"x");
    fs::remove_dir_all(&d).unwrap();
}

#[test]
fn usage_errors() {
    let d = temp_dir("usage");
    fs::write(d.join("a"), "").unwrap();
    assert_eq!(
        run_in(&d, &[]),
        fail(&format!("cp: missing file operand\n{TRY}"))
    );
    assert_eq!(
        run_in(&d, &["a"]),
        fail(&format!(
            "cp: missing destination file operand after 'a'\n{TRY}"
        ))
    );
    assert_eq!(
        run_in(&d, &["-T", "a", "b", "c"]),
        fail(&format!("cp: extra operand 'c'\n{TRY}"))
    );
    assert_eq!(
        run_in(&d, &["-ls", "a", "b"]),
        fail(&format!(
            "cp: cannot make both hard and symbolic links\n{TRY}"
        ))
    );
    assert_eq!(
        run_in(&d, &["--reflink=always", "--sparse=never", "a", "b"]),
        fail(&format!(
            "cp: --reflink can be used only with --sparse=auto\n{TRY}"
        ))
    );
    assert_eq!(
        run_in(&d, &["--sparse=x", "a", "b"]),
        fail(&format!(
            "cp: invalid argument 'x' for '--sparse'\nValid arguments are:\n  - 'never'\n  - 'auto'\n  - 'always'\n{TRY}"
        ))
    );
    assert_eq!(
        run_in(&d, &["-t", "d", "-T", "a"]),
        fail("cp: cannot combine --target-directory (-t) and --no-target-directory (-T)\n")
    );
    assert_eq!(
        run_in(&d, &["--parents", "a", "b"]),
        fail(&format!(
            "cp: with --parents, the destination must be a directory\n{TRY}"
        ))
    );
    assert_eq!(
        run_in(&d, &["--preserve=context", "a", "b"]),
        fail("cp: cannot preserve security context without an SELinux-enabled kernel\n")
    );
    fs::remove_dir_all(&d).unwrap();
}

#[test]
fn help_and_version() {
    let d = temp_dir("help");
    let (out, err, code) = run_in(&d, &["--help"]);
    assert!(out.starts_with("Usage: cp [OPTION]... [-T] SOURCE DEST\n"));
    assert!(out.ends_with("fast-shell: <https://github.com/EnSharper/fast-shell>\n"));
    assert_eq!((err.as_str(), code), ("", 0));
    let (out, _, code) = run_in(&d, &["--version"]);
    assert!(out.starts_with("cp (fast-shell) "));
    assert_eq!(code, 0);
    fs::remove_dir_all(&d).unwrap();
}

#[test]
fn directories() {
    let d = temp_dir("dirs");
    fs::create_dir_all(d.join("src/sub")).unwrap();
    fs::write(d.join("src/sub/f"), "f").unwrap();
    assert_eq!(
        run_in(&d, &["src", "x"]),
        fail("cp: -r not specified; omitting directory 'src'\n")
    );
    assert_eq!(
        run_in(&d, &["-rv", "src", "x"]),
        ok("'src' -> 'x'\n'src/sub' -> 'x/sub'\n'src/sub/f' -> 'x/sub/f'\n")
    );
    assert_eq!(fs::read(d.join("x/sub/f")).unwrap(), b"f");
    // 既存のディレクトリの中へ
    assert_eq!(run_in(&d, &["-r", "src", "x"]), ok(""));
    assert!(d.join("x/src/sub/f").is_file());
    assert_eq!(
        run_in(&d, &["-r", "src", "src/sub"]),
        fail("cp: cannot copy a directory, 'src', into itself, 'src/sub/src'\n")
    );
    fs::remove_dir_all(&d).unwrap();
}

#[test]
fn same_file_and_overwrite_checks() {
    let d = temp_dir("same");
    fs::write(d.join("a"), "a").unwrap();
    fs::create_dir(d.join("dir")).unwrap();
    assert_eq!(
        run_in(&d, &["a", "a"]),
        fail("cp: 'a' and 'a' are the same file\n")
    );
    assert_eq!(
        run_in(&d, &["-r", "dir", "a"]),
        fail("cp: cannot overwrite non-directory 'a' with directory 'dir'\n")
    );
    fs::create_dir(d.join("dir/a")).unwrap();
    assert_eq!(
        run_in(&d, &["a", "dir"]),
        fail("cp: cannot overwrite directory 'dir/a' with non-directory\n")
    );
    fs::remove_dir_all(&d).unwrap();
}

#[test]
fn backups() {
    let d = temp_dir("backup");
    fs::write(d.join("a"), "new").unwrap();
    fs::write(d.join("b"), "old").unwrap();
    assert_eq!(
        run_in(&d, &["--backup=t", "-v", "a", "b"]),
        ok("'a' -> 'b' (backup: 'b.~1~')\n")
    );
    assert_eq!(fs::read(d.join("b.~1~")).unwrap(), b"old");
    assert_eq!(run_in(&d, &["-b", "-S", ".bak", "a", "b"]), ok(""));
    assert_eq!(fs::read(d.join("b.~2~")).unwrap(), b"new");
    // `-f -b` で同じ名前なら、元のファイルのバックアップを作る
    assert_eq!(run_in(&d, &["-fb", "--backup=simple", "a", "a"]), ok(""));
    assert_eq!(fs::read(d.join("a~")).unwrap(), b"new");
    fs::remove_dir_all(&d).unwrap();
}

#[test]
fn no_clobber_and_update() {
    let d = temp_dir("noclobber");
    fs::write(d.join("a"), "new").unwrap();
    fs::write(d.join("b"), "old").unwrap();
    // 上流の GNU 9.4 の動作 (Debian・Ubuntu の cp-n.diff の動作ではない)
    assert_eq!(
        run_in(&d, &["-n", "a", "b"]),
        fail("cp: not replacing 'b'\n")
    );
    assert_eq!(
        run_in(&d, &["-n", "--update=all", "a", "b"]),
        fail("cp: not replacing 'b'\n")
    );
    assert_eq!(
        run_in(&d, &["-nb", "a", "b"]),
        fail(&format!(
            "cp: options --backup and --no-clobber are mutually exclusive\n{TRY}"
        ))
    );
    assert_eq!(run_in(&d, &["-n", "a", "c"]), ok(""));
    assert_eq!(fs::read(d.join("b")).unwrap(), b"old");
    assert_eq!(
        run_in(&d, &["--update=none", "--debug", "a", "b"]),
        ok("skipped 'b'\n")
    );
    assert_eq!(
        run_in(&d, &["--update=bad", "a", "b"]),
        fail(&format!(
            "cp: invalid argument 'bad' for '--update'\nValid arguments are:\n  - 'all'\n  - 'none'\n  - 'older'\n{TRY}"
        ))
    );
    fs::remove_dir_all(&d).unwrap();
}

#[cfg(unix)]
#[test]
fn symlinks_and_hard_links() {
    use std::os::unix::fs::{symlink, MetadataExt};
    let d = temp_dir("links");
    fs::create_dir(d.join("src")).unwrap();
    fs::write(d.join("src/f"), "f").unwrap();
    fs::hard_link(d.join("src/f"), d.join("src/h")).unwrap();
    symlink("f", d.join("src/s")).unwrap();
    assert_eq!(run_in(&d, &["-a", "src", "x"]), ok(""));
    let f = fs::metadata(d.join("x/f")).unwrap();
    let h = fs::metadata(d.join("x/h")).unwrap();
    assert_eq!(f.ino(), h.ino());
    assert_eq!(fs::read_link(d.join("x/s")).unwrap(), Path::new("f"));
    // -L はリンクを辿る
    assert_eq!(run_in(&d, &["-L", "src/s", "y"]), ok(""));
    assert!(fs::symlink_metadata(d.join("y")).unwrap().is_file());
    // -l はハードリンクを作る
    assert_eq!(run_in(&d, &["-l", "src/f", "z"]), ok(""));
    assert_eq!(
        fs::metadata(d.join("z")).unwrap().ino(),
        fs::metadata(d.join("src/f")).unwrap().ino()
    );
    // -s は相対名なら現在のディレクトリにだけ作れる
    fs::create_dir(d.join("dd")).unwrap();
    assert_eq!(
        run_in(&d, &["-s", "src/f", "dd"]),
        fail("cp: dd/f: can make relative symbolic links only in current directory\n")
    );
    symlink("nowhere", d.join("dang")).unwrap();
    assert_eq!(
        run_in(&d, &["src/f", "dang"]),
        fail("cp: not writing through dangling symlink 'dang'\n")
    );
    fs::remove_dir_all(&d).unwrap();
}

#[cfg(unix)]
#[test]
fn preserve_attributes() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let d = temp_dir("preserve");
    fs::write(d.join("a"), "a").unwrap();
    fs::set_permissions(d.join("a"), fs::Permissions::from_mode(0o640)).unwrap();
    let t = std::time::UNIX_EPOCH + std::time::Duration::new(1_000_000_000, 123_456_789);
    let f = fs::File::options().write(true).open(d.join("a")).unwrap();
    f.set_times(fs::FileTimes::new().set_modified(t).set_accessed(t))
        .unwrap();
    drop(f);
    assert_eq!(run_in(&d, &["-p", "a", "b"]), ok(""));
    let m = fs::metadata(d.join("b")).unwrap();
    assert_eq!(m.mode() & 0o7777, 0o640);
    assert_eq!((m.mtime(), m.mtime_nsec()), (1_000_000_000, 123_456_789));
    assert_eq!(
        run_in(&d, &["--preserve=bogus", "a", "c"]),
        fail(&format!(
            "cp: invalid argument 'bogus' for '--preserve'\nValid arguments are:\n  - 'mode'\n  - 'timestamps'\n  - 'ownership'\n  - 'links'\n  - 'context'\n  - 'xattr'\n  - 'all'\n{TRY}"
        ))
    );
    fs::remove_dir_all(&d).unwrap();
}

#[cfg(unix)]
#[test]
fn interactive() {
    let d = temp_dir("interactive");
    fs::write(d.join("a"), "new").unwrap();
    fs::write(d.join("b"), "old").unwrap();
    assert_eq!(
        run_with_input(&d, &["-i", "a", "b"], b"n\n"),
        (String::new(), "cp: overwrite 'b'? ".to_owned(), 1)
    );
    assert_eq!(fs::read(d.join("b")).unwrap(), b"old");
    assert_eq!(
        run_with_input(&d, &["-i", "a", "b"], b"y\n"),
        (String::new(), "cp: overwrite 'b'? ".to_owned(), 0)
    );
    assert_eq!(fs::read(d.join("b")).unwrap(), b"new");
    fs::remove_dir_all(&d).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn sparse_files_and_debug() {
    let d = temp_dir("sparse");
    let f = fs::File::create(d.join("s")).unwrap();
    f.set_len(1 << 20).unwrap();
    drop(f);
    let (out, err, code) = run_in(&d, &["--debug", "s", "t"]);
    assert_eq!((err.as_str(), code), ("", 0));
    assert!(out.starts_with("'s' -> 't'\ncopy offload: "), "{out}");
    assert!(out.ends_with(", sparse detection: SEEK_HOLE\n"), "{out}");
    assert_eq!(fs::metadata(d.join("t")).unwrap().len(), 1 << 20);
    let (out, _, _) = run_in(
        &d,
        &["--debug", "--reflink=never", "--sparse=never", "s", "u"],
    );
    assert_eq!(
        out,
        "'s' -> 'u'\ncopy offload: unknown, reflink: no, sparse detection: SEEK_HOLE\n"
    );
    fs::remove_dir_all(&d).unwrap();
}

#[test]
fn parents() {
    let d = temp_dir("parents");
    fs::create_dir_all(d.join("a/b")).unwrap();
    fs::write(d.join("a/b/f"), "f").unwrap();
    fs::create_dir(d.join("dst")).unwrap();
    assert_eq!(
        run_in(&d, &["--parents", "-v", "a/b/f", "dst"]),
        ok("a -> dst/a\na/b -> dst/a/b\n'a/b/f' -> 'dst/a/b/f'\n")
    );
    assert_eq!(fs::read(d.join("dst/a/b/f")).unwrap(), b"f");
    fs::remove_dir_all(&d).unwrap();
}
