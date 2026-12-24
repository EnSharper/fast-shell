//! `tac` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `tac` の出力に合わせている。

use fsh_testutil::{stderr_of, workdir};
use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_tac");

fn command(dir: &Path, args: &[&str], locale: &str) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(dir)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", locale);
    cmd
}

/// 標準入力をパイプで与えて実行する。
fn run_in(dir: &Path, args: &[&str], stdin: &[u8], locale: &str) -> Output {
    let mut child = command(dir, args, locale)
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

/// C ロケールで標準入力から読み、標準出力を返す (標準エラーが空で終了コード 0 であることを確認する)。
fn tac(args: &[&str], stdin: &[u8]) -> Vec<u8> {
    tac_locale(args, stdin, "C")
}

fn tac_locale(args: &[&str], stdin: &[u8], locale: &str) -> Vec<u8> {
    let out = run_in(Path::new("."), args, stdin, locale);
    assert!(out.stderr.is_empty(), "{}", stderr_of(&out));
    assert_eq!(out.status.code(), Some(0));
    out.stdout
}

/// 存在しないファイルのエラーの文言 (OS による)。
fn not_found() -> String {
    // ENOENT (Unix) と ERROR_FILE_NOT_FOUND (Windows) はどちらも 2
    fsh_common::io_error_message(&std::io::Error::from_raw_os_error(2))
}

/// 期待値を素朴に計算する (改行区切り、区切りは前のレコードの末尾)。
fn reverse_lines(data: &[u8]) -> Vec<u8> {
    let mut records: Vec<&[u8]> = data.split_inclusive(|&b| b == b'\n').collect();
    records.reverse();
    records.concat()
}

#[test]
fn basic_lines() {
    assert_eq!(tac(&[], b"a\nb\nc\n"), b"c\nb\na\n");
    // 末尾に改行が無い場合は最後の行に改行が付かない
    assert_eq!(tac(&[], b"a\nb\nc"), b"cb\na\n");
    assert_eq!(tac(&[], b""), b"");
    assert_eq!(tac(&[], b"\n"), b"\n");
    assert_eq!(tac(&["-"], b"x\ny\n"), b"y\nx\n");
}

#[test]
fn before() {
    assert_eq!(tac(&["-b"], b"a\nb\nc\n"), b"\n\nc\nba");
    assert_eq!(tac(&["--before", "-s", "::"], b"a::b::c::"), b"::::c::ba");
}

#[test]
fn separator_string() {
    assert_eq!(tac(&["-s", "::"], b"a::b::c"), b"cb::a::");
    assert_eq!(tac(&["--separator=x"], b"1x2x3x"), b"3x2x1x");
    // 空の区切りは NUL として扱う
    assert_eq!(tac(&["-s", ""], b"a\0b\0c"), b"cb\0a\0");
}

#[test]
fn self_overlapping_separator_matches_gnu_block_boundaries() {
    // GNU は 8192 バイトのブロックの境界で、直前の一致と重なる一致を見つける
    let mut data = vec![b'x'; 8191];
    data.extend_from_slice(b"aaa");
    let mut expected = b"a".to_vec();
    expected.extend_from_slice(&data[..8193]);
    assert_eq!(tac(&["-s", "aa"], &data), expected);
    // ブロックの境界にかからなければ右から重ならないように探す
    assert_eq!(tac(&["-s", "aa"], b"xaaa"), b"xaaa");
    assert_eq!(tac(&["-s", "aa"], b"aaaab"), b"baaaa");
}

#[test]
fn regex_separator() {
    // `+` は演算子、`\+` はリテラル
    assert_eq!(tac(&["-r", "-s", "[0-9]\\+"], b"a1b22c333"), b"a1b22c333");
    assert_eq!(
        tac(&["-r", "-b", "-s", "[0-9]+"], b"a1b22c333"),
        b"3332c21ba"
    );
    assert_eq!(tac(&["-r", "-s", "."], b"abc"), b"cba");
    assert_eq!(tac(&["-rs", "a\\|b"], b"xaybz"), b"zybxa");
    assert_eq!(tac(&["-rs", "^a"], b"ab\naa\n"), b"a\nb\naa");
    assert_eq!(tac(&["-rs", "\\(a\\)\\1"], b"1aa2aa3"), b"32aa1aa");
}

#[test]
fn regex_multibyte() {
    // UTF-8 では `.` が 1 文字に一致する
    assert_eq!(
        tac_locale(&["-r", "-s", "."], "aé\n".as_bytes(), "C.UTF-8"),
        "\néa".as_bytes()
    );
    assert_eq!(
        tac_locale(&["-r", "-s", "."], "aé\n".as_bytes(), "C"),
        b"\n\xa9\xc3a"
    );
    // `\w` は非 ASCII の英字にも一致し、不正なバイトには一致しない
    assert_eq!(
        tac_locale(&["-r", "-s", "\\w"], b"\xc3\xa9\xffc", "C.UTF-8"),
        b"\xffc\xc3\xa9"
    );
}

#[test]
fn regex_errors() {
    let cases: [(&[&str], &str); 9] = [
        (&["-r", "-s", "["], "tac: Invalid regular expression\n"),
        (&["-r", "-s", "a[^"], "tac: Invalid regular expression\n"),
        (&["-r", "-s", ""], "tac: separator cannot be empty\n"),
        (&["-r", "-s", "\\("], "tac: Unmatched ( or \\(\n"),
        (&["-r", "-s", "a\\)"], "tac: Unmatched ) or \\)\n"),
        (&["-r", "-s", "[a"], "tac: Unmatched [, [^, [:, [., or [=\n"),
        (&["-r", "-s", "a\\"], "tac: Trailing backslash\n"),
        (
            &["-r", "-s", "\\(a\\)\\|\\1"],
            "tac: Invalid back reference\n",
        ),
        (&["-r", "-s", "[a-c-e]"], "tac: Invalid range end\n"),
    ];
    for (args, msg) in cases {
        let out = run_in(Path::new("."), args, b"abc\n", "C");
        assert_eq!(stderr_of(&out), msg, "{args:?}");
        assert!(out.stdout.is_empty());
        assert_eq!(out.status.code(), Some(1));
    }
    let out = run_in(Path::new("."), &["-r", "-s", "[a-é]"], b"", "C.UTF-8");
    assert_eq!(stderr_of(&out), "tac: Invalid collation character\n");
}

#[test]
fn files_and_errors() {
    let dir = workdir!("files");
    std::fs::write(dir.join("f1"), b"x\n").unwrap();
    std::fs::write(dir.join("f2"), b"y\nz").unwrap();
    let out = command(&dir, &["f1", "nonexist", "f2"], "C")
        .output()
        .unwrap();
    assert_eq!(out.stdout, b"x\nzy\n");
    assert_eq!(
        stderr_of(&out),
        format!(
            "tac: failed to open 'nonexist' for reading: {}\n",
            not_found()
        )
    );
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn usage_errors() {
    let out = run_in(Path::new("."), &["-x"], b"", "C");
    assert_eq!(
        stderr_of(&out),
        "tac: invalid option -- 'x'\nTry 'tac --help' for more information.\n"
    );
    assert_eq!(out.status.code(), Some(1));
    let out = run_in(Path::new("."), &["-s"], b"", "C");
    assert_eq!(
        stderr_of(&out),
        "tac: option requires an argument -- 's'\nTry 'tac --help' for more information.\n"
    );
    fsh_testutil::assert_help(
        env!("CARGO_BIN_EXE_tac"),
        &["--help"],
        "Usage: tac [OPTION]... [FILE]...\n",
    );
    fsh_testutil::assert_version(env!("CARGO_BIN_EXE_tac"), &["--version"], "tac");
}

#[test]
fn posixly_correct() {
    let dir = workdir!("posix");
    std::fs::write(dir.join("f"), b"a\nb\n").unwrap();
    let out = command(&dir, &["f", "-b"], "C")
        .env("POSIXLY_CORRECT", "1")
        .output()
        .unwrap();
    assert_eq!(out.stdout, b"b\na\n");
    assert_eq!(
        stderr_of(&out),
        format!("tac: failed to open '-b' for reading: {}\n", not_found())
    );
}

#[test]
fn large_input_file_and_pipe() {
    let dir = workdir!("large");
    let mut data = Vec::new();
    for i in 0..200_000 {
        data.extend_from_slice(format!("line {i} {}\n", "x".repeat(i % 97)).as_bytes());
    }
    // 長いレコード (バッファを広げる)
    data.extend_from_slice(&vec![b'q'; 3_000_000]);
    data.extend_from_slice(b"\nend");
    let path = dir.join("big");
    std::fs::write(&path, &data).unwrap();
    let expected = reverse_lines(&data);
    let out = command(&dir, &["big", "big"], "C").output().unwrap();
    assert_eq!(out.stdout.len(), expected.len() * 2);
    assert!(out.stdout[..expected.len()] == expected[..]);
    assert_eq!(tac(&[], &data), expected);
}

#[test]
fn stdin_regular_file_from_offset() {
    // 標準入力が通常ファイルなら、現在の位置によらずファイル全体を処理する (GNU と同じ)
    let dir = workdir!("offset");
    let path = dir.join("f");
    std::fs::write(&path, b"1\n2\n3\n").unwrap();
    let mut file = File::open(&path).unwrap();
    file.seek(SeekFrom::Start(2)).unwrap();
    let out = command(&dir, &[], "C").stdin(file).output().unwrap();
    assert_eq!(out.stdout, b"3\n2\n1\n");
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    let dir = workdir!("full");
    std::fs::write(dir.join("small"), b"abc\n").unwrap();
    std::fs::write(dir.join("mid"), vec![b'a'; 6756]).unwrap();
    for (name, msg) in [
        ("small", "tac: write error: No space left on device\n"),
        ("mid", "tac: write error\n"),
    ] {
        let out = command(&dir, &[name], "C")
            .stdout(fsh_testutil::dev_full())
            .output()
            .unwrap();
        assert_eq!(stderr_of(&out), msg, "{name}");
        assert_eq!(out.status.code(), Some(1));
    }
}

#[cfg(unix)]
#[test]
fn directory() {
    let dir = workdir!("dir");
    std::fs::create_dir(dir.join("d")).unwrap();
    let out = command(&dir, &["d"], "C").output().unwrap();
    assert!(stderr_of(&out).starts_with("tac: d: read error: "));
    assert_eq!(out.status.code(), Some(1));
}

/// 大きな入出力が続いたら、既定の容量のパイプを広げる (`fsh_common::pipegrow`)。
#[cfg(target_os = "linux")]
#[test]
fn large_transfers_grow_the_pipes() {
    let cmd = || {
        let mut cmd = Command::new(BIN);
        cmd.env("LC_ALL", "C");
        cmd
    };
    let input = b"0123456789abcdefghijklmnopqrstuvwxyz\n".repeat(200_000);
    let Some((stdin, stdout, out)) = fsh_testutil::pipe_capacities(cmd(), &input) else {
        return;
    };
    assert_eq!((stdin, stdout), (256 << 10, 256 << 10));
    assert!(out.len() >= input.len());
    // 小さい入力では変えない
    let small = &input[..10_000];
    let got = fsh_testutil::pipe_capacities(cmd(), small).map(|g| (g.0, g.1));
    assert_eq!(got.unwrap_or((64 << 10, 64 << 10)), (64 << 10, 64 << 10));
}

/// 1 つのメッセージで送れない大きさの出力は、GNU と同じ単位に分けてソケットへ送る。
#[cfg(target_os = "linux")]
#[test]
fn long_messages() {
    let dir = fsh_testutil::fresh_dir(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("long_messages"),
    );
    let path = dir.join("f");
    let data = b"0123456\n".repeat(50_000);
    std::fs::write(&path, &data).expect("write");
    let mut cmd = Command::new(BIN);
    cmd.args(["-"]);
    // 1 つ目は、上限が 4 KiB と 8 KiB の間になる大きさ
    for send_buffer in [3000, 30_000] {
        cmd.stdin(std::fs::File::open(&path).expect("open"));
        fsh_testutil::assert_long_messages(&mut cmd, send_buffer, &data, 4096);
    }
}
