//! `factor` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `factor` の出力に合わせている。

use std::io::Write;
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_factor");

/// 2^128。
const P128: &str = "340282366920938463463374607431768211456";

fn command(args: &[&str]) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

/// 標準入力をパイプで与えて実行する。
fn run_cmd(mut cmd: Command, stdin: &[u8]) -> Output {
    let mut child = cmd.spawn().unwrap();
    let mut child_stdin = child.stdin.take().unwrap();
    let stdin = stdin.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = child_stdin.write_all(&stdin);
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    out
}

fn run(args: &[&str], stdin: &[u8]) -> Output {
    run_cmd(command(args), stdin)
}

/// 成功することを確かめて標準出力を返す。
fn factor(args: &[&str], stdin: &[u8]) -> String {
    let out = run(args, stdin);
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0));
    String::from_utf8(out.stdout).unwrap()
}

fn twos(n: usize) -> String {
    vec!["2"; n].join(" ")
}

#[test]
fn arguments() {
    assert_eq!(
        factor(&["0", "1", "2", "12", "+12", "  +0012", "1001"], b""),
        "0:\n1:\n2: 2\n12: 2 2 3\n12: 2 2 3\n12: 2 2 3\n1001: 7 11 13\n"
    );
}

#[test]
fn word_boundaries() {
    // 2^127 以上の数の行は GNU と同じく先に出力される
    assert_eq!(
        factor(
            &[
                "18446744073709551615",
                "18446744073709551616",
                "18446744073709551557",
                "340282366920938463463374607431768211455",
            ],
            b""
        ),
        format!(
            "340282366920938463463374607431768211455: \
             3 5 17 257 641 65537 274177 6700417 67280421310721\n\
             18446744073709551615: 3 5 17 257 641 65537 6700417\n\
             18446744073709551616: {}\n\
             18446744073709551557: 18446744073709551557\n",
            twos(64)
        )
    );
}

#[test]
fn semiprimes() {
    // 64 ビット・128 ビットの半素数 (Pollard の ρ 法で分解する)
    assert_eq!(
        factor(&["18446743979220271189", "1000000016000000063"], b""),
        "18446743979220271189: 4294967279 4294967291\n\
         1000000016000000063: 1000000007 1000000009\n"
    );
    assert_eq!(
        factor(&["18446744073709551557000000000000000001"], b""),
        "18446744073709551557000000000000000001: 3 7 29 803718347 37687605697863295006888387\n"
    );
}

#[test]
fn big_numbers() {
    assert_eq!(
        factor(
            &["123456789012345678901234567890123456789012345678901"],
            b""
        ),
        "123456789012345678901234567890123456789012345678901: \
         67 35671 2514203 20545870655930819766546995617806986531\n"
    );
    assert_eq!(factor(&[P128], b""), format!("{P128}: {}\n", twos(128)));
    // 先頭の 0 は表示しない
    assert_eq!(
        factor(&["0000000000000000000000000000000000000000000012"], b""),
        "12: 2 2 3\n"
    );
}

#[test]
fn exponents() {
    assert_eq!(
        factor(&["-h", "1024", "12", "7", "1"], b""),
        "1024: 2^10\n12: 2^2 3\n7: 7\n1:\n"
    );
    assert_eq!(factor(&["--exp", "9"], b""), "9: 3^2\n");
    assert_eq!(factor(&["-h", P128], b""), format!("{P128}: 2^128\n"));
}

#[test]
fn stdin_tokens() {
    // 区切りは空白・タブ・改行だけ。NUL より後ろは無視される
    let out = run(&[], b"12\0abc 15\n\0x\n\t\x0b 7\r\n");
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "12: 2 2 3\n15: 3 5\n"
    );
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "factor: '' is not a valid positive integer\n\
         factor: '\\v' is not a valid positive integer\n\
         factor: '7\\r' is not a valid positive integer\n"
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(factor(&[], b""), "");
    assert_eq!(factor(&[], b"4 5"), "4: 2 2\n5: 5\n");
}

#[test]
fn many_numbers() {
    let input: String = (1..=200_000).map(|i| format!("{i}\n")).collect();
    let out = factor(&[], input.as_bytes());
    assert_eq!(out.lines().count(), 200_000);
    assert!(out.contains("\n199999: 199999\n"));
    assert!(out.contains("\n65536: 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2\n"));
    assert!(out.ends_with("200000: 2 2 2 2 2 2 5 5 5 5 5\n"));
}

