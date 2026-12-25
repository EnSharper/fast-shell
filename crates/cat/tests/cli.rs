//! `cat` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `cat` の出力に合わせている。

use fsh_testutil::{stderr_of, workdir};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_cat");

fn cat_in(dir: &Path, args: &[&str], stdin: &[u8]) -> Output {
    let mut child = Command::new(BIN)
        .args(args)
        .current_dir(dir)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // 出力が大きい場合に詰まらないよう、標準入力は別スレッドで書く。
    // 標準入力を読まない場合に書き込みが EPIPE になっても無視する
    let mut child_stdin = child.stdin.take().unwrap();
    let stdin = stdin.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = child_stdin.write_all(&stdin);
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    out
}

/// 標準入力から読み、(標準出力, 終了コード) を返す。
fn cat_stdin(args: &[&str], stdin: &[u8]) -> (Vec<u8>, i32) {
    let out = cat_in(Path::new("."), args, stdin);
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    (out.stdout, out.status.code().unwrap())
}

#[test]
fn copies_stdin() {
    let data: Vec<u8> = (0..=255u8).cycle().take(1_000_000).collect();
    assert_eq!(cat_stdin(&[], &data), (data.clone(), 0));
    assert_eq!(cat_stdin(&["-"], b""), (b"".to_vec(), 0));
}

#[test]
fn concatenates_files_and_stdin() {
    let dir = workdir!("concat");
    std::fs::write(dir.join("a"), b"A1\nA2").unwrap();
    std::fs::write(dir.join("b"), b"B\n").unwrap();
    let out = cat_in(&dir, &["a", "-", "b", "-u"], b"in\n");
    assert_eq!(out.stdout, b"A1\nA2in\nB\n");
    assert_eq!(out.status.code(), Some(0));
}

#[test]
fn large_file_to_pipe() {
    let dir = workdir!("large");
    let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(dir.join("big"), &data).unwrap();
    let out = cat_in(&dir, &["big", "big"], b"");
    assert_eq!(out.stdout.len(), data.len() * 2);
    assert!(out.stdout[..data.len()] == data[..] && out.stdout[data.len()..] == data[..]);
}

#[test]
fn number_lines() {
    assert_eq!(
        cat_stdin(&["-n"], b"a\n\nb").0,
        b"     1\ta\n     2\t\n     3\tb"
    );
    assert_eq!(
        cat_stdin(&["-b"], b"a\n\nb\n").0,
        b"     1\ta\n\n     2\tb\n"
    );
    // -b は -n より優先される
    assert_eq!(cat_stdin(&["-nb"], b"\nx\n").0, b"\n     1\tx\n");
}

#[test]
fn numbering_continues_across_files() {
    let dir = workdir!("across");
    std::fs::write(dir.join("a"), b"one\ntw").unwrap();
    std::fs::write(dir.join("b"), b"o\nthree\n").unwrap();
    let out = cat_in(&dir, &["-n", "a", "b"], b"");
    assert_eq!(out.stdout, b"     1\tone\n     2\ttwo\n     3\tthree\n");
}

#[test]
fn many_lines_widen_the_number() {
    let input: String = (1..=1_000_001).map(|i| format!("{i}\n")).collect();
    let expected: String = (1..=1_000_001).map(|i| format!("{i:>6}\t{i}\n")).collect();
    let (out, code) = cat_stdin(&["-n"], input.as_bytes());
    assert_eq!(code, 0);
    assert!(out == expected.as_bytes());
}

#[test]
fn squeeze_blank() {
    assert_eq!(
        cat_stdin(&["-s"], b"\n\n\na\n\n\n\nb\n\n").0,
        b"\na\n\nb\n\n"
    );
    assert_eq!(
        cat_stdin(&["-sn"], b"\n\n\nx\n\n\n").0,
        b"     1\t\n     2\tx\n     3\t\n"
    );
}

#[test]
fn show_ends() {
    // 改行の直前の CR は ^M と表示する (GNU 9.0 以降)
    assert_eq!(
        cat_stdin(&["-E"], b"a\r\nb\r\r\nc\r").0,
        b"a^M$\nb\r^M$\nc\r"
    );
    assert_eq!(cat_stdin(&["-E"], b"\n").0, b"$\n");
}

