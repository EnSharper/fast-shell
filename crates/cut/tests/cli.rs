//! `cut` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `cut` の出力に合わせている。

use fsh_testutil::workdir;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_cut");

fn cut_env(dir: &Path, args: &[&str], stdin: &[u8], env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(dir)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", "C");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // 出力が大きい場合に詰まらないよう、標準入力は別スレッドで書く
    let mut child_stdin = child.stdin.take().unwrap();
    let stdin = stdin.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = child_stdin.write_all(&stdin);
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    out
}

/// 標準入力から読み、標準出力を返す (エラー出力が無く、終了コード 0 であることを確認する)。
fn cut(args: &[&str], stdin: &[u8]) -> Vec<u8> {
    let out = cut_env(Path::new("."), args, stdin, &[]);
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0));
    out.stdout
}

/// 使い方の誤り。標準エラーの 1 行目 (`cut: ` の後ろ) を返す。
fn usage_error(args: &[&str]) -> String {
    usage_error_env(args, &[])
}

fn usage_error_env(args: &[&str], env: &[(&str, &str)]) -> String {
    let out = cut_env(Path::new("."), args, b"", env);
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    let err = String::from_utf8(out.stderr).unwrap();
    let msg = err
        .strip_prefix("cut: ")
        .and_then(|e| e.strip_suffix("\nTry 'cut --help' for more information.\n"))
        .unwrap_or_else(|| panic!("unexpected stderr: {err:?}"));
    msg.to_owned()
}

#[test]
fn bytes_and_characters() {
    assert_eq!(cut(&["-b", "2-3,5"], b"abcdef\nxy\n"), b"bce\ny\n");
    // -c もバイト単位 (GNU 9.4 と同じ)
    assert_eq!(cut(&["-c", "1-2"], "αβγ\n".as_bytes()), "α\n".as_bytes());
    assert_eq!(cut(&["-c", "1"], "αβγ\n".as_bytes()), b"\xce\n");
    assert_eq!(cut(&["-n", "-b", "-2"], b"abc\n"), b"ab\n");
    // 範囲の外の行は空行になり、行末で終わらない最後の行にも行末を付ける
    assert_eq!(cut(&["-b", "5-"], b"abc\nabcdefg"), b"\nefg\n");
    assert_eq!(cut(&["-b", "1"], b""), b"");
    assert_eq!(cut(&["-b", "3,1"], b"abc\n"), b"ac\n");
}

#[test]
fn bytes_output_delimiter() {
    // 指定したときだけ範囲の間に区切りを出力する。重なる範囲はまとめ、隣接するだけの範囲はまとめない
    assert_eq!(cut(&["-b", "1-2,3-4,6"], b"abcdefg\n"), b"abcdf\n");
    assert_eq!(
        cut(&["-b", "1-2,3-4,6", "--output-delimiter=:"], b"abcdefg\n"),
        b"ab:cd:f\n"
    );
    assert_eq!(
        cut(&["-b", "1-3,2-4", "--output-delimiter=:"], b"abcdef\n"),
        b"abcd\n"
    );
    // 空の出力の区切りは NUL
    assert_eq!(
        cut(&["-b", "1,3", "--output-delimiter="], b"abc\n"),
        b"a\0c\n"
    );
    assert_eq!(
        cut(
            &["-b", "2", "--complement", "--output-delimiter=::"],
            b"abcd\n"
        ),
        b"a::cd\n"
    );
}

#[test]
fn fields() {
    let input = b"a\tb\tc\td\nno delimiter\n1\t2\n";
    assert_eq!(cut(&["-f", "2"], input), b"b\nno delimiter\n2\n");
    assert_eq!(cut(&["-f", "2,4"], input), b"b\td\nno delimiter\n2\n");
    assert_eq!(cut(&["-f", "3-"], input), b"c\td\nno delimiter\n\n");
    assert_eq!(cut(&["-s", "-f", "1,3"], input), b"a\tc\n1\n");
    assert_eq!(
        cut(&["-f", "2-", "--output-delimiter", ", "], input),
        b"b, c, d\nno delimiter\n2\n"
    );
    assert_eq!(
        cut(
            &["-d:", "-f1,7", "--complement"],
            b"root:x:0:0:root:/root:/bin/bash\n"
        ),
        b"x:0:0:root:/root\n"
    );
    // 区切りの直後で終わる行
    assert_eq!(cut(&["-f", "1,2", "--output-delimiter=|"], b"a\t"), b"a|\n");
    assert_eq!(cut(&["-f", "2"], b"a\tb"), b"b\n");
}

