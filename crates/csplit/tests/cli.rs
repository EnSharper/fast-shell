//! `csplit` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `csplit` の出力に合わせている。

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_csplit");

/// テストごとの作業ディレクトリ (`target/tmp` 以下)。
fn workdir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("csplit-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `dir` で標準入力を与えて実行する。
fn run_in(dir: &Path, args: &[&str], stdin: &[u8], locale: &str) -> Output {
    let mut child = Command::new(BIN)
        .args(args)
        .current_dir(dir)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", locale)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut child_stdin = child.stdin.take().unwrap();
    let stdin = stdin.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = child_stdin.write_all(&stdin);
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    out
}

/// 作業ディレクトリのファイルと中身。
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            (
                e.file_name().into_string().unwrap(),
                std::fs::read(e.path()).unwrap(),
            )
        })
        .collect()
}

/// 実行結果 (終了コード・標準出力・標準エラー・作られたファイル)。
struct Run {
    code: i32,
    stdout: String,
    stderr: String,
    files: BTreeMap<String, Vec<u8>>,
}

fn csplit(name: &str, args: &[&str], stdin: &[u8]) -> Run {
    csplit_locale(name, args, stdin, "C")
}

fn csplit_locale(name: &str, args: &[&str], stdin: &[u8], locale: &str) -> Run {
    let dir = workdir(name);
    let out = run_in(&dir, args, stdin, locale);
    Run {
        code: out.status.code().unwrap(),
        stdout: String::from_utf8(out.stdout).unwrap(),
        stderr: String::from_utf8(out.stderr).unwrap(),
        files: files(&dir),
    }
}

fn seq(n: u32) -> Vec<u8> {
    (1..=n)
        .map(|i| format!("{i}\n"))
        .collect::<String>()
        .into_bytes()
}

fn file_map(entries: &[(&str, &str)]) -> BTreeMap<String, Vec<u8>> {
    entries
        .iter()
        .map(|(k, v)| (k.to_string(), v.as_bytes().to_vec()))
        .collect()
}

#[test]
fn line_numbers_with_repeat() {
    let r = csplit("repeat", &["-", "3", "{2}"], &seq(10));
    assert_eq!(
        (r.code, r.stdout.as_str(), r.stderr.as_str()),
        (0, "4\n6\n6\n5\n", "")
    );
    assert_eq!(
        r.files,
        file_map(&[
            ("xx00", "1\n2\n"),
            ("xx01", "3\n4\n5\n"),
            ("xx02", "6\n7\n8\n"),
            ("xx03", "9\n10\n"),
        ])
    );
}

#[test]
fn line_number_out_of_range_removes_files() {
    let r = csplit("forever", &["-", "3", "{*}"], &seq(10));
    assert_eq!(r.code, 1);
    assert_eq!(r.stdout, "4\n6\n6\n5\n");
    assert_eq!(
        r.stderr,
        "csplit: '3': line number out of range on repetition 3\n"
    );
    assert!(r.files.is_empty());
    // -k なら残す
    let r = csplit("forever-k", &["-k", "-", "3", "{*}"], &seq(10));
    assert_eq!(r.code, 1);
    assert_eq!(r.files.len(), 4);
}

#[test]
fn regex_repeat_forever() {
    let r = csplit("regex", &["-", "/--/", "{*}"], b"a\n--\nb\n--\nc");
    assert_eq!((r.code, r.stdout.as_str()), (0, "2\n5\n4\n"));
    assert_eq!(
        r.files,
        file_map(&[("xx00", "a\n"), ("xx01", "--\nb\n"), ("xx02", "--\nc")])
    );
    let r = csplit(
        "suppress",
        &["--suppress-matched", "-z", "-", "/--/", "{*}"],
        b"a\n--\nb\n--\nc",
    );
    assert_eq!((r.code, r.stdout.as_str()), (0, "2\n2\n1\n"));
    assert_eq!(
        r.files,
        file_map(&[("xx00", "a\n"), ("xx01", "b\n"), ("xx02", "c")])
    );
}