#[test]
fn cr_before_newline_across_files() {
    let dir = workdir!("cr");
    std::fs::write(dir.join("a"), b"x\r").unwrap();
    std::fs::write(dir.join("b"), b"\ny").unwrap();
    let out = cat_in(&dir, &["-E", "a", "b"], b"");
    assert_eq!(out.stdout, b"x^M$\ny");
}

#[test]
fn show_tabs_and_nonprinting() {
    assert_eq!(cat_stdin(&["-T"], b"a\tb\x01\n").0, b"a^Ib\x01\n");
    assert_eq!(
        cat_stdin(&["-v"], b"\x00\x1f\t\x7f\x80\x9f\xa0\xfe\xff z\n").0,
        b"^@^_\t^?M-^@M-^_M- M-~M-^? z\n"
    );
    assert_eq!(cat_stdin(&["-A"], b"\ta\r\n").0, b"^Ia^M$\n");
    assert_eq!(cat_stdin(&["-e"], b"\ta\x01\n").0, b"\ta^A$\n");
    assert_eq!(cat_stdin(&["-t"], b"\ta\x01\n").0, b"^Ia^A\n");
}

#[test]
fn nonprinting_binary() {
    let data: Vec<u8> = (0..=255u8).filter(|&b| b != b'\n').collect();
    let mut expected = Vec::new();
    for &b in &data {
        let mut c = b;
        if c >= 0x80 {
            expected.extend_from_slice(b"M-");
            c -= 0x80;
        }
        match c {
            0x20..=0x7e => expected.push(c),
            0x7f => expected.extend_from_slice(b"^?"),
            _ => expected.extend_from_slice(&[b'^', c + 64]),
        }
    }
    let input = data.repeat(100);
    let expected = expected.repeat(100);
    assert!(cat_stdin(&["-vT"], &input).0 == expected);
}

#[test]
fn missing_file_and_directory() {
    let dir = workdir!("errors");
    std::fs::write(dir.join("a"), b"A\n").unwrap();
    std::fs::create_dir(dir.join("sub")).unwrap();
    let out = cat_in(&dir, &["missing", "a", "sub", "a b"], b"");
    assert_eq!(out.stdout, b"A\n");
    assert_eq!(out.status.code(), Some(1));
    let err = stderr_of(&out);
    let lines: Vec<&str> = err.lines().collect();
    assert_eq!(lines.len(), 3, "{err}");
    assert!(lines[0].starts_with("cat: missing: "), "{err}");
    assert_eq!(lines[1], "cat: sub: Is a directory");
    assert!(lines[2].starts_with("cat: 'a b': "), "{err}");
}

#[cfg(unix)]
#[test]
fn input_file_is_output_file() {
    let dir = workdir!("same");
    let path = dir.join("f");
    std::fs::write(&path, b"data\n").unwrap();
    std::fs::write(dir.join("g"), b"more\n").unwrap();
    let append = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    for args in [&["g", "f"][..], &["-n", "g", "f"][..]] {
        let out = Command::new(BIN)
            .args(args)
            .current_dir(&dir)
            .stdout(append.try_clone().unwrap())
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(stderr_of(&out), "cat: f: input file is output file\n");
    }
    let content = std::fs::read(&path).unwrap();
    assert_eq!(content, b"data\nmore\n     1\tmore\n");
}

