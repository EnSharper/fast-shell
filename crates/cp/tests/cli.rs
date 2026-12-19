//! `cp` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 (上流) の `cp` の出力に合わせている。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_cp");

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
        // 権限を外したディレクトリも消せるよう戻してから消す
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for e in walk(&self.0) {
                let _ = fs::set_permissions(&e, fs::Permissions::from_mode(0o700));
            }
        }
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(unix)]
fn walk(p: &Path) -> Vec<PathBuf> {
    let mut v = vec![p.to_path_buf()];
    if let Ok(rd) = fs::read_dir(p) {
        for e in rd.flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                v.extend(walk(&e.path()));
            }
        }
    }
    v
}

fn temp_dir(name: &str) -> TempDir {
    let dir = std::env::temp_dir().join(format!("fsh-cp-{}-{name}", std::process::id()));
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
}

#[test]
fn help_and_version() {
    let help =
        fsh_testutil::assert_help(BIN, &["--help"], "Usage: cp [OPTION]... [-T] SOURCE DEST\n");
    assert!(help.ends_with("fast-shell: <https://github.com/EnSharper/fast-shell>\n"));
    fsh_testutil::assert_version(BIN, &["--version"], "cp");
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
    // --strip-trailing-slashes はディレクトリの中へのコピーの元の名前から末尾の `/` を除く
    fs::create_dir_all(d.join("p/q")).unwrap();
    fs::write(d.join("p/q/f"), "f").unwrap();
    fs::create_dir(d.join("y")).unwrap();
    assert_eq!(
        run_in(&d, &["-rv", "--strip-trailing-slashes", "p/q/", "y"]),
        ok("'p/q' -> 'y/q'\n'p/q/f' -> 'y/q/f'\n")
    );
    assert_eq!(
        run_in(&d, &["-rv", "p/q/", "y/z"]),
        ok("'p/q/' -> 'y/z'\n'p/q/f' -> 'y/z/f'\n")
    );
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
}

#[cfg(target_os = "linux")]
#[test]
fn sparse_files_and_debug() {
    use std::os::unix::fs::MetadataExt;
    let d = temp_dir("sparse");
    let f = fs::File::create(d.join("s")).unwrap();
    f.set_len(1 << 20).unwrap();
    drop(f);
    let m = fs::metadata(d.join("s")).unwrap();
    // 穴を作れるファイルシステム (st_blocks が小さい) なら SEEK_HOLE を使う。作れなければ
    // ゼロを探す (どちらでも内容は同じ)
    let expect = if m.blocks() < m.len() as u64 / 512 {
        ["SEEK_HOLE", "zeros"]
    } else {
        ["no", "no"]
    };
    let (out, err, code) = run_in(&d, &["--debug", "s", "t"]);
    assert_eq!((err.as_str(), code), ("", 0));
    assert!(out.starts_with("'s' -> 't'\ncopy offload: "), "{out}");
    assert!(
        expect
            .iter()
            .any(|e| out.ends_with(&format!(", sparse detection: {e}\n"))),
        "{out}"
    );
    assert_eq!(fs::metadata(d.join("t")).unwrap().len(), 1 << 20);
    let (out, _, _) = run_in(
        &d,
        &["--debug", "--reflink=never", "--sparse=never", "s", "u"],
    );
    assert!(
        out.starts_with("'s' -> 'u'\ncopy offload: unknown, reflink: no, sparse detection: ")
            || out
                .starts_with("'s' -> 'u'\ncopy offload: avoided, reflink: no, sparse detection: "),
        "{out}"
    );
    assert_eq!(fs::read(d.join("u")).unwrap(), vec![0u8; 1 << 20]);
}

/// データと穴が混ざった疎なファイルを、どの --sparse でも同じ内容にコピーする。
#[cfg(unix)]
#[test]
fn sparse_mixed_contents() {
    use std::io::{Seek, SeekFrom, Write};
    let d = temp_dir("sparsemix");
    let mut f = fs::File::create(d.join("s")).unwrap();
    let mut expect = vec![0u8; 3 << 20];
    for (i, off) in [0usize, 300_000, 1 << 20, (2 << 20) + 5].iter().enumerate() {
        let data: Vec<u8> = (0..70_000).map(|k| (k * 7 + i) as u8 | 1).collect();
        f.seek(SeekFrom::Start(*off as u64)).unwrap();
        f.write_all(&data).unwrap();
        expect[*off..*off + data.len()].copy_from_slice(&data);
    }
    f.set_len(3 << 20).unwrap();
    drop(f);
    for (mode, name) in [("auto", "a"), ("always", "b"), ("never", "c")] {
        let opt = format!("--sparse={mode}");
        assert_eq!(run_in(&d, &[&opt, "s", name]), ok(""));
        assert_eq!(fs::read(d.join(name)).unwrap(), expect, "{mode}");
        // コピーしたものをもう一度コピーしても同じ
        let again = format!("{name}2");
        assert_eq!(run_in(&d, &[&opt, name, &again]), ok(""));
        assert_eq!(fs::read(d.join(&again)).unwrap(), expect, "{mode}");
    }
}