#[test]
fn skip_and_offsets() {
    let r = csplit(
        "skip",
        &["-s", "-f", "p", "-b", "%03d.t", "-", "%x%", "/x/+1"],
        b"h\nx\n1\nx\n2\n",
    );
    assert_eq!((r.code, r.stdout.as_str(), r.stderr.as_str()), (0, "", ""));
    assert_eq!(
        r.files,
        file_map(&[("p000.t", "x\n1\nx\n"), ("p001.t", "2\n")])
    );
    let r = csplit("negative", &["-", "/4/-2"], &seq(6));
    assert_eq!((r.code, r.stdout.as_str()), (0, "2\n10\n"));
    let r = csplit("too-negative", &["-", "/5/-7"], &seq(10));
    assert_eq!(r.code, 1);
    assert_eq!(r.stdout, "0\n");
    assert_eq!(r.stderr, "csplit: '/5/-7': line number out of range\n");
}

#[test]
fn match_not_found() {
    let r = csplit("notfound", &["-", "/7/"], &seq(6));
    assert_eq!(r.code, 1);
    assert_eq!(r.stdout, "12\n");
    assert_eq!(r.stderr, "csplit: '/7/': match not found\n");
    assert!(r.files.is_empty());
    let r = csplit("notfound-k", &["-k", "-", "/3/", "/7/"], &seq(6));
    assert_eq!((r.code, r.stdout.as_str()), (1, "4\n8\n"));
    assert_eq!(
        r.files,
        file_map(&[("xx00", "1\n2\n"), ("xx01", "3\n4\n5\n6\n")])
    );
}

#[test]
fn bre_syntax() {
    let r = csplit("bre", &["-", "/[[:digit:]]\\{3\\}/"], b"ab\nAB\nfoo123\n");
    assert_eq!((r.code, r.stdout.as_str()), (0, "6\n7\n"));
    let r = csplit("plus", &["-", "/a\\+b/"], b"a+b\naab\n");
    assert_eq!((r.code, r.stdout.as_str()), (0, "4\n4\n"));
    let r = csplit_locale(
        "utf8",
        &["-", "/^.\\{4\\}$/"],
        "café\nx\n".as_bytes(),
        "C.UTF-8",
    );
    assert_eq!((r.code, r.stdout.as_str()), (0, "0\n8\n"));
    let r = csplit("bad-re", &["-", "/a\\{/"], &seq(3));
    assert_eq!(r.code, 1);
    assert_eq!(
        r.stderr,
        // gnulib の quote は `\\` を重ねる
        "csplit: '/a\\\\{/': invalid regular expression: Unmatched \\{\n"
    );
}

#[test]
fn argument_errors() {
    let cases: &[(&[&str], &str)] = &[
        (
            &[],
            "csplit: missing operand\nTry 'csplit --help' for more information.\n",
        ),
        (
            &["a"],
            "csplit: missing operand after 'a'\nTry 'csplit --help' for more information.\n",
        ),
        (
            &["-", "0"],
            "csplit: 0: line number must be greater than zero\n",
        ),
        (&["-", "x"], "csplit: 'x': invalid pattern\n"),
        (&["-", "/a"], "csplit: /a: closing delimiter '/' missing\n"),
        (
            &["-", "/a/x"],
            "csplit: '/a/x': integer expected after delimiter\n",
        ),
        (
            &["-", "3", "2"],
            "csplit: line number '2' is smaller than preceding line number, 3\n",
        ),
        (
            &["-", "1", "{x"],
            "csplit: '{x': '}' is required in repeat count\n",
        ),
        (
            &["-", "1", "{x}"],
            "csplit: '{x'}: integer required between '{' and '}'\n",
        ),
        (&["-n", "x", "-", "1"], "csplit: invalid number: 'x'\n"),
        (
            &["-n", "-1", "-", "1"],
            "csplit: invalid number: '-1': Numerical result out of range\n",
        ),
        (
            &["-b", "%s", "-", "1"],
            "csplit: invalid conversion specifier in suffix: s\n",
        ),
        (
            &["-b", "%#d", "-", "1"],
            "csplit: invalid flags in conversion specification: %#d\n",
        ),
        (
            &["-b", "ab", "-", "1"],
            "csplit: missing % conversion specification in suffix\n",
        ),
        (
            &["-b", "%d%d", "-", "1"],
            "csplit: too many % conversion specifications in suffix\n",
        ),
    ];
    for (i, (args, err)) in cases.iter().enumerate() {
        let r = csplit(&format!("err{i}"), args, &seq(10));
        assert_eq!((r.code, r.stderr.as_str()), (1, *err), "{args:?}");
        assert!(r.files.is_empty(), "{args:?}");
    }
    // OS のエラーの文言はプラットフォームで異なる (Linux では "No such file or directory")
    let enoent = fsh_common::io_error_message(&std::io::Error::from_raw_os_error(2));
    let r = csplit("err-nofile", &["nonexistent", "1"], &seq(10));
    assert_eq!(r.code, 1);
    assert_eq!(
        r.stderr,
        format!("csplit: cannot open 'nonexistent' for reading: {enoent}\n")
    );
    assert!(r.files.is_empty());
    // UTF-8 ロケールでは引用符が変わる
    let r = csplit_locale("err-utf8", &["-", "3", "2"], &seq(10), "C.UTF-8");
    assert_eq!(
        r.stderr,
        "csplit: line number ‘2’ is smaller than preceding line number, 3\n"
    );
}