#[test]
fn usage_errors() {
    let out = cat_in(Path::new("."), &["-x"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr_of(&out),
        "cat: invalid option -- 'x'\nTry 'cat --help' for more information.\n"
    );
    let out = cat_in(Path::new("."), &["--num"], b"");
    assert_eq!(
        stderr_of(&out),
        "cat: option '--num' is ambiguous; possibilities: '--number-nonblank' '--number'\n\
         Try 'cat --help' for more information.\n"
    );
}

#[test]
fn help_and_version() {
    fsh_testutil::assert_help(BIN, &["--help"], "Usage: cat [OPTION]... [FILE]...\n");
    fsh_testutil::assert_version(BIN, &["--version"], "cat");
}

#[test]
fn options_after_operands() {
    let dir = workdir!("permute");
    std::fs::write(dir.join("a"), b"x\n").unwrap();
    let out = cat_in(&dir, &["a", "-n"], b"");
    assert_eq!(out.stdout, b"     1\tx\n");
    let out = Command::new(BIN)
        .args(["a", "-n"])
        .current_dir(&dir)
        .env("POSIXLY_CORRECT", "1")
        .output()
        .unwrap();
    assert_eq!(out.stdout, b"x\n");
    assert_eq!(out.status.code(), Some(1));
}

#[cfg(unix)]
#[test]
fn broken_pipe_exits_quietly() {
    use std::io::Read;
    let dir = workdir!("epipe");
    std::fs::write(dir.join("big"), vec![b'z'; 5_000_000]).unwrap();
    for args in [&["big"][..], &["-n", "big"][..]] {
        let mut child = Command::new(BIN)
            .args(args)
            .current_dir(&dir)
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

/// 書き込みは成功し、終了時の標準出力の `close` で初めて失敗が分かった場合も、GNU と同じく失敗として報告する。
#[test]
fn stdout_close_errors_are_reported() {
    let dir = fsh_testutil::workdir!("stdout_close_errors");
    std::fs::write(dir.join("in"), "a\n").unwrap();
    let args = &["in"];
    let Some(out) = fsh_testutil::run_with_close_failure(BIN, args, &dir, "so", Some("so")) else {
        return;
    };
    assert_eq!(out.stderr, "cat: write error: Input/output error\n");
    assert_eq!(out.code, Some(1));
}

/// `splice` で大きくコピーするとき、既定の容量のパイプを広げる (`fsh_common::pipegrow`)。
#[cfg(target_os = "linux")]
#[test]
fn splice_grows_the_pipes() {
    let input = b"0123456789abcdef".repeat(100_000);
    let Some((stdin, stdout, out)) = fsh_testutil::pipe_capacities(Command::new(BIN), &input)
    else {
        return;
    };
    assert_eq!((stdin, stdout), (256 << 10, 256 << 10));
    assert!(out == input);
}

/// 端末・ソケット・パイプから読む場合、次の入力を待つ間も、書いたデータを読み手が読める。
#[cfg(target_os = "linux")]
#[test]
fn data_arrives_while_waiting_for_input() {
    fsh_testutil::assert_data_arrives_while_waiting(|| Command::new(BIN));
}

/// ソケットの入力の終わりとエラーを、GNU と同じく read の結果で判断する。
#[cfg(target_os = "linux")]
#[test]
fn socket_inputs() {
    fsh_testutil::assert_socket_inputs(|| Command::new(BIN), |e| (format!("cat: -: {e}\n"), 1));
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
    cmd.arg(&path);
    fsh_testutil::assert_long_messages(&mut cmd, 80_000, &data, 128 * 1024);
    let mut cmd = Command::new(BIN);
    cmd.arg("-E").arg(&path);
    let expected = b"0123456$\n".repeat(50_000);
    fsh_testutil::assert_long_messages(&mut cmd, 80_000, &expected, 128 * 1024);
}

/// 標準入力と同じファイルに書いて、`close` で初めて分かるエラーを見落とさない。
#[test]
fn stdin_close_error() {
    let dir = fsh_testutil::fresh_dir(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("stdin_close_error"),
    );
    std::fs::write(dir.join("f"), "").unwrap();
    // 標準入力だけの場合と、標準出力も同じファイルの場合
    for same in [false, true] {
        let Some(mut cmd) = fsh_testutil::close_failure_command(BIN, &["-"], &dir, "f") else {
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
            stderr_of(&out),
            "cat: closing standard input: Input/output error\n"
        );
        assert_eq!(out.status.code(), Some(1));
    }
}

/// 標準入出力の通常ファイルの位置を他のプロセスと共有していても、データが欠けたり重なったりしない。
#[cfg(target_os = "linux")]
#[test]
fn shared_file_offsets() {
    let cmd = || Command::new(BIN);
    fsh_testutil::assert_shared_output_keeps_data(cmd);
    fsh_testutil::assert_shared_input_is_read_once(cmd);
}

/// 相手が止まっている間は、眠って CPU 時間を使わない。
#[cfg(target_os = "linux")]
#[test]
fn sleeps_while_peer_stalls() {
    fsh_testutil::assert_sleeps_while_peer_stalls(Command::new(BIN), Some(Command::new(BIN)));
}