#[test]
fn zero_terminated_and_nul_delimiter() {
    assert_eq!(cut(&["-z", "-f", "2"], b"a\tb\0c\td\0"), b"b\0d\0");
    assert_eq!(cut(&["-z", "-b", "1"], b"ab\ncd\0ef"), b"a\0e\0");
    assert_eq!(cut(&["-d", "", "-f", "2"], b"a\0b\nc\n"), b"b\nc\n");
    // GNU と同じく、-z で溜めた先頭のフィールドの直後に入力が終わると行末を付けない
    assert_eq!(cut(&["-z", "-f", "2"], b"a\t"), b"");
    assert_eq!(cut(&["-z", "-f", "1"], b"a\t"), b"a\0");
    assert_eq!(cut(&["-z", "-s", "-f", "1"], b"a\t"), b"a");
}

#[test]
fn delimiter_equal_to_line_delimiter() {
    // 入力全体が 1 行になり、最後の区切りだけが行末になる
    assert_eq!(cut(&["-d", "\n", "-f", "2,3"], b"a\nb\nc\nd\n"), b"b\nc\n");
    assert_eq!(cut(&["-d", "\n", "-f", "1"], b"abc\n"), b"abc\n");
    assert_eq!(cut(&["-d", "\n", "-f", "2"], b"abc\n"), b"\n");
    assert_eq!(cut(&["-d", "\n", "-s", "-f", "2"], b"abc\n"), b"");
    assert_eq!(
        cut(
            &["-d", "\n", "-s", "-f", "1,2", "--output-delimiter=:"],
            b"abc\n"
        ),
        b"abc\n"
    );
    assert_eq!(cut(&["-z", "-d", "", "-f", "1,3"], b"a\0b\0c"), b"a\0c\0");
}

#[test]
fn large_input_crosses_buffers() {
    let mut input = Vec::new();
    let long_field = vec![b'x'; 700_000];
    for i in 0..3 {
        input.extend_from_slice(format!("f{i}\t").as_bytes());
        input.extend_from_slice(&long_field);
        input.extend_from_slice(b"\tlast\n");
    }
    let out = cut(&["-f", "2"], &input);
    assert_eq!(out.len(), 3 * (long_field.len() + 1));
    assert_eq!(
        cut(&["-f", "1,3"], &input),
        b"f0\tlast\nf1\tlast\nf2\tlast\n"
    );
    assert_eq!(cut(&["-s", "-f", "3"], &input), b"last\nlast\nlast\n");
    assert_eq!(cut(&["-b", "700004-"], &input), b"\tlast\n\tlast\n\tlast\n");
    // 区切りを含まない巨大な行
    let out = cut(&["-f", "2"], &long_field);
    assert_eq!(out.len(), long_field.len() + 1);
}

#[test]
fn list_errors() {
    assert_eq!(usage_error(&["-f", "0"]), "fields are numbered from 1");
    assert_eq!(
        usage_error(&["-b", "0-3"]),
        "byte/character positions are numbered from 1"
    );
    assert_eq!(
        usage_error(&["-f", "-"]),
        "invalid range with no endpoint: -"
    );
    assert_eq!(usage_error(&["-f", "3-1"]), "invalid decreasing range");
    assert_eq!(usage_error(&["-f", "1-2-3"]), "invalid field range");
    assert_eq!(
        usage_error(&["-c", "1--"]),
        "invalid byte or character range"
    );
    assert_eq!(usage_error(&["-f", "1,x2"]), "invalid field value 'x2'");
    assert_eq!(
        usage_error(&["-b", "1;"]),
        "invalid byte/character position ';'"
    );
    assert_eq!(
        usage_error(&["-f", "18446744073709551615"]),
        "field number '18446744073709551615' is too large"
    );
    assert_eq!(
        usage_error(&["-c", "99999999999999999999,1"]),
        "byte/character offset '99999999999999999999' is too large"
    );
    assert_eq!(
        usage_error_env(&["-f", "x"], &[("LC_ALL", "C.UTF-8")]),
        "invalid field value \u{2018}x\u{2019}"
    );
}

