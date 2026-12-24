//! `rm` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `rm` の出力に合わせている。すべてのテストはテストごとに作る
//! 一時ディレクトリの中で、相対名だけを使って実行する。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_rm");

const TRY_HELP: &str = "Try 'rm --help' for more information.\n";

/// テスト用の一時ディレクトリ (テストごとに別の名前)。
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fsh-rm-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `names` を作る (`/` で終わればディレクトリ、そうでなければ空のファイル)。
fn make(dir: &Path, names: &[&str]) {
    for name in names {
        if let Some(d) = name.strip_suffix('/') {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        } else {
            if let Some(parent) = Path::new(name).parent() {
                std::fs::create_dir_all(dir.join(parent)).unwrap();
            }
            std::fs::write(dir.join(name), b"").unwrap();
        }
    }
}

fn run_with(dir: &Path, args: &[&str], stdin: &[u8], envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(dir)
        .env("LC_ALL", "C")
        .env_remove("POSIXLY_CORRECT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    // 読まれずに終了した場合の EPIPE は無視する
    let _ = input.write_all(stdin);
    drop(input);
    child.wait_with_output().unwrap()
}

fn run_in(dir: &Path, args: &[&str]) -> Output {
    run_with(dir, args, b"", &[])
}

/// (標準出力, 標準エラー, 終了コード)
fn result(out: Output) -> (String, String, i32) {
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn res(stdout: &str, stderr: &str, code: i32) -> (String, String, i32) {
    (stdout.to_owned(), stderr.to_owned(), code)
}

/// エラー番号 `code` の OS のエラー文 (本体と同じく `fsh_common::io_error_message` で作る)。
fn os_error(code: i32) -> String {
    fsh_common::io_error_message(&std::io::Error::from_raw_os_error(code))
}

/// `dir` の中の名前の一覧 (再帰、並べ替え済み、`/` 区切り)。
fn listing(dir: &Path) -> Vec<String> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            let p = e.path();
            let rel = p
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            out.push(rel);
            if e.file_type().unwrap().is_dir() {
                walk(base, &p, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

#[test]
fn usage_errors() {
    let dir = temp_dir("usage");
    make(&dir, &["-foo", "a"]);
    assert_eq!(
        result(run_in(&dir, &[])),
        res("", &format!("rm: missing operand\n{TRY_HELP}"), 1)
    );
    // -f ならオペランドが無くても成功する (後の -i で取り消される)
    assert_eq!(result(run_in(&dir, &["-f"])), res("", "", 0));
    assert_eq!(
        result(run_in(&dir, &["-fi"])),
        res("", &format!("rm: missing operand\n{TRY_HELP}"), 1)
    );
    // `-` で始まる名前のファイルがあれば消し方を案内する
    assert_eq!(
        result(run_in(&dir, &["-foo"])),
        res(
            "",
            &format!(
                "rm: invalid option -- 'o'\nTry 'rm ./-foo' to remove the file '-foo'.\n{TRY_HELP}"
            ),
            1
        )
    );
    assert_eq!(
        result(run_in(&dir, &["--bogus", "a"])),
        res(
            "",
            &format!("rm: unrecognized option '--bogus'\n{TRY_HELP}"),
            1
        )
    );
    assert_eq!(
        result(run_in(&dir, &["--interactive=x", "-foo"])),
        res(
            "",
            &format!(
                "rm: invalid argument 'x' for '--interactive'\nValid arguments are:\n  \
                 - 'never', 'no', 'none'\n  - 'once'\n  - 'always', 'yes'\n{TRY_HELP}"
            ),
            1
        )
    );
    assert_eq!(
        result(run_in(&dir, &["--no-preserve", "a"])),
        res(
            "",
            "rm: you may not abbreviate the --no-preserve-root option\n",
            1
        )
    );
    assert_eq!(
        result(run_in(&dir, &["--preserve-root=x", "a"])),
        res("", "rm: unrecognized --preserve-root argument: 'x'\n", 1)
    );
    assert_eq!(listing(&dir), ["-foo", "a"]);
    // `--` の後ろなら消せる
    assert_eq!(result(run_in(&dir, &["--", "-foo"])), res("", "", 0));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn help_and_version() {
    let help = fsh_testutil::assert_help(
        BIN,
        &["--help", "--bogus"],
        "Usage: rm [OPTION]... [FILE]...\n",
    );
    assert!(help.contains("  -r, -R, --recursive"), "{help}");
    fsh_testutil::assert_version(BIN, &["--vers"], "rm");
}

#[test]
fn removes_files_and_reports_errors() {
    let dir = temp_dir("files");
    make(&dir, &["a", "b", "d/x", "e/"]);
    let enoent = os_error(2);
    assert_eq!(
        result(run_in(&dir, &["a", "nofile", "d", "e", "b"])),
        res(
            "",
            &format!(
                "rm: cannot remove 'nofile': {enoent}\n\
                 rm: cannot remove 'd': Is a directory\n\
                 rm: cannot remove 'e': Is a directory\n"
            ),
            1
        )
    );
    assert_eq!(listing(&dir), ["d", "d/x", "e"]);
    // -f は存在しないファイルを無視する
    assert_eq!(result(run_in(&dir, &["-f", "nofile"])), res("", "", 0));
    // 空の名前 (Windows ではエラーの種類が異なる)
    #[cfg(unix)]
    {
        assert_eq!(result(run_in(&dir, &["-f", ""])), res("", "", 0));
        assert_eq!(
            result(run_in(&dir, &[""])),
            res("", &format!("rm: cannot remove '': {enoent}\n"), 1)
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn empty_directories_with_d() {
    let dir = temp_dir("dirs");
    make(&dir, &["full/x", "empty/"]);
    #[cfg(unix)]
    let enotempty = os_error(libc::ENOTEMPTY);
    #[cfg(windows)]
    let enotempty = os_error(145);
    assert_eq!(
        result(run_in(&dir, &["-dv", "full", "empty"])),
        res(
            "removed directory 'empty'\n",
            &format!("rm: cannot remove 'full': {enotempty}\n"),
            1
        )
    );
    assert_eq!(listing(&dir), ["full", "full/x"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn recursive_verbose() {
    let dir = temp_dir("rec");
    make(&dir, &["d/x", "d/e/y", "d/empty/", "f"]);
    let (out, err, code) = result(run_in(&dir, &["-rv", "d", "f"]));
    assert_eq!((err.as_str(), code), ("", 0));
    // 子は親より先に消える (readdir の順序は環境による)
    let lines: Vec<&str> = out.lines().collect();
    let pos = |s: &str| lines.iter().position(|l| *l == s).unwrap();
    assert_eq!(lines.len(), 6, "{out}");
    assert!(pos("removed 'd/e/y'") < pos("removed directory 'd/e'"));
    assert!(pos("removed directory 'd/e'") < pos("removed directory 'd'"));
    assert!(pos("removed 'd/x'") < pos("removed directory 'd'"));
    assert!(pos("removed directory 'd/empty'") < pos("removed directory 'd'"));
    assert_eq!(lines[5], "removed 'f'");
    assert!(listing(&dir).is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn refuses_dot_and_dotdot() {
    let dir = temp_dir("dot");
    make(&dir, &["d/x"]);
    assert_eq!(
        result(run_in(&dir, &["-r", ".", "d/.", "d/../"])),
        res(
            "",
            "rm: refusing to remove '.' or '..' directory: skipping '.'\n\
             rm: refusing to remove '.' or '..' directory: skipping 'd/.'\n\
             rm: refusing to remove '.' or '..' directory: skipping 'd/../'\n",
            1
        )
    );
    // -r が無ければ先に Is a directory になる
    assert_eq!(
        result(run_in(&dir, &["."])),
        res("", "rm: cannot remove '.': Is a directory\n", 1)
    );
    assert_eq!(listing(&dir), ["d", "d/x"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn interactive_prompts() {
    let dir = temp_dir("interactive");
    make(&dir, &["a", "b", "c"]);
    std::fs::write(dir.join("b"), b"x").unwrap();
    assert_eq!(
        result(run_with(&dir, &["-iv", "a", "b", "c"], b"y\nyes\nn\n", &[])),
        res(
            "removed 'a'\nremoved 'b'\n",
            "rm: remove regular empty file 'a'? rm: remove regular file 'b'? \
             rm: remove regular empty file 'c'? ",
            0
        )
    );
    assert_eq!(listing(&dir), ["c"]);
    // 応答が無ければ (EOF) 断ったことにする
    assert_eq!(
        result(run_with(&dir, &["-i", "c"], b"", &[])),
        res("", "rm: remove regular empty file 'c'? ", 0)
    );
    make(&dir, &["d/x"]);
    // 中のファイルを断っても親の削除は問い合わせる (GNU と同じ。中身が残るので失敗する)
    #[cfg(unix)]
    let enotempty = os_error(libc::ENOTEMPTY);
    #[cfg(windows)]
    let enotempty = os_error(145);
    assert_eq!(
        result(run_with(&dir, &["-ri", "d"], b"y\nn\ny\n", &[])),
        res(
            "",
            &format!(
                "rm: descend into directory 'd'? rm: remove regular empty file 'd/x'? \
                 rm: remove directory 'd'? rm: cannot remove 'd': {enotempty}\n"
            ),
            1
        )
    );
    assert_eq!(listing(&dir), ["c", "d", "d/x"]);
    std::fs::remove_dir_all(dir.join("d")).unwrap();
    // 中へ進むのを断ると、祖先は問い合わせずに残す
    make(&dir, &["d/e/z"]);
    assert_eq!(
        result(run_with(&dir, &["-ri", "d"], b"y\nn\n", &[])),
        res(
            "",
            "rm: descend into directory 'd'? rm: descend into directory 'd/e'? ",
            0
        )
    );
    assert_eq!(listing(&dir), ["c", "d", "d/e", "d/e/z"]);
    // 空のディレクトリは中へ進むかを聞かずに削除を問い合わせる
    make(&dir, &["e/"]);
    assert_eq!(
        result(run_with(&dir, &["-riv", "e"], b"y\n", &[])),
        res("removed directory 'e'\n", "rm: remove directory 'e'? ", 0)
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn prompt_once() {
    let dir = temp_dir("once");
    make(&dir, &["a", "b", "c", "d"]);
    // 3 個までなら問い合わせない
    assert_eq!(
        result(run_with(&dir, &["-I", "a"], b"", &[])),
        res("", "", 0)
    );
    assert_eq!(
        result(run_with(&dir, &["-I", "b", "c", "d", "x"], b"n\n", &[])),
        res("", "rm: remove 4 arguments? ", 0)
    );
    assert_eq!(
        result(run_with(&dir, &["-Ir", "b"], b"no\n", &[])),
        res("", "rm: remove 1 argument recursively? ", 0)
    );
    assert_eq!(
        result(run_with(
            &dir,
            &["--interactive=once", "-r", "b", "c"],
            b"y\n",
            &[]
        )),
        res("", "rm: remove 2 arguments recursively? ", 0)
    );
    assert_eq!(listing(&dir), ["d"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn stdin_position_is_restored() {
    let dir = temp_dir("stdinpos");
    make(&dir, &["a", "b"]);
    let input = dir.join("answers");
    std::fs::write(&input, b"y\nn\nrest\n").unwrap();
    let out = Command::new("sh")
        .arg("-c")
        .arg("(\"$R\" -i a b; echo rc=$?; cat) < answers")
        .current_dir(&dir)
        .env("LC_ALL", "C")
        .env("R", BIN)
        .output()
        .unwrap();
    assert_eq!(
        result(out),
        res(
            "rc=0\nrest\n",
            "rm: remove regular empty file 'a'? rm: remove regular empty file 'b'? ",
            0
        )
    );
    assert_eq!(listing(&dir), ["answers", "b"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn stdin_read_errors() {
    let dir = temp_dir("stdinerr");
    make(&dir, &["a"]);
    let sh = |script: &str| {
        let out = Command::new("sh")
            .arg("-c")
            .arg(script)
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .env("R", BIN)
            .output()
            .unwrap();
        result(out)
    };
    // 標準入力がディレクトリ (読むと EISDIR) なら、終了時に error closing file で失敗する
    assert_eq!(
        sh("\"$R\" -i a < ."),
        res(
            "",
            "rm: remove regular empty file 'a'? rm: error closing file\n",
            1
        )
    );
    assert_eq!(
        sh("\"$R\" -i a <&-"),
        res(
            "",
            "rm: remove regular empty file 'a'? rm: error closing file: Bad file descriptor\n",
            1
        )
    );
    // 読まなければ閉じた標準入力でも成功する
    assert_eq!(sh("\"$R\" a <&-"), res("", "", 0));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn write_protected_files() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("wp");
    make(&dir, &["ro", "rw"]);
    std::fs::set_permissions(dir.join("ro"), std::fs::Permissions::from_mode(0o444)).unwrap();
    // 標準入力が端末でなければ問い合わせない
    assert_eq!(result(run_in(&dir, &["ro"])), res("", "", 0));
    make(&dir, &["ro"]);
    std::fs::set_permissions(dir.join("ro"), std::fs::Permissions::from_mode(0o444)).unwrap();
    // root はどのファイルにも書き込めるので問い合わせない
    // SAFETY: geteuid は常に成功する。
    let root = unsafe { libc::geteuid() } == 0;
    let (out, err, code) = result(run_with(
        &dir,
        &["---presume-input-tty", "ro", "rw"],
        b"n\n",
        &[],
    ));
    if root {
        assert_eq!((out.as_str(), err.as_str(), code), ("", "", 0));
    } else {
        assert_eq!(
            (out.as_str(), err.as_str(), code),
            (
                "",
                "rm: remove write-protected regular empty file 'ro'? ",
                0
            )
        );
    }
    let _ = std::fs::set_permissions(dir.join("ro"), std::fs::Permissions::from_mode(0o644));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn symlinks_are_not_followed() {
    let dir = temp_dir("links");
    make(&dir, &["t/x", "keep"]);
    std::os::unix::fs::symlink("t", dir.join("ln")).unwrap();
    std::os::unix::fs::symlink("nowhere", dir.join("broken")).unwrap();
    make(&dir, &["d/"]);
    std::os::unix::fs::symlink("../keep", dir.join("d/up")).unwrap();
    assert_eq!(
        result(run_in(&dir, &["-rv", "ln", "broken", "d"])),
        res(
            "removed 'ln'\nremoved 'broken'\nremoved 'd/up'\nremoved directory 'd'\n",
            "",
            0
        )
    );
    assert_eq!(listing(&dir), ["keep", "t", "t/x"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn posixly_correct_and_quoting() {
    let dir = temp_dir("posix");
    make(&dir, &["a", "-r", "é"]);
    assert_eq!(
        result(run_with(
            &dir,
            &["a", "-r"],
            b"",
            &[("POSIXLY_CORRECT", "1")]
        )),
        res("", "", 0)
    );
    assert_eq!(
        result(run_with(&dir, &["-v", "é"], b"", &[])),
        res("removed ''$'\\303\\251'\n", "", 0)
    );
    make(&dir, &["é"]);
    assert_eq!(
        result(run_with(&dir, &["-v", "é"], b"", &[("LC_ALL", "C.UTF-8")])),
        res("removed 'é'\n", "", 0)
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn write_errors() {
    let dir = temp_dir("write");
    make(&dir, &["a", "b"]);
    let sh = |script: &str| {
        let out = Command::new("sh")
            .arg("-c")
            .arg(script)
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .env("R", BIN)
            .output()
            .unwrap();
        result(out)
    };
    assert_eq!(
        sh("\"$R\" -v a >/dev/full"),
        res("", "rm: write error: No space left on device\n", 1)
    );
    assert_eq!(
        sh("\"$R\" -v b >&-"),
        res("", "rm: write error: Bad file descriptor\n", 1)
    );
    // -v が無ければ標準出力を使わない
    make(&dir, &["a"]);
    assert_eq!(sh("\"$R\" a >&-"), res("", "", 0));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Windows の区切り `\` を使った `.`・`..` も拒否する。入れ子にした一時ディレクトリの中で実行し、
/// 判定を誤っても一時ディレクトリの外は消さない。
#[cfg(windows)]
#[test]
fn windows_refuses_dot_with_backslash() {
    let dir = temp_dir("windot");
    make(&dir, &["a/b/x", "a/keep"]);
    let cwd = dir.join("a").join("b");
    let (out, err, code) = result(run_in(&cwd, &["-rf", "..\\", ".\\", "x\\..", "."]));
    assert_eq!(
        (out.as_str(), err.as_str(), code),
        (
            "",
            "rm: refusing to remove '.' or '..' directory: skipping '..\\'\n\
             rm: refusing to remove '.' or '..' directory: skipping '.\\'\n\
             rm: refusing to remove '.' or '..' directory: skipping 'x\\..'\n\
             rm: refusing to remove '.' or '..' directory: skipping '.'\n",
            1
        )
    );
    assert_eq!(listing(&dir), ["a", "a/b", "a/b/x", "a/keep"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ジャンクションはリンク自体を削除し、参照先の中身は残す。
#[cfg(windows)]
#[test]
fn windows_junction_is_not_followed() {
    let dir = temp_dir("junction");
    make(&dir, &["target/keep", "d/"]);
    let status = Command::new("cmd")
        .args(["/c", "mklink", "/J", "d\\j", "target"])
        .current_dir(&dir)
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());
    let (out, err, code) = result(run_in(&dir, &["-rv", "d"]));
    assert_eq!(
        (out.as_str(), err.as_str(), code),
        ("removed 'd/j'\nremoved directory 'd'\n", "", 0)
    );
    assert_eq!(listing(&dir), ["target", "target/keep"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 読み込み専用のファイルも (Unix と同じく) 削除でき、ハードリンクの属性は変えない。
#[cfg(windows)]
#[test]
fn windows_readonly_files() {
    let dir = temp_dir("readonly");
    make(&dir, &["ro", "d/inner"]);
    std::fs::hard_link(dir.join("ro"), dir.join("link")).unwrap();
    for name in ["ro", "d/inner"] {
        let mut perm = std::fs::metadata(dir.join(name)).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(dir.join(name), perm).unwrap();
    }
    assert_eq!(result(run_in(&dir, &["-r", "ro", "d"])), res("", "", 0));
    assert_eq!(listing(&dir), ["link"]);
    let mut perm = std::fs::metadata(dir.join("link")).unwrap().permissions();
    assert!(perm.readonly());
    #[expect(
        clippy::permissions_set_readonly_false,
        reason = "後片付けのために属性を外す"
    )]
    perm.set_readonly(false);
    std::fs::set_permissions(dir.join("link"), perm).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 更新時刻が 2038 年より後の項目 (32bit の glibc の `time_t` が 32 ビットの版の `stat` は `EOVERFLOW` に
/// なる)。
#[cfg(unix)]
#[test]
fn mtime_after_2038() {
    let dir = temp_dir("y2038");
    std::fs::create_dir(dir.join("d")).unwrap();
    std::fs::write(dir.join("d/f"), "x").unwrap();
    let far = std::time::UNIX_EPOCH + std::time::Duration::from_secs(2_300_000_000);
    std::fs::File::open(dir.join("d/f"))
        .unwrap()
        .set_modified(far)
        .unwrap();
    std::fs::File::open(dir.join("d"))
        .unwrap()
        .set_modified(far)
        .unwrap();
    assert_eq!(
        result(run_in(&dir, &["-rv", "d"])),
        (
            "removed 'd/f'\nremoved directory 'd'\n".to_owned(),
            String::new(),
            0
        )
    );
}

/// 標準入力は、使わなくても終了時に閉じて確かめる (GNU の `atexit (close_stdin)`)。
#[test]
fn stdin_close_error() {
    let dir = fsh_testutil::fresh_dir(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("stdin_close_error"),
    );
    let Some(r) = fsh_testutil::run_with_stdin_close_failure(BIN, &["-f", "none"], &dir, "") else {
        return;
    };
    assert_eq!(
        (r.code, r.stderr.as_str()),
        (Some(1), "rm: error closing file: Input/output error\n")
    );
}