#[test]
fn same_line_number_warning() {
    let r = csplit("same", &["-", "3", "3"], &seq(10));
    assert_eq!(r.code, 0);
    assert_eq!(r.stdout, "4\n0\n17\n");
    assert_eq!(
        r.stderr,
        "csplit: warning: line number '3' is the same as preceding line number\n"
    );
}

#[test]
fn empty_input() {
    let r = csplit("empty", &["-", "1"], b"");
    assert_eq!(
        (r.code, r.stderr.as_str()),
        (1, "csplit: input disappeared\n")
    );
    // GNU と同じく、このエラーでは作ったファイルを消さない
    assert_eq!(r.files, file_map(&[("xx00", "")]));
    let r = csplit("empty-forever", &["-", "/a/", "{*}"], b"");
    assert_eq!((r.code, r.stdout.as_str()), (0, "0\n"));
}

#[test]
fn suffix_formats_and_digits() {
    let r = csplit("digits", &["-n", "4", "-", "2"], &seq(3));
    assert_eq!(
        r.files,
        file_map(&[("xx0000", "1\n"), ("xx0001", "2\n3\n")])
    );
    let r = csplit("hex", &["-b", "%#04x", "-f", "", "-", "2", "{1}"], &seq(4));
    assert_eq!(r.code, 0);
    let names: Vec<_> = r.files.keys().cloned().collect();
    assert_eq!(names, ["0000", "0x01", "0x02"]);
}

#[test]
fn help_and_version() {
    let r = csplit("help", &["--help"], b"");
    assert_eq!(r.code, 0);
    assert!(r
        .stdout
        .starts_with("Usage: csplit [OPTION]... FILE PATTERN...\n"));
    let r = csplit("version", &["--version"], b"");
    assert_eq!(r.code, 0);
    assert!(r.stdout.starts_with("csplit (fast-shell) "));
}

/// シグナルを受けたら作ったファイルを消して、そのシグナルで終了する (GNU と同じ)。
#[cfg(unix)]
#[test]
fn signal_removes_files() {
    use std::os::unix::process::ExitStatusExt;
    use std::time::{Duration, Instant};

    for (name, args, kept) in [
        ("signal", &["-", "2", "/zzz/"][..], false),
        ("signal-k", &["-k", "-", "2", "/zzz/"][..], true),
    ] {
        let dir = workdir(name);
        let mut child = Command::new(BIN)
            .args(args)
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        // 標準入力を開いたままにして、2 つ目のファイルを作るまで待つ
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(b"1\n2\n3\n").unwrap();
        stdin.flush().unwrap();
        let start = Instant::now();
        while !dir.join("xx01").exists() {
            assert!(start.elapsed() < Duration::from_secs(10), "timeout");
            std::thread::sleep(Duration::from_millis(10));
        }
        let status = Command::new("kill")
            .args(["-TERM", &child.id().to_string()])
            .status()
            .unwrap();
        assert!(status.success());
        let status = child.wait().unwrap();
        drop(stdin);
        assert_eq!(status.signal(), Some(15), "{args:?}");
        assert_eq!(files(&dir).len(), if kept { 2 } else { 0 }, "{args:?}");
    }
}
