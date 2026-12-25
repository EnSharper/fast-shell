//! `head` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `head` の出力に合わせている。

use fsh_testutil::{stderr_of, workdir};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_head");

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(dir)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", "C");
    cmd
}

/// 標準入力をパイプで与えて実行する。
fn head_in(dir: &Path, args: &[&str], stdin: &[u8]) -> Output {
    let mut child = command(dir, args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // 出力が大きい場合に詰まらないよう、標準入力は別スレッドで書く。
    // 標準入力を最後まで読まない場合に書き込みが EPIPE になっても無視する
    let mut child_stdin = child.stdin.take().unwrap();
    let stdin = stdin.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = child_stdin.write_all(&stdin);
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    out
}

/// 標準入力から読み、標準出力を返す (標準エラーが空で終了コード 0 であることを確認する)。
fn head_stdin(args: &[&str], stdin: &[u8]) -> Vec<u8> {
    let out = head_in(Path::new("."), args, stdin);
    assert!(out.stderr.is_empty(), "{}", stderr_of(&out));
    assert_eq!(out.status.code(), Some(0));
    out.stdout
}

/// 標準入力を通常ファイル (位置 `offset` から) にして実行し、出力と処理後のファイル位置を返す。
fn head_file_stdin(path: &Path, offset: u64, args: &[&str]) -> (Vec<u8>, u64) {
    let mut file = File::open(path).unwrap();
    file.seek(SeekFrom::Start(offset)).unwrap();
    // 複製したハンドルはファイル位置を共有する
    let child_stdin = file.try_clone().unwrap();
    let out = command(Path::new("."), args)
        .stdin(child_stdin)
        .output()
        .unwrap();
    assert!(out.stderr.is_empty(), "{}", stderr_of(&out));
    assert_eq!(out.status.code(), Some(0));
    (out.stdout, file.stream_position().unwrap())
}

/// `1\n2\n...n\n`
fn numbered_lines(n: usize) -> Vec<u8> {
    (1..=n)
        .flat_map(|i| format!("{i}\n").into_bytes())
        .collect()
}

/// 先頭 `k` 行 (行末を含む)。
fn first_lines(data: &[u8], k: usize, sep: u8) -> &[u8] {
    let mut seen = 0;
    for (i, &b) in data.iter().enumerate() {
        if b == sep {
            seen += 1;
            if seen == k {
                return &data[..=i];
            }
        }
    }
    data
}

/// 末尾 `k` 行 (最後の行末の無い行も 1 行と数える) を除いた部分。
fn all_but_last_lines(data: &[u8], k: usize, sep: u8) -> &[u8] {
    let mut lines = data.iter().filter(|&&b| b == sep).count();
    if data.last().is_some_and(|&b| b != sep) {
        lines += 1;
    }
    if k >= lines {
        return b"";
    }
    first_lines(data, lines - k, sep)
}

#[test]
fn default_is_ten_lines() {
    let input = numbered_lines(20);
    assert_eq!(head_stdin(&[], &input), numbered_lines(10));
    assert_eq!(head_stdin(&["-"], b"a\nb"), b"a\nb");
    assert_eq!(head_stdin(&[], b""), b"");
}

#[test]
fn lines_and_bytes_from_pipe() {
    let input = numbered_lines(5000);
    assert_eq!(head_stdin(&["-n", "3"], &input), b"1\n2\n3\n");
    assert_eq!(head_stdin(&["-n0"], &input), b"");
    assert_eq!(head_stdin(&["--lines=1k"], &input), numbered_lines(1024));
    assert_eq!(head_stdin(&["-n", "100000"], &input), input);
    assert_eq!(head_stdin(&["-c", "5"], &input), b"1\n2\n3");
    assert_eq!(head_stdin(&["--bytes=2b"], &input), &input[..1024]);
    assert_eq!(head_stdin(&["-c", "1G"], &input), input);
    // 末尾を除く
    assert_eq!(head_stdin(&["-n", "-4998"], &input), b"1\n2\n");
    assert_eq!(head_stdin(&["-n", "-0"], &input), input);
    assert_eq!(head_stdin(&["-n", "-5000"], &input), b"");
    assert_eq!(head_stdin(&["-c", "-3"], b"abcdef"), b"abc");
    assert_eq!(head_stdin(&["-c", "-10"], b"abcdef"), b"");
    assert_eq!(
        head_stdin(&["-c", "-1000"], &input),
        &input[..input.len() - 1000]
    );
    // 最後の行に行末が無い場合も 1 行と数える
    assert_eq!(head_stdin(&["-n", "-1"], b"a\nb\nc"), b"a\nb\n");
    assert_eq!(head_stdin(&["-n", "-1"], b"a\nb\nc\n"), b"a\nb\n");
    assert_eq!(head_stdin(&["-n", "2"], b"a\nb\nc"), b"a\nb\n");
}

#[test]
fn long_lines_and_large_input() {
    let mut input = vec![b'x'; 700_000];
    input.push(b'\n');
    input.extend(vec![b'y'; 300_000]);
    input.push(b'\n');
    input.extend(b"tail");
    assert_eq!(head_stdin(&["-n", "1"], &input), &input[..700_001]);
    assert_eq!(head_stdin(&["-n", "-1"], &input), &input[..1_000_002]);
    assert_eq!(head_stdin(&["-n", "-2"], &input), &input[..700_001]);
    assert_eq!(head_stdin(&["-c", "-4"], &input), &input[..1_000_002]);
    assert_eq!(head_stdin(&["-c", "999999"], &input), &input[..999_999]);
}

#[test]
fn zero_terminated() {
    assert_eq!(
        head_stdin(&["-z", "-n", "2"], b"a\0b\nc\0d\0"),
        b"a\0b\nc\0"
    );
    assert_eq!(head_stdin(&["-z", "-n", "-1"], b"a\0b\0c"), b"a\0b\0");
    assert_eq!(head_stdin(&["-zn1"], b"no nul\n"), b"no nul\n");
}

#[test]
fn obsolete_syntax() {
    let input = numbered_lines(20);
    assert_eq!(head_stdin(&["-3"], &input), b"1\n2\n3\n");
    assert_eq!(head_stdin(&["-3c"], &input), b"1\n2");
    assert_eq!(head_stdin(&["-1k"], &input), input);
    assert_eq!(head_stdin(&["-2z"], b"a\0b\0c\0"), b"a\0b\0");
    let out = head_in(Path::new("."), &["-3x"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr_of(&out),
        "head: invalid trailing option -- x\nTry 'head --help' for more information.\n"
    );
    // 先頭以外の位置の数字はエラー
    let out = head_in(Path::new("."), &["-n", "1", "-3"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr_of(&out),
        "head: invalid trailing option -- 3\nTry 'head --help' for more information.\n"
    );
}

#[test]
fn number_errors() {
    let out = head_in(Path::new("."), &["-n", "1x"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stderr_of(&out), "head: invalid number of lines: '1x'\n");
    let out = head_in(Path::new("."), &["-c", "-1Q"], b"");
    assert_eq!(
        stderr_of(&out),
        "head: invalid number of bytes: '1Q': Value too large for defined data type\n"
    );
    let out = head_in(Path::new("."), &["-c", "-9223372036854775808"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr_of(&out),
        "head: invalid number of bytes: '9223372036854775808': Value too large for defined data type\n"
    );
    let out = command(Path::new("."), &["-n", "x"])
        .env("LC_ALL", "C.UTF-8")
        .output()
        .unwrap();
    assert_eq!(stderr_of(&out), "head: invalid number of lines: ‘x’\n");
}

#[test]
fn headers_for_multiple_files() {
    let dir = workdir!("headers");
    std::fs::write(dir.join("a"), b"A1\nA2\n").unwrap();
    std::fs::write(dir.join("b"), b"B").unwrap();
    let out = head_in(&dir, &["-n", "1", "a", "-", "b"], b"in\nmore\n");
    assert_eq!(
        out.stdout,
        b"==> a <==\nA1\n\n==> standard input <==\nin\n\n==> b <==\nB"
    );
    assert_eq!(out.status.code(), Some(0));
    let out = head_in(&dir, &["-q", "a", "b"], b"");
    assert_eq!(out.stdout, b"A1\nA2\nB");
    let out = head_in(&dir, &["-v", "b"], b"");
    assert_eq!(out.stdout, b"==> b <==\nB");
    // 開けなかったファイルにはヘッダを付けない
    let out = head_in(&dir, &["missing", "a"], b"");
    assert_eq!(out.stdout, b"==> a <==\nA1\nA2\n");
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr_of(&out).starts_with("head: cannot open 'missing' for reading: "),
        "{}",
        stderr_of(&out)
    );
}

#[test]
fn directory_is_read_error() {
    let dir = workdir!("dir");
    std::fs::create_dir(dir.join("sub")).unwrap();
    std::fs::write(dir.join("a"), b"x\n").unwrap();
    let out = head_in(&dir, &["sub", "a"], b"");
    assert_eq!(out.stdout, b"==> sub <==\n\n==> a <==\nx\n");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr_of(&out),
        "head: error reading 'sub': Is a directory\n"
    );
    // 読まなければエラーにならない
    let out = head_in(&dir, &["-n", "0", "sub"], b"");
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty());
    let out = head_in(&dir, &["-c", "-1", "sub"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr_of(&out),
        "head: error reading 'sub': Is a directory\n"
    );
}

#[test]
fn quoting_in_messages() {
    let dir = workdir!("quote");
    let out = head_in(&dir, &["it's"], b"");
    assert!(
        stderr_of(&out).starts_with("head: cannot open \"it's\" for reading: "),
        "{}",
        stderr_of(&out)
    );
}

/// 通常ファイルを各モードで処理し、GNU と同じ出力とファイル位置になることを確認する。
#[test]
fn regular_file_output_and_position() {
    let dir = workdir!("regular");
    let path = dir.join("data");
    // サイズが st_blksize より大きい (サイズを使う方式になる) ファイル
    let mut data = numbered_lines(30_000);
    data.extend(b"last line without newline");
    std::fs::write(&path, &data).unwrap();
    let len = data.len() as u64;

    for offset in [0u64, 1000] {
        let rest = &data[offset as usize..];
        let (out, pos) = head_file_stdin(&path, offset, &["-n", "2"]);
        assert_eq!(out, first_lines(rest, 2, b'\n'));
        // 読み過ぎた分は戻す
        assert_eq!(pos, offset + out.len() as u64);

        let (out, pos) = head_file_stdin(&path, offset, &["-n", "20000"]);
        assert_eq!(out, first_lines(rest, 20000, b'\n'));
        assert_eq!(pos, offset + out.len() as u64);

        let (out, pos) = head_file_stdin(&path, offset, &["-c", "12345"]);
        assert_eq!(out, &rest[..12345]);
        assert_eq!(pos, offset + 12345);

        let (out, pos) = head_file_stdin(&path, offset, &["-c", "-100"]);
        assert_eq!(out, &rest[..rest.len() - 100]);
        assert_eq!(pos, len - 100);

        for k in [0, 1, 2, 5000] {
            let arg = format!("-{k}");
            let (out, pos) = head_file_stdin(&path, offset, &["-n", &arg]);
            assert_eq!(out, all_but_last_lines(rest, k, b'\n'), "-n -{k}");
            assert_eq!(pos, offset + out.len() as u64, "-n -{k}");
        }
    }

    // 行が足りない場合、GNU は先頭の 8192 バイトを読んだ位置に残す
    let (out, pos) = head_file_stdin(&path, 0, &["-n", "-100000"]);
    assert!(out.is_empty());
    assert_eq!(pos, 8192);
    // 終わりより後ろの位置
    let (out, pos) = head_file_stdin(&path, len + 10, &["-n", "-1"]);
    assert!(out.is_empty());
    assert_eq!(pos, len + 10);
    let (out, pos) = head_file_stdin(&path, len + 10, &["-c", "-1"]);
    assert!(out.is_empty());
    assert_eq!(pos, len + 10);
}

#[test]
fn small_regular_file_position() {
    let dir = workdir!("small");
    let path = dir.join("data");
    std::fs::write(&path, b"one\ntwo\nthree\nfour").unwrap();
    assert_eq!(
        head_file_stdin(&path, 0, &["-n", "1"]),
        (b"one\n".to_vec(), 4)
    );
    assert_eq!(
        head_file_stdin(&path, 0, &["-n", "-2"]),
        (b"one\ntwo\n".to_vec(), 8)
    );
    assert_eq!(
        head_file_stdin(&path, 4, &["-c", "-3"]),
        (b"two\nthree\nf".to_vec(), 15)
    );
    // 行が足りない場合 (小さいファイルは読み直さない)
    assert_eq!(head_file_stdin(&path, 0, &["-n", "-9"]), (b"".to_vec(), 0));
}

#[test]
fn large_file_to_pipe() {
    let dir = workdir!("large");
    let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(dir.join("big"), &data).unwrap();
    let out = head_in(&dir, &["-c", "2500001", "big"], b"");
    assert!(out.stdout == data[..2_500_001]);
    let out = head_in(&dir, &["-c", "-1", "big"], b"");
    assert!(out.stdout == data[..data.len() - 1]);
    let out = head_in(&dir, &["-n", "-3", "big"], b"");
    assert!(out.stdout == all_but_last_lines(&data, 3, b'\n'));
    let out = head_in(&dir, &["-q", "-n", "11000", "big", "big"], b"");
    let once = first_lines(&data, 11000, b'\n');
    assert!(out.stdout == [once, once].concat());
}

#[test]
fn file_output() {
    // 出力先が通常ファイルの場合 (Linux では copy_file_range を使う)
    let dir = workdir!("fileout");
    let data: Vec<u8> = (0..200_000u32).map(|i| (i % 249) as u8).collect();
    std::fs::write(dir.join("in"), &data).unwrap();
    for (args, expected) in [
        (&["-c", "150000", "in"][..], &data[..150_000]),
        (&["-c", "-7", "in"][..], &data[..data.len() - 7]),
        (&["-n", "-1", "in"][..], all_but_last_lines(&data, 1, b'\n')),
    ] {
        let out_path = dir.join("out");
        let out_file = File::create(&out_path).unwrap();
        let status = command(&dir, args).stdout(out_file).status().unwrap();
        assert!(status.success());
        assert!(std::fs::read(&out_path).unwrap() == expected, "{args:?}");
    }
}

#[test]
fn usage_errors() {
    let out = head_in(Path::new("."), &["-x"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr_of(&out),
        "head: invalid option -- 'x'\nTry 'head --help' for more information.\n"
    );
    let out = head_in(Path::new("."), &["--v"], b"");
    assert_eq!(
        stderr_of(&out),
        "head: option '--v' is ambiguous; possibilities: '--verbose' '--version'\n\
         Try 'head --help' for more information.\n"
    );
    let out = head_in(Path::new("."), &["-n"], b"");
    assert_eq!(
        stderr_of(&out),
        "head: option requires an argument -- 'n'\nTry 'head --help' for more information.\n"
    );
}

#[test]
fn help_and_version() {
    fsh_testutil::assert_help(BIN, &["--help"], "Usage: head [OPTION]... [FILE]...\n");
    fsh_testutil::assert_version(BIN, &["--version"], "head");
}

#[test]
fn options_after_operands() {
    let dir = workdir!("permute");
    std::fs::write(dir.join("a"), b"1\n2\n3\n").unwrap();
    let out = head_in(&dir, &["a", "-n", "1"], b"");
    assert_eq!(out.stdout, b"1\n");
    let out = command(&dir, &["a", "-n", "1"])
        .env("POSIXLY_CORRECT", "1")
        .output()
        .unwrap();
    assert_eq!(out.stdout, b"==> a <==\n1\n2\n3\n");
    assert_eq!(out.status.code(), Some(1));
}

#[cfg(unix)]
#[test]
fn broken_pipe_exits_quietly() {
    let dir = workdir!("epipe");
    std::fs::write(dir.join("big"), b"zzzz\n".repeat(1_000_000)).unwrap();
    for args in [
        &["-c", "4000000", "big"][..],
        &["-n", "-1", "big"][..],
        &["-c", "-1", "-", "big"][..],
    ] {
        let mut child = command(&dir, args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut first = [0u8; 1];
        child.stdout.take().unwrap().read_exact(&mut first).unwrap();
        // 読み手 (標準出力のパイプ) を閉じた後
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        assert!(out.stderr.is_empty(), "{}", stderr_of(&out));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn write_error_messages() {
    let full = || fsh_testutil::dev_full();
    let dir = workdir!("full");
    std::fs::write(dir.join("a"), vec![b'a'; 10_000]).unwrap();
    // stdio のバッファに収まる量は終了時に報告する
    let out = command(&dir, &["-c", "2", "a"])
        .stdout(full())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr_of(&out),
        "head: write error: No space left on device\n"
    );
    // あふれる量はその場で報告する
    let out = command(&dir, &["-c", "5000", "a", "missing"])
        .stdout(full())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr_of(&out),
        "head: error writing 'standard output': No space left on device\n"
    );
}

/// `splice` で大きくコピーするとき、既定の容量のパイプを広げる (`fsh_common::pipegrow`)。
#[cfg(target_os = "linux")]
#[test]
fn splice_grows_the_pipes() {
    let dir = workdir!("pipe-capacity");
    let input = b"0123456789abcdef".repeat(100_000);
    std::fs::write(dir.join("f"), &input).unwrap();
    for (n, expected) in [("1000000", 256 << 10), ("65536", 64 << 10)] {
        let mut cmd = Command::new(BIN);
        cmd.args(["-c", n, "f"]).current_dir(&dir);
        let Some((_, stdout, out)) = fsh_testutil::pipe_capacities(cmd, b"") else {
            return;
        };
        assert_eq!(stdout, expected, "{n}");
        assert!(out == input[..n.parse().unwrap()], "{n}");
    }
}

/// 複数のファイルの短い出力をまとめて書き出しても、エラーとの順序が変わらない。
#[cfg(unix)]
#[test]
fn errors_stay_in_order_with_small_outputs() {
    let dir = workdir!("order");
    let mut args = vec!["-n1".to_owned(), "-q".to_owned()];
    let mut expected = Vec::new();
    for i in 0..300 {
        std::fs::write(dir.join(format!("f{i}")), format!("line {i}\n")).unwrap();
        args.push(format!("f{i}"));
        expected.extend(format!("line {i}\n").bytes());
        if i % 100 == 50 {
            args.push(format!("missing{i}"));
            expected.extend(format!("head: cannot open 'missing{i}' for reading: ").bytes());
            expected.extend(NOT_FOUND.bytes());
        }
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let log = File::create(dir.join("log")).unwrap();
    let status = command(&dir, &args)
        .stdin(Stdio::null())
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(1));
    let got = std::fs::read(dir.join("log")).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&got),
        String::from_utf8_lossy(&expected)
    );
}

/// 存在しないファイルのエラー。
#[cfg(unix)]
const NOT_FOUND: &str = "No such file or directory\n";

/// 標準入力のパイプを待つ前に、それまでの出力を書き出す。
#[test]
fn small_outputs_are_written_before_waiting_for_stdin() {
    let dir = workdir!("wait");
    std::fs::write(dir.join("a"), b"a\n").unwrap();
    std::fs::write(dir.join("b"), b"b\n").unwrap();
    let mut child = command(&dir, &["-n1", "a", "b", "-", "a"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let before = b"==> a <==\na\n\n==> b <==\nb\n\n==> standard input <==\n";
    let mut got = vec![0; before.len()];
    // 標準入力はまだ開いていて、何も書いていない
    stdout.read_exact(&mut got).unwrap();
    assert_eq!(got, before);
    child.stdin.take().unwrap().write_all(b"in\n").unwrap();
    got.clear();
    stdout.read_to_end(&mut got).unwrap();
    assert_eq!(got, b"in\n\n==> a <==\na\n");
    assert_eq!(child.wait().unwrap().code(), Some(0));
}

/// 溜めた出力の書き出しで読み手の終了に気付いたら、エラーを表示せずに静かに終了する。
#[cfg(unix)]
#[test]
fn broken_pipe_found_when_reporting_an_error() {
    let dir = workdir!("epipe-held");
    std::fs::write(dir.join("a"), b"a\n").unwrap();
    for last in ["missing", "a"] {
        let mut child = command(&dir, &["-q", "-n1", "-", "a", last])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // 標準入力の終わりを待っている間に、読み手を閉じる
        drop(child.stdout.take());
        drop(child.stdin.take());
        let out = child.wait_with_output().unwrap();
        assert_eq!(stderr_of(&out), "", "{last}");
        assert_eq!(out.status.code(), Some(0), "{last}");
    }
}

/// 出力先が入力の 1 つでも、GNU と同じくそれまでの短い出力はまだ読めない。
#[cfg(target_os = "linux")]
#[test]
fn output_is_one_of_the_inputs() {
    let dir = workdir!("self");
    std::fs::write(dir.join("a"), b"a\n").unwrap();
    std::fs::write(dir.join("out"), b"").unwrap();
    let out = std::fs::OpenOptions::new()
        .append(true)
        .open(dir.join("out"))
        .unwrap();
    let status = command(&dir, &["-n1", "a", "out", "a"])
        .stdout(out)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(0));
    assert_eq!(
        std::fs::read(dir.join("out")).unwrap(),
        b"==> a <==\na\n\n==> out <==\n\n==> a <==\na\n"
    );
}

/// 複数のファイルでも、書き込みの失敗を GNU と同じ時点・同じ文面で報告する。
#[cfg(target_os = "linux")]
#[test]
fn write_errors_with_multiple_files() {
    let dir = workdir!("full-multi");
    std::fs::write(dir.join("a"), b"a\n").unwrap();
    std::fs::write(dir.join("big"), vec![b'b'; 5000]).unwrap();
    let missing = "head: cannot open 'missing' for reading: No such file or directory\n";
    for (args, expected) in [
        // バッファに収まれば終了時に報告する
        (
            &["-c9", "a", "a"][..],
            "head: write error: No space left on device\n".to_owned(),
        ),
        // エラーの表示の前に書き出して失敗したら、終了時に原因を付けずに報告する
        (
            &["-c9", "a", "missing", "missing"][..],
            format!("{missing}{missing}head: write error\n"),
        ),
        // その後にも出力があれば、原因を付ける
        (
            &["-c9", "a", "missing", "a"][..],
            format!("{missing}head: write error: No space left on device\n"),
        ),
        // あふれたら、その場で終了する
        (
            &["-c4500", "a", "big", "missing"][..],
            "head: error writing 'standard output': No space left on device\n".to_owned(),
        ),
    ] {
        let out = command(&dir, args)
            .stdout(fsh_testutil::dev_full())
            .output()
            .unwrap();
        assert_eq!(stderr_of(&out), expected, "{args:?}");
        assert_eq!(out.status.code(), Some(1), "{args:?}");
    }
}

/// 端末・ソケット・パイプからコピーする場合、次の入力を待つ間も、書いたデータを読み手が読める。
#[cfg(target_os = "linux")]
#[test]
fn data_arrives_while_waiting_for_input() {
    let dir = workdir!("wait-copy");
    fsh_testutil::assert_data_arrives_while_waiting(|| command(&dir, &["-c100000"]));
}

/// ソケットの入力の終わりとエラーを、GNU と同じく read の結果で判断する。
#[cfg(target_os = "linux")]
#[test]
fn socket_inputs() {
    fsh_testutil::assert_socket_inputs(
        || {
            let mut cmd = Command::new(BIN);
            cmd.arg("-c1000000");
            cmd
        },
        |e| (format!("head: error reading 'standard input': {e}\n"), 1),
    );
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
    cmd.args(["-c", "300000"]);
    // 1 つ目は、上限が 4 KiB と 8 KiB の間になる大きさ
    for send_buffer in [3000, 30_000] {
        cmd.stdin(std::fs::File::open(&path).expect("open"));
        fsh_testutil::assert_long_messages(&mut cmd, send_buffer, &data[..300_000], 4096);
    }
}

/// 標準入出力の通常ファイルの位置を他のプロセスと共有していても、データが欠けたり重なったりしない。
#[cfg(target_os = "linux")]
#[test]
fn shared_file_offsets() {
    let cmd = || {
        let mut cmd = Command::new(BIN);
        cmd.args(["-c", "100M"]);
        cmd
    };
    fsh_testutil::assert_shared_output_keeps_data(cmd);
    fsh_testutil::assert_concurrent_writers_keep_data(cmd);
    fsh_testutil::assert_shared_input_is_read_once(cmd);
}