#[test]
fn invalid_numbers() {
    let out = run(&["5", "x", "", "+ 1", "1.5", "--", "-1"], b"");
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "5: 5\n");
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "factor: 'x' is not a valid positive integer\n\
         factor: '' is not a valid positive integer\n\
         factor: '+ 1' is not a valid positive integer\n\
         factor: '1.5' is not a valid positive integer\n\
         factor: '-1' is not a valid positive integer\n"
    );
    assert_eq!(out.status.code(), Some(1));

    let mut cmd = command(&["x\u{ff}"]);
    cmd.env("LC_ALL", "C.UTF-8");
    let out = run_cmd(cmd, b"");
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "factor: \u{2018}x\u{ff}\u{2019} is not a valid positive integer\n"
    );
}

#[test]
fn usage_errors() {
    let out = run(&["-1"], b"");
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "factor: invalid option -- '1'\nTry 'factor --help' for more information.\n"
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());

    let out = run(&["5", "--foo"], b"");
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "factor: unrecognized option '--foo'\nTry 'factor --help' for more information.\n"
    );
    assert!(out.stdout.is_empty());
}

#[test]
fn posixly_correct() {
    let mut cmd = command(&["6", "-h"]);
    cmd.env("POSIXLY_CORRECT", "1");
    let out = run_cmd(cmd, b"");
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "6: 2 3\n");
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "factor: '-h' is not a valid positive integer\n"
    );
}

#[test]
fn help_and_version() {
    let help = fsh_testutil::assert_help(
        BIN,
        &["5", "--help"],
        "Usage: factor [OPTION] [NUMBER]...\n",
    );
    assert!(
        help.contains("  -h, --exponents   print repeated factors in form p^e unless e is 1\n"),
        "{help}"
    );
    fsh_testutil::assert_version(BIN, &["--version"], "factor");
}

#[test]
fn debug_option() {
    let out = run(&["---debug", "8", P128], b"");
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "[using single-precision arithmetic] [using arbitrary-precision arithmetic] "
    );
    assert!(String::from_utf8(out.stdout)
        .unwrap()
        .ends_with("\n8: 2 2 2\n"));
}

/// 2^127 以上の数の行は、GNU と同じくバッファに残っている小さな数の行より先に出力する。
#[test]
fn output_order() {
    assert_eq!(
        factor(&["6", P128, "10"], b""),
        format!("{P128}: {}\n6: 2 3\n10: 2 5\n", twos(128))
    );
    let p127 = "170141183460469231731687303715884105728";
    assert_eq!(
        factor(&["-h"], format!("6\n{p127} 7").as_bytes()),
        format!("{p127}: 2^127\n6: 2 3\n7: 7\n")
    );
    // 512 バイト以上溜まった分は先に書き出されている
    let small = "1 2 3\n".repeat(50);
    let out = factor(&[], format!("{small}{P128}\n").as_bytes());
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 151);
    let big_line = lines.iter().position(|l| l.starts_with(P128)).unwrap();
    // 512 バイト以上溜まるたびに、先頭の 512 バイトに収まる行までが先に出る
    assert_eq!(big_line, 118);
    // エラーメッセージより前に、書き出し済みの部分だけが出る
    let out = run(&["4", "x", "5"], b"");
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "4: 2 2\n5: 5\n");
}

#[cfg(unix)]
#[test]
fn write_errors() {
    if !fsh_testutil::has_dev_full() {
        return;
    }
    fsh_testutil::assert_write_error(BIN, &["6"], "factor");
    // 2^127 以上の数の行だけなら、GNU の close_stdout と同じく原因を付けない
    let mut cmd = command(&[P128]);
    cmd.stdout(fsh_testutil::dev_full());
    let out = run_cmd(cmd, b"");
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "factor: write error\n"
    );
    assert_eq!(out.status.code(), Some(1));
}

#[cfg(unix)]
#[test]
fn read_error() {
    let mut cmd = command(&[]);
    cmd.stdin(std::fs::File::open("/").unwrap());
    let out = cmd.output().unwrap();
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "factor: error reading input: Is a directory\n"
    );
    assert_eq!(out.status.code(), Some(1));
}

/// 標準入力と同じファイルに書いて、`close` で初めて分かるエラーを見落とさない。
#[test]
fn stdin_close_error() {
    let dir = fsh_testutil::fresh_dir(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("stdin_close_error"),
    );
    std::fs::write(dir.join("f"), "").unwrap();
    let Some(mut cmd) = fsh_testutil::close_failure_command(BIN, &["12"], &dir, "f") else {
        return;
    };
    let f = std::fs::File::options()
        .read(true)
        .write(true)
        .open(dir.join("f"))
        .unwrap();
    let out = cmd
        .stdout(f.try_clone().unwrap())
        .stdin(f)
        .output()
        .unwrap();
    assert_eq!(
        fsh_testutil::stderr_of(&out),
        "factor: write error: Input/output error\n"
    );
    assert_eq!(out.status.code(), Some(1));
}