#[test]
fn option_errors() {
    assert_eq!(
        usage_error(&[]),
        "you must specify a list of bytes, characters, or fields"
    );
    assert_eq!(
        usage_error(&["-b1", "-f2"]),
        "only one list may be specified"
    );
    assert_eq!(
        usage_error(&["-f1", "-d", "ab"]),
        "the delimiter must be a single character"
    );
    assert_eq!(
        usage_error(&["-b1", "-d:"]),
        "an input delimiter may be specified only when operating on fields"
    );
    assert_eq!(
        usage_error(&["-c1", "-s"]),
        "suppressing non-delimited lines makes sense\n\tonly when operating on fields"
    );
    assert_eq!(usage_error(&["-x"]), "invalid option -- 'x'");
    assert_eq!(
        usage_error(&["-f1", "--output"]),
        "option '--output-delimiter' requires an argument"
    );
    assert_eq!(
        usage_error(&["--c=1"]),
        "option '--c=1' is ambiguous; possibilities: '--characters' '--complement'"
    );
}

/// 存在しないファイルのエラーの文面。Unix では GNU と同じ `No such file or directory`、
/// Windows では OS の文言になる (cut 本体と同じく `fsh_common::io_error_message` で作る)。
fn not_found() -> String {
    // ENOENT (Unix) と ERROR_FILE_NOT_FOUND (Windows) はどちらも 2
    fsh_common::io_error_message(&std::io::Error::from_raw_os_error(2))
}

#[test]
fn file_errors() {
    let dir = workdir!("files");
    std::fs::write(dir.join("a"), b"1\t2\n").unwrap();
    std::fs::create_dir(dir.join("sub")).unwrap();
    let out = cut_env(
        &dir,
        &["-f2", "a", "missing", "sub", "a b", "-"],
        b"x\ty\n",
        &[],
    );
    assert_eq!(out.stdout, b"2\ny\n");
    let enoent = not_found();
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        format!(
            "cut: missing: {enoent}\n\
             cut: sub: Is a directory\n\
             cut: 'a b': {enoent}\n"
        )
    );
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn posixly_correct() {
    let dir = workdir!("posix");
    std::fs::write(dir.join("a"), b"1\t2\n").unwrap();
    let out = cut_env(&dir, &["-f1", "a", "-s"], b"", &[("POSIXLY_CORRECT", "1")]);
    assert_eq!(out.stdout, b"1\n");
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        format!("cut: -s: {}\n", not_found())
    );
    let out = cut_env(&dir, &["-f1", "a", "-s"], b"", &[]);
    assert_eq!(out.stdout, b"1\n");
    assert_eq!(out.status.code(), Some(0));
}

#[test]
fn help_and_version() {
    let help = fsh_testutil::assert_help(BIN, &["--help"], "Usage: cut OPTION... [FILE]...\n");
    // --help は他の引数の誤りより先に処理する (GNU と同じ)
    assert_eq!(fsh_testutil::assert_help(BIN, &["--he", "-f0"], ""), help);
    fsh_testutil::assert_version(BIN, &["--version"], "cut");
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    let dir = workdir!("full");
    std::fs::write(dir.join("a"), b"1\t2\n").unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(BIN)
            .args(args)
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .stdout(fsh_testutil::dev_full())
            .output()
            .unwrap();
        (String::from_utf8(out.stderr).unwrap(), out.status.code())
    };
    assert_eq!(
        run(&["-f1", "a"]),
        (
            "cut: write error: No space left on device\n".to_owned(),
            Some(1)
        )
    );
    // エラーメッセージの前の書き出しで失敗した後に出力が無ければ errno を表示しない (GNU と同じ)
    assert_eq!(
        run(&["-f1", "a", "missing"]),
        (
            "cut: missing: No such file or directory\ncut: write error\n".to_owned(),
            Some(1)
        )
    );
}

/// 大きな入出力が続いたら、既定の容量のパイプを広げる (`fsh_common::pipegrow`)。
#[cfg(target_os = "linux")]
#[test]
fn large_transfers_grow_the_pipes() {
    let cmd = || {
        let mut cmd = Command::new(BIN);
        cmd.args(["-b", "1-"]).env("LC_ALL", "C");
        cmd
    };
    let input = b"0123456789abcdefghijklmnopqrstuvwxyz\n".repeat(200_000);
    let Some((stdin, stdout, out)) = fsh_testutil::pipe_capacities(cmd(), &input) else {
        return;
    };
    // 出力は 64 KiB 以下ずつ書くので広げない
    assert_eq!((stdin, stdout), (256 << 10, 64 << 10));
    assert!(out.len() >= input.len());
    // 小さい入力では変えない
    let small = &input[..10_000];
    let got = fsh_testutil::pipe_capacities(cmd(), small).map(|g| (g.0, g.1));
    assert_eq!(got.unwrap_or((64 << 10, 64 << 10)), (64 << 10, 64 << 10));
}

