//! `ls` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `ls` の出力 (`LC_ALL=C`・`TZ=UTC`、標準出力はパイプ) に合わせている。

use std::fs::{File, FileTimes};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, UNIX_EPOCH};

const BIN: &str = env!("CARGO_BIN_EXE_ls");

/// テスト用の一時ディレクトリ (テストごとに別の名前。落とすと消す)。
///
/// `a10`・`a2`・`b`・`sp ace`・`d.tar.gz` (空)・`c.txt` (`hello`)・`.h`・ディレクトリ `dir` を作り、
/// 更新時刻を 2020-01-02 03:04:05.5 (UTC) にする。
struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl std::ops::Deref for TempDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

fn temp_dir(name: &str) -> TempDir {
    let dir = std::env::temp_dir().join(format!("fsh-ls-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("dir")).unwrap();
    let t = UNIX_EPOCH + Duration::new(1_577_934_245, 500_000_000);
    for f in ["a10", "a2", "b", "sp ace", "d.tar.gz", "c.txt", ".h"] {
        let p = dir.join(f);
        std::fs::write(&p, if f == "c.txt" { "hello" } else { "" }).unwrap();
        File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_times(FileTimes::new().set_accessed(t).set_modified(t))
            .unwrap();
    }
    TempDir(dir)
}

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(dir)
        .env("LC_ALL", "C")
        .env("TZ", "UTC");
    for v in [
        "QUOTING_STYLE",
        "POSIXLY_CORRECT",
        "COLUMNS",
        "TABSIZE",
        "LS_COLORS",
        "LS_BLOCK_SIZE",
        "BLOCK_SIZE",
        "BLOCKSIZE",
        "TIME_STYLE",
        "COLORTERM",
    ] {
        cmd.env_remove(v);
    }
    cmd
}

/// (標準出力, 標準エラー, 終了コード)
fn result(out: Output) -> (String, String, i32) {
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn run(dir: &Path, args: &[&str]) -> (String, String, i32) {
    result(command(dir, args).output().unwrap())
}

fn ok(stdout: &str) -> (String, String, i32) {
    (stdout.to_owned(), String::new(), 0)
}

/// エラー番号 `code` の OS のエラー文。2 は Unix の ENOENT、Windows の `ERROR_FILE_NOT_FOUND`。
fn os_error(code: i32) -> String {
    fsh_common::io_error_message(&std::io::Error::from_raw_os_error(code))
}

#[test]
fn names_and_sorting() {
    let dir = temp_dir("sort");
    let cases: &[(&[&str], &str)] = &[
        (&[], "a10\na2\nb\nc.txt\nd.tar.gz\ndir\nsp ace\n"),
        (
            &["-a"],
            ".\n..\n.h\na10\na2\nb\nc.txt\nd.tar.gz\ndir\nsp ace\n",
        ),
        (&["-A"], ".h\na10\na2\nb\nc.txt\nd.tar.gz\ndir\nsp ace\n"),
        (&["-r"], "sp ace\ndir\nd.tar.gz\nc.txt\nb\na2\na10\n"),
        (&["-v"], "a2\na10\nb\nc.txt\nd.tar.gz\ndir\nsp ace\n"),
        (&["-X"], "a10\na2\nb\ndir\nsp ace\nd.tar.gz\nc.txt\n"),
        (
            &["--sort=width"],
            "b\na2\na10\ndir\nc.txt\nsp ace\nd.tar.gz\n",
        ),
        (&["-S"], "c.txt\na10\na2\nb\nd.tar.gz\nsp ace\ndir\n"),
        (&["--hide=a*"], "b\nc.txt\nd.tar.gz\ndir\nsp ace\n"),
        (
            &["-I", "a1*", "-A"],
            ".h\na2\nb\nc.txt\nd.tar.gz\ndir\nsp ace\n",
        ),
        (
            &["--group-directories-first"],
            "dir\na10\na2\nb\nc.txt\nd.tar.gz\nsp ace\n",
        ),
        (&["-d", ".", "dir"], ".\ndir\n"),
    ];
    for (args, want) in cases {
        // -S の同じ大きさの並び (名前順) はディレクトリの大きさに依存しないよう dir を除いて比べる
        let got = run(&dir, args);
        if args == &["-S"] {
            let lines: Vec<&str> = got.0.lines().filter(|l| *l != "dir").collect();
            assert_eq!(
                lines.join("\n") + "\n",
                want.replace("dir\n", ""),
                "{args:?}"
            );
            continue;
        }
        assert_eq!(got, ok(want), "{args:?}");
    }
}

#[test]
fn columns_and_quoting() {
    let dir = temp_dir("columns");
    let cases: &[(&[&str], &str)] = &[
        (
            &["-C", "-w", "30"],
            "a10  b\t    d.tar.gz  sp ace\na2   c.txt  dir\n",
        ),
        (
            &["-x", "-w", "30"],
            "a10\t  a2   b       c.txt\nd.tar.gz  dir  sp ace\n",
        ),
        (
            &["-x", "-w", "30", "-T", "0"],
            "a10       a2   b       c.txt\nd.tar.gz  dir  sp ace\n",
        ),
        (
            &["-m", "-w", "20"],
            "a10, a2, b, c.txt,\nd.tar.gz, dir,\nsp ace\n",
        ),
        (
            &["-m", "-w", "0"],
            "a10, a2, b, c.txt, d.tar.gz, dir, sp ace\n",
        ),
        (&["-Q", "b", "sp ace"], "\"b\"\n\"sp ace\"\n"),
        (&["--quoting-style=shell", "b", "sp ace"], "b\n'sp ace'\n"),
        (&["-b", "sp ace"], "sp\\ ace\n"),
        (&["-F", "dir", "-d", "b"], "b\ndir/\n"),
        (&["-p", "-d", "dir"], "dir/\n"),
        (&["--zero", "a2", "b"], "a2\0b\0"),
    ];
    for (args, want) in cases {
        assert_eq!(run(&dir, args), ok(want), "{args:?}");
    }
    // 端末でない ls は既定で 1 列・引用無し。--color=always は色を付ける
    assert_eq!(
        run(&dir, &["-m", "--color=always", "b", "dir"]),
        ok("b\n\ndir:\n")
    );
    // Windows のディレクトリのモードは 777 (他人が書ける) になるため、ow・tw を無効にする
    let mut e = command(&dir, &["-d", "--color=always", "b", "dir"]);
    e.env("LS_COLORS", "ow=:tw=:di=01;34");
    assert_eq!(
        result(e.output().unwrap()),
        ok("b\n\x1b[0m\x1b[01;34mdir\x1b[0m\n")
    );
}

#[cfg(unix)]
#[test]
fn long_format() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("long");
    for f in ["a10", "c.txt"] {
        std::fs::set_permissions(dir.join(f), std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    std::os::unix::fs::symlink("c.txt", dir.join("lnk")).unwrap();
    let t = |s| format!("-rw-r--r-- 1 0 {s} a10\n-rw-r--r-- 1 5 {s} c.txt\n");
    let files = ["a10", "c.txt"];
    let run_l = |extra: &[&str]| {
        let mut a = vec!["-lgG"];
        a.extend_from_slice(extra);
        a.extend_from_slice(&files);
        run(&dir, &a)
    };
    assert_eq!(run_l(&[]), ok(&t("Jan  2  2020")));
    assert_eq!(
        run_l(&["--full-time"]),
        ok(&t("2020-01-02 03:04:05.500000000 +0000"))
    );
    assert_eq!(
        run_l(&["--time-style=long-iso"]),
        ok(&t("2020-01-02 03:04"))
    );
    assert_eq!(run_l(&["--time-style=iso"]), ok(&t("2020-01-02 ")));
    assert_eq!(run_l(&["--time-style=+%s"]), ok(&t("1577934245")));
    let mut e = command(&dir, &["-lgG", "a10", "c.txt"]);
    e.env("TIME_STYLE", "long-iso").env("TZ", "JST-9");
    assert_eq!(result(e.output().unwrap()), ok(&t("2020-01-02 12:04")));
    assert_eq!(
        run(&dir, &["-lgG", "--block-size=K", "c.txt"]),
        ok("-rw-r--r-- 1 1K Jan  2  2020 c.txt\n")
    );
    let (out, err, code) = run(&dir, &["-lgG", "lnk"]);
    // macOS のシンボリックリンクのモードは 755 のため、種類と大きさだけを見る
    assert!(out.starts_with('l') && out.contains(" 1 5 "), "{out}");
    assert!(out.ends_with(" lnk -> c.txt\n"), "{out}");
    assert_eq!((err.as_str(), code), ("", 0));
    assert_eq!(
        run(&dir, &["-lgGL", "lnk"]),
        ok("-rw-r--r-- 1 5 Jan  2  2020 lnk\n")
    );
    let (out, _, _) = run(&dir, &["-lgGD", "c.txt"]);
    assert_eq!(
        out,
        "  -rw-r--r-- 1 5 Jan  2  2020 c.txt\n//DIRED// 30 35\n\
         //DIRED-OPTIONS// --quoting-style=literal\n"
    );
}

#[test]
fn errors() {
    let dir = temp_dir("errors");
    let try_help = "Try 'ls --help' for more information.\n";
    let (out, err, code) = run(&dir, &["missing", "b"]);
    assert_eq!(out, "b\n");
    assert_eq!(
        err,
        format!("ls: cannot access 'missing': {}\n", os_error(2))
    );
    assert_eq!(code, 2);
    assert_eq!(
        run(&dir, &["--sort=x"]),
        (
            String::new(),
            format!(
                "ls: invalid argument 'x' for '--sort'\nValid arguments are:\n  - 'none'\n  - 'time'\n  \
                 - 'size'\n  - 'extension'\n  - 'version'\n  - 'width'\n{try_help}"
            ),
            1
        )
    );
    assert_eq!(
        run(&dir, &["-y"]),
        (
            String::new(),
            format!("ls: invalid option -- 'y'\n{try_help}"),
            2
        )
    );
    assert_eq!(
        run(&dir, &["-w", "x"]),
        (String::new(), "ls: invalid line width: 'x'\n".to_owned(), 2)
    );
    assert_eq!(
        run(&dir, &["-T", "x"]),
        (String::new(), "ls: invalid tab size: 'x'\n".to_owned(), 2)
    );
    assert_eq!(
        run(&dir, &["--block-size=x"]),
        (
            String::new(),
            "ls: invalid --block-size argument 'x'\n".to_owned(),
            2
        )
    );
    assert_eq!(
        run(&dir, &["-l", "--time-style=x"]),
        (
            String::new(),
            format!(
                "ls: invalid argument 'x' for 'time style'\nValid arguments are:\n  \
                 - [posix-]full-iso\n  - [posix-]long-iso\n  - [posix-]iso\n  - [posix-]locale\n  \
                 - +FORMAT (e.g., +%H:%M) for a 'date'-style format\n{try_help}"
            ),
            2
        )
    );
    assert_eq!(
        run(&dir, &["--zero", "--dired", "-l"]),
        (
            String::new(),
            "ls: --dired and --zero are incompatible\n".to_owned(),
            2
        )
    );
    let mut e = command(&dir, &["-C", "b"]);
    e.env("COLUMNS", "x").env("TABSIZE", "y");
    assert_eq!(
        result(e.output().unwrap()),
        (
            "b\n".to_owned(),
            "ls: ignoring invalid width in environment variable COLUMNS: 'x'\n\
             ls: ignoring invalid tab size in environment variable TABSIZE: 'y'\n"
                .to_owned(),
            0
        )
    );
}

#[test]
fn help_and_version() {
    let help = fsh_testutil::assert_help(BIN, &["--help"], "Usage: ls [OPTION]... [FILE]...\n");
    assert!(help.contains("  -Z, --context "), "{help}");
    fsh_testutil::assert_version(BIN, &["--version"], "ls");
}

/// 共通の接頭辞の長い名前の並べ替えと、複数列の幅の計算。
#[test]
fn common_prefix_names() {
    let dir = TempDir(std::env::temp_dir().join(format!("fsh-ls-{}-prefix", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    for f in [
        "report_10",
        "report_1",
        "report_",
        "report_2",
        "report_100000002",
        "report_100000001",
        "report_1 b",
        "report_1b",
        "Z",
        "a",
    ] {
        std::fs::write(dir.join(f), "").unwrap();
    }
    assert_eq!(
        run(&dir, &["-C"]),
        ok("Z  report_   report_1 b  report_100000001  report_1b\n\
            a  report_1  report_10\t report_100000002  report_2\n")
    );
    assert_eq!(
        run(&dir, &["-C", "--quoting-style=shell-escape"]),
        ok(
            " Z   report_   'report_1 b'   report_100000001\t report_1b\n \
            a   report_1   report_10     report_100000002\t report_2\n"
        )
    );
    assert_eq!(
        run(&dir, &["-x"]),
        ok(
            "Z\t\t  a\t\t    report_    report_1  report_1 b  report_10\n\
            report_100000001  report_100000002  report_1b  report_2\n"
        )
    );
    assert_eq!(
        run(&dir, &["-r", "--quoting-style=c"]),
        ok(
            "\"report_2\"\n\"report_1b\"\n\"report_100000002\"\n\"report_100000001\"\n\
            \"report_10\"\n\"report_1 b\"\n\"report_1\"\n\"report_\"\n\"a\"\n\"Z\"\n"
        )
    );
}

/// `-q` は、表示できない 1 文字を 1 つの `?` にする。glibc と同じく、U+10FFFF を超える並びも
/// 1 文字、サロゲートは 1 バイトずつ不正、末尾で途切れた並びは全体で 1 つとする。
#[cfg(target_os = "linux")]
#[test]
fn question_marks_beyond_unicode() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let dir = temp_dir("beyond");
    let sub = dir.join("sub");
    std::fs::create_dir(&sub).unwrap();
    let names: [&[u8]; 5] = [
        b"1\xf4\x90\x80\x80.",
        b"2\xfd\xbf\xbf\xbf\xbf\xbf.",
        b"3\xed\xa0\x80.",
        b"4\xe0\x80",
        b"5\xf4\x90\x80",
    ];
    for name in names {
        std::fs::write(sub.join(OsStr::from_bytes(name)), "").unwrap();
    }
    let mut c = command(&sub, &["-q"]);
    c.env("LC_ALL", "C.UTF-8");
    assert_eq!(result(c.output().unwrap()), ok("1?.\n2?.\n3???.\n4?\n5?\n"));
}

/// 書き込みは成功し、終了時の標準出力の `close` で初めて失敗が分かった場合も、GNU と同じく失敗として報告する。
#[test]
fn stdout_close_errors_are_reported() {
    let dir = fsh_testutil::workdir!("stdout_close_errors");
    std::fs::write(dir.join("in"), "a\n").unwrap();
    let args = &["in"];
    let Some(out) = fsh_testutil::run_with_close_failure(BIN, args, &dir, "so", Some("so")) else {
        return;
    };
    assert_eq!(out.stderr, "ls: write error: Input/output error\n");
    assert_eq!(out.code, Some(2));
}

/// 更新時刻が 2038 年より後の項目 (32bit の glibc の `time_t` が 32 ビットの版の `stat` は `EOVERFLOW` に
/// なる)。
#[cfg(unix)]
#[test]
fn mtime_after_2038() {
    let dir = temp_dir("y2038");
    std::fs::write(dir.join("f"), "").unwrap();
    let far = std::time::UNIX_EPOCH + std::time::Duration::from_secs(2_300_000_000);
    std::fs::File::open(dir.join("f"))
        .unwrap()
        .set_modified(far)
        .unwrap();
    let (out, err, code) = run(&dir, &["-l", "--time-style=+%s %Y", "f"]);
    assert_eq!((err.as_str(), code), ("", 0));
    assert!(out.ends_with(" 0 2300000000 2042 f\n"), "{out}");
}

/// `-q` は、行・段落の区切り (U+2028・U+2029)・非文字も `?` にする (glibc の `wcwidth` が -1)。
#[cfg(target_os = "linux")]
#[test]
fn hide_unprintable_characters() {
    let d = temp_dir("hide-unprintable");
    let d = d.join("names");
    std::fs::create_dir(&d).unwrap();
    for n in [
        "a\u{2028}",
        "b\u{ffff}",
        "c\u{fdd0}",
        "d\u{85}",
        "e\u{3042}",
    ] {
        std::fs::write(d.join(n), "").unwrap();
    }
    let mut c = command(&d, &["-1q"]);
    c.env("LC_ALL", "C.UTF-8");
    assert_eq!(
        result(c.output().unwrap()),
        ok("a?\nb?\nc?\nd?\ne\u{3042}\n")
    );
}