/// `--reflink=always` はクローンできなければ失敗し、作った空のファイルを消す。
#[test]
fn reflink_always() {
    let d = temp_dir("reflink");
    fs::write(d.join("a"), "data").unwrap();
    // 2 回続けても同じ (クローンの失敗の記憶は --reflink=auto のときだけ使う)
    for name in ["r1", "r2"] {
        let (out, err, code) = run_in(&d, &["--reflink=always", "a", name]);
        assert_eq!(out, "");
        if code == 0 {
            // クローンに対応したファイルシステム (Btrfs・XFS 等)
            assert_eq!(err, "");
            assert_eq!(fs::read(d.join(name)).unwrap(), b"data");
        } else {
            assert!(
                err.starts_with(&format!("cp: failed to clone '{name}' from 'a': ")),
                "{err}"
            );
            assert!(!d.join(name).exists());
        }
    }
    // --reflink=auto は普通のコピーに切り替える
    assert_eq!(run_in(&d, &["a", "b"]), ok(""));
    assert_eq!(run_in(&d, &["a", "c"]), ok(""));
    assert_eq!(fs::read(d.join("c")).unwrap(), b"data");
}

/// バックアップした後に失敗したら、バックアップを元に戻す。
#[cfg(unix)]
#[test]
fn backup_is_restored_on_failure() {
    let d = temp_dir("unbackup");
    fs::write(d.join("a"), "a").unwrap();
    fs::create_dir(d.join("dd")).unwrap();
    fs::write(d.join("dd/a"), "old").unwrap();
    assert_eq!(
        run_in(&d, &["-bsv", "a", "dd/a"]),
        (
            "'a' -> 'dd/a' (backup: 'dd/a~')\n'dd/a~' -> 'dd/a' (unbackup)\n".to_owned(),
            "cp: dd/a: can make relative symbolic links only in current directory\n".to_owned(),
            1
        )
    );
    assert_eq!(fs::read(d.join("dd/a")).unwrap(), b"old");
    assert!(!d.join("dd/a~").exists());
}

#[cfg(unix)]
#[test]
fn cyclic_symbolic_link() {
    let d = temp_dir("cyclic");
    fs::create_dir_all(d.join("src/sub")).unwrap();
    fs::write(d.join("src/sub/f"), "f").unwrap();
    std::os::unix::fs::symlink("..", d.join("src/sub/up")).unwrap();
    assert_eq!(
        run_in(&d, &["-rL", "src", "x"]),
        fail("cp: cannot copy cyclic symbolic link 'src/sub/up'\n")
    );
    assert_eq!(fs::read(d.join("x/sub/f")).unwrap(), b"f");
}

#[test]
fn command_line_duplicates() {
    let d = temp_dir("dups");
    for p in ["a1", "b1", "c1", "dir"] {
        fs::create_dir(d.join(p)).unwrap();
    }
    fs::write(d.join("a1/f"), "1").unwrap();
    fs::write(d.join("b1/f"), "2").unwrap();
    assert_eq!(
        run_in(&d, &["a1/f", "b1/f", "c1"]),
        fail("cp: will not overwrite just-created 'c1/f' with 'b1/f'\n")
    );
    assert_eq!(fs::read(d.join("c1/f")).unwrap(), b"1");
    // 番号付きのバックアップなら置き換える
    assert_eq!(run_in(&d, &["--backup=t", "a1/f", "b1/f", "c1"]), ok(""));
    assert_eq!(fs::read(d.join("c1/f")).unwrap(), b"2");
    assert_eq!(
        run_in(&d, &["a1/f", "a1/f", "dir"]),
        (
            String::new(),
            "cp: warning: source file 'a1/f' specified more than once\n".to_owned(),
            0
        )
    );
}