/// 1 行 (`head` の行の後の、改行の無い 100 MiB) を溜めるメモリが足りなければ、それまでの出力を書き出して
/// `memory exhausted` で終わる (GNU の `xalloc_die`)。
#[cfg(target_os = "linux")]
#[test]
fn memory_exhausted() {
    let dir = std::env::temp_dir().join(format!("fsh-cut-memory-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("big"), "head\n").unwrap();
    let f = std::fs::File::options()
        .write(true)
        .open(dir.join("big"))
        .unwrap();
    f.set_len(100 << 20).unwrap();
    // アドレス空間を 64 MiB までに制限する
    let out = Command::new("sh")
        .args(["-c", "ulimit -v 65536; exec \"$0\" \"$@\"", BIN])
        .args(["-f2", "big"])
        .env("LC_ALL", "C")
        .current_dir(&dir)
        .output()
        .unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "cut: memory exhausted\n"
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "head\n");
    assert_eq!(out.status.code(), Some(1));
}

/// 空行と、選択する位置より短い行が続く入力 (空行はまとめて出力する)。
#[test]
fn blank_and_short_lines() {
    for n in [0usize, 1, 2, 7, 8, 9, 15, 16, 17, 63, 64, 65, 70_000] {
        for delim in *b"\n\0" {
            let mut input = Vec::new();
            let mut expected = Vec::new();
            for (line, cut) in [("abcdef", "bcef"), ("a", ""), ("ab", "b"), ("abcd", "bc")] {
                input.extend_from_slice(line.as_bytes());
                expected.extend_from_slice(cut.as_bytes());
                input.resize(input.len() + n + 1, delim);
                expected.resize(expected.len() + n + 1, delim);
            }
            let args: &[&str] = if delim == 0 {
                &["-z", "-b", "2-3,5-"]
            } else {
                &["-b", "2-3,5-"]
            };
            assert_eq!(cut(args, &input), expected, "n={n} delim={delim}");
        }
    }
}

/// 標準入力と同じファイルに書いて、`close` で初めて分かるエラーを見落とさない。
#[test]
fn stdin_close_error() {
    let dir = fsh_testutil::fresh_dir(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("stdin_close_error"),
    );
    std::fs::write(dir.join("f"), "").unwrap();
    // (標準出力も同じファイルか, メッセージ)
    for (same, message) in [(false, "-"), (true, "write error")] {
        let Some(mut cmd) = fsh_testutil::close_failure_command(BIN, &["-c1"], &dir, "f") else {
            return;
        };
        let f = std::fs::File::options()
            .read(true)
            .write(true)
            .open(dir.join("f"))
            .unwrap();
        if same {
            cmd.stdout(f.try_clone().unwrap());
        }
        let out = cmd.stdin(f).output().unwrap();
        assert_eq!(
            fsh_testutil::stderr_of(&out),
            format!("cut: {message}: Input/output error\n")
        );
        assert_eq!(out.status.code(), Some(1));
    }
}

/// 写像する大きさのファイルがページの境界で終わる場合も、終わりを越えて読まない。
#[test]
fn file_ending_at_page_boundary() {
    const LEN: usize = 2 * 1024 * 1024;
    let dir = workdir!("page_boundary");
    for tail in [&b"k:v"[..], b"k:v\n", b"key:value\n\n"] {
        // 行の長さは 0〜37 バイト
        let mut data = Vec::new();
        let mut n = 0;
        while data.len() + 64 < LEN - tail.len() {
            data.extend_from_slice(b"k:");
            data.resize(data.len() + n % 36, b'v');
            data.push(b'\n');
            n += 1;
        }
        data.resize(LEN - tail.len() - 1, b'x');
        data.push(b'\n');
        data.extend_from_slice(tail);
        assert_eq!(data.len(), LEN);
        std::fs::write(dir.join("f"), &data).unwrap();
        for (args, first) in [(["-d:", "-f2", "f"], false), (["-b", "1-2,4-", "f"], true)] {
            let mut want = Vec::new();
            for line in data
                .strip_suffix(b"\n")
                .unwrap_or(&data)
                .split(|&b| b == b'\n')
            {
                if first {
                    want.extend_from_slice(&line[..line.len().min(2)]);
                    want.extend_from_slice(line.get(3..).unwrap_or_default());
                } else {
                    let field = line.iter().position(|&b| b == b':');
                    want.extend_from_slice(field.map_or(line, |at| &line[at + 1..]));
                }
                want.push(b'\n');
            }
            let out = cut_env(&dir, &args, b"", &[]);
            assert!(out.stdout == want && out.status.success(), "{args:?}");
        }
    }
}