/// 拡張属性と ACL の保存 (ファイルシステムが対応していなければ確かめない)。
#[cfg(target_os = "linux")]
#[test]
fn xattr_and_acl() {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let d = temp_dir("xattr");
    fs::write(d.join("a"), "a").unwrap();
    let path = CString::new(d.join("a").as_os_str().as_bytes()).unwrap();
    let set = |name: &str, value: &[u8]| {
        let n = CString::new(name).unwrap();
        // SAFETY: path・n は NUL で終わる文字列、value は value.len() バイトの領域。
        unsafe {
            libc::setxattr(
                path.as_ptr(),
                n.as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
            ) == 0
        }
    };
    let get = |p: &Path, name: &str| -> Option<Vec<u8>> {
        let c = CString::new(p.as_os_str().as_bytes()).unwrap();
        let n = CString::new(name).unwrap();
        let mut buf = vec![0u8; 256];
        // SAFETY: c・n は NUL で終わる文字列、buf は 256 バイトの書き込める領域。
        let r =
            unsafe { libc::getxattr(c.as_ptr(), n.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
        (r >= 0).then(|| {
            buf.truncate(r as usize);
            buf
        })
    };
    if !set("user.k", b"v") {
        return;
    }
    // ACL (user:65534:rw-)。posix_acl の xattr の形式で直接設定する
    let mut acl = 2u32.to_le_bytes().to_vec();
    for (tag, perm, id) in [
        (1u16, 6u16, u32::MAX),
        (2, 6, 65534),
        (4, 4, u32::MAX),
        (0x10, 6, u32::MAX),
        (0x20, 4, u32::MAX),
    ] {
        acl.extend_from_slice(&tag.to_le_bytes());
        acl.extend_from_slice(&perm.to_le_bytes());
        acl.extend_from_slice(&id.to_le_bytes());
    }
    let has_acl = set("system.posix_acl_access", &acl);
    // 属性を保存しなければコピーしない
    assert_eq!(run_in(&d, &["a", "plain"]), ok(""));
    assert_eq!(get(&d.join("plain"), "user.k"), None);
    // --preserve=xattr は拡張属性だけ (ACL は mode の一部)
    assert_eq!(run_in(&d, &["--preserve=xattr", "a", "x"]), ok(""));
    assert_eq!(get(&d.join("x"), "user.k").as_deref(), Some(&b"v"[..]));
    assert_eq!(get(&d.join("x"), "system.posix_acl_access"), None);
    // -a はどちらも
    assert_eq!(run_in(&d, &["-a", "a", "y"]), ok(""));
    assert_eq!(get(&d.join("y"), "user.k").as_deref(), Some(&b"v"[..]));
    if has_acl {
        assert!(get(&d.join("y"), "system.posix_acl_access").is_some());
        // --preserve=mode は ACL も
        assert_eq!(run_in(&d, &["--preserve=mode", "a", "z"]), ok(""));
        assert!(get(&d.join("z"), "system.posix_acl_access").is_some());
        assert_eq!(get(&d.join("z"), "user.k"), None);
    }
}

/// 2038 年より後の時刻 (32 ビットの glibc でも time64 の版で扱う)。
#[cfg(unix)]
#[test]
fn timestamps_after_2038() {
    use std::os::unix::fs::MetadataExt;
    let d = temp_dir("y2038");
    fs::write(d.join("a"), "a").unwrap();
    fs::create_dir(d.join("dir")).unwrap();
    // 2040-01-01T00:00:00.123456789Z
    let t = std::time::UNIX_EPOCH + std::time::Duration::new(2_208_988_800, 123_456_789);
    let times = fs::FileTimes::new().set_modified(t).set_accessed(t);
    let f = fs::File::options().write(true).open(d.join("a")).unwrap();
    if f.set_times(times).is_err() {
        // 時刻を設定できない環境 (32 ビットの time_t のファイルシステム等)
        return;
    }
    drop(f);
    // ファイルシステムによっては時刻が丸められるので、コピー元の時刻と比べる
    let src = fs::metadata(d.join("a")).unwrap();
    assert_eq!(run_in(&d, &["-p", "a", "b"]), ok(""));
    let m = fs::metadata(d.join("b")).unwrap();
    assert_eq!((m.mtime(), m.mtime_nsec()), (src.mtime(), src.mtime_nsec()));
    assert_eq!(run_in(&d, &["-a", "dir", "dir2"]), ok(""));
    assert_eq!(run_in(&d, &["-u", "a", "b"]), ok(""));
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
}
