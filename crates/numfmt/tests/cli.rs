//! `numfmt` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `numfmt` の出力 (`LC_ALL=C`) に合わせている。

use std::io::Write;
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_numfmt");

/// 標準入力をパイプで与えて実行する。
fn run(args: &[&str], stdin: &[u8], lc_all: &str) -> Output {
    let mut child = Command::new(BIN)
        .args(args)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", lc_all)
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

/// 標準出力・標準エラー・終了コードを確認する。
fn check(args: &[&str], stdin: &[u8], stdout: &[u8], stderr: &[u8], code: i32) {
    let out = run(args, stdin, "C");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(stdout),
        "stdout: {args:?}"
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(stderr),
        "stderr: {args:?}"
    );
    assert_eq!(out.status.code(), Some(code), "status: {args:?}");
}

#[test]
fn help_and_version() {
    fsh_testutil::assert_help(BIN, &["--help"], "Usage: numfmt [OPTION]... [NUMBER]...\n");
    fsh_testutil::assert_version(BIN, &["--version"], "numfmt");
}

#[test]
fn negative_operand_is_an_option() {
    check(
        &["-5"],
        b"",
        b"",
        b"numfmt: invalid option -- '5'\nTry 'numfmt --help' for more information.\n",
        1,
    );
}

#[test]
fn utf8_quotes() {
    let out = run(&["--invalid=warn", "abc"], b"", "C.UTF-8");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "numfmt: invalid number: \u{2018}abc\u{2019}\n"
    );
    assert_eq!(out.stdout, b"abc\n");
}

#[test]
fn grouping_in_c_utf8_has_no_separator() {
    let out = run(&["--grouping", "1234567"], b"", "C.UTF-8");
    assert_eq!(out.stdout, b"1234567\n");
}
#[test]
fn si_and_iec() {
    check(
        &["--to=si", "1000", "999", "1500", "123456789", "--", "-1500"],
        b"",
        b"1.0K\n999\n1.5K\n124M\n-1.5K\n",
        b"",
        0,
    );
}

#[test]
fn iec() {
    check(
        &["--to=iec", "2048", "1023", "1048575", "5000000000"],
        b"",
        b"2.0K\n1023\n1.0M\n4.7G\n",
        b"",
        0,
    );
}

#[test]
fn iec_i() {
    check(
        &["--to=iec-i", "4096", "1", "0"],
        b"",
        b"4.0Ki\n1\n0\n",
        b"",
        0,
    );
}

#[test]
fn from_si() {
    check(
        &["--from=si", "1K", "1.5M", "1Q"],
        b"",
        b"1000\n1500000\n",
        b"numfmt: value too large to be printed: '1e+30' (consider using --to)\n",
        2,
    );
}

#[test]
fn from_auto() {
    check(
        &["--from=auto", "1K", "1Ki", "2.5Gi"],
        b"",
        b"1000\n1024\n2684354560\n",
        b"",
        0,
    );
}

#[test]
fn from_iec_i() {
    check(&["--from=iec-i", "1Ki"], b"", b"1024\n", b"", 0);
}

#[test]
fn missing_i() {
    check(
        &["--from=iec-i", "1K"],
        b"",
        b"",
        b"numfmt: missing 'i' suffix in input: '1K' (e.g Ki/Mi/Gi)\n",
        2,
    );
}

#[test]
fn round_up() {
    check(
        &["--round=up", "--to=si", "1001", "--", "-1001"],
        b"",
        b"1.1K\n-1.0K\n",
        b"",
        0,
    );
}

#[test]
fn round_down() {
    check(
        &["--round=down", "--to=si", "1999", "--", "-1001"],
        b"",
        b"1.9K\n-1.1K\n",
        b"",
        0,
    );
}

#[test]
fn round_nearest() {
    check(
        &["--round=nearest", "--to=si", "1449", "1450", "--", "-1550"],
        b"",
        b"1.4K\n1.5K\n-1.6K\n",
        b"",
        0,
    );
}

#[test]
fn round_towards_zero() {
    check(
        &["--round=towards-zero", "--to=si", "1999", "--", "-1999"],
        b"",
        b"1.9K\n-1.9K\n",
        b"",
        0,
    );
}

#[test]
fn precision() {
    check(
        &["1.5", "--", "-0.5", "-0", "00012", "1.000"],
        b"",
        b"1.5\n-0.5\n0\n12\n1.000\n",
        b"",
        0,
    );
}

#[test]
fn invalid_number() {
    check(&["--invalid=warn", "1.5.", "5.", "+5", "abc", "1e5"], b"", b"1.5.\n5.\n+5\nabc\n1e5\n", b"numfmt: invalid suffix in input: '1.5.'\nnumfmt: invalid number: '5.'\nnumfmt: invalid number: '+5'\nnumfmt: invalid number: 'abc'\nnumfmt: invalid suffix in input: '1e5'\n", 0);
}

#[test]
fn forbidden_suffix() {
    check(
        &["1K"],
        b"",
        b"",
        b"numfmt: rejecting suffix in input: '1K' (consider using --from)\n",
        2,
    );
}

#[test]
fn too_large() {
    check(
        &["12345678901234567890"],
        b"",
        b"",
        b"numfmt: value too large to be printed: '1.23457e+19' (consider using --to)\n",
        2,
    );
}

#[test]
fn too_large_precision() {
    check(
        &["0.0000000000000000001"],
        b"",
        b"",
        b"numfmt: value/precision too large to be printed: '1e-19/19' (consider using --to)\n",
        2,
    );
}

#[test]
fn over_999q() {
    check(
        &["--to=si", "1234567890123456789012345678901234"],
        b"",
        b"",
        b"numfmt: value too large to be converted: '1234567890123456789012345678901234'\n",
        2,
    );
}

#[test]
fn suffix() {
    check(
        &["--suffix=B", "--from=si", "1KB", "2K"],
        b"",
        b"1000B\n2000B\n",
        b"",
        0,
    );
}

#[test]
fn padding() {
    check(
        &["--padding=8", "5", "--", "-5"],
        b"",
        b"       5\n      -5\n",
        b"",
        0,
    );
}

#[test]
fn padding_left() {
    check(&["--padding=-8", "5"], b"", b"5       \n", b"", 0);
    // 一度負の値で左寄せにすると、後から正の値を指定しても左寄せのまま (幅は後の値)
    check(
        &["--padding=-6", "--padding=8", "12"],
        b"",
        b"12      \n",
        b"",
        0,
    );
    check(
        &["--padding=8", "--padding=-6", "12"],
        b"",
        b"12    \n",
        b"",
        0,
    );
}

#[test]
fn format() {
    check(
        &["--format=a%010.2fb", "1.5", "--", "-1.5"],
        b"",
        b"a0000001.50b\na-000001.50b\n",
        b"",
        0,
    );
}

#[test]
fn format_left() {
    check(
        &["--format=%-8f|", "--to=si", "1500"],
        b"",
        b"1.5K    |\n",
        b"",
        0,
    );
}

#[test]
fn format_precision_scaled() {
    check(
        &["--format=%.3f", "--to=si", "12345"],
        b"",
        b"12.345K\n",
        b"",
        0,
    );
}

#[test]
fn format_errors_no_directive() {
    check(
        &["--format=abc", "5"],
        b"",
        b"",
        b"numfmt: format 'abc' has no % directive\n",
        1,
    );
}

#[test]
fn format_errors_invalid() {
    check(
        &["--format=%d", "5"],
        b"",
        b"",
        b"numfmt: invalid format '%d', directive must be %[0]['][-][N][.][N]f\n",
        1,
    );
}

#[test]
fn format_errors_too_many() {
    check(
        &["--format=%f%f", "5"],
        b"",
        b"",
        b"numfmt: format '%f%f' has too many % directives\n",
        1,
    );
}

#[test]
fn format_buffer_overflow() {
    check(
        &["--format=%.200f", "--to=si", "1500"],
        b"",
        b"",
        b"numfmt: failed to prepare value '1.500000' for printing\n",
        1,
    );
}

#[test]
fn grouping_c_locale() {
    check(&["--grouping", "1234567"], b"", b"1234567\n", b"", 0);
}

#[test]
fn grouping_with_to() {
    check(
        &["--grouping", "--to=si", "5"],
        b"",
        b"",
        b"numfmt: grouping cannot be combined with --to\n",
        1,
    );
}

#[test]
fn unit_sizes() {
    check(
        &["--from-unit=1K", "--to-unit=1Ki", "5000"],
        b"",
        b"4883\n",
        b"",
        0,
    );
}

#[test]
fn invalid_unit() {
    check(
        &["--from-unit=1KiB", "5"],
        b"",
        b"",
        b"numfmt: invalid unit size: '1KiB'\n",
        1,
    );
}

#[test]
fn bad_from() {
    check(&["--from=bad", "5"], b"", b"", b"numfmt: invalid argument 'bad' for '--from'\nValid arguments are:\n  - 'none'\n  - 'auto'\n  - 'si'\n  - 'iec'\n  - 'iec-i'\nTry 'numfmt --help' for more information.\n", 1);
}

#[test]
fn bad_padding() {
    check(
        &["--padding=0", "5"],
        b"",
        b"",
        b"numfmt: invalid padding value '0'\n",
        1,
    );
}

#[test]
fn delimiter_error() {
    check(
        &["-d", "ab", "5"],
        b"",
        b"",
        b"numfmt: the delimiter must be a single character\n",
        1,
    );
}

#[test]
fn field_error() {
    check(
        &["--field=0", "5"],
        b"",
        b"",
        b"numfmt: fields are numbered from 1\nTry 'numfmt --help' for more information.\n",
        1,
    );
}

#[test]
fn stdin_lines() {
    check(
        &["--to=si"],
        b"1000\n2000\n3000",
        b"1.0K\n2.0K\n3.0K",
        b"",
        0,
    );
}

#[test]
fn header() {
    check(
        &["--header=2", "--to=si"],
        b"size\nbytes\n1000\n",
        b"size\nbytes\n1.0K\n",
        b"",
        0,
    );
}

#[test]
fn zero_terminated() {
    check(
        &["-z", "--to=si"],
        b"1000\x002000\x00",
        b"1.0K\x002.0K\x00",
        b"",
        0,
    );
}

#[test]
fn fields() {
    check(
        &["--field=2-3", "--to=si"],
        b"a 1000 2000 3000\n",
        b"a 1.0K 2.0K 3000\n",
        b"",
        0,
    );
}

#[test]
fn fields_dash() {
    check(
        &["--field=-", "--to=si"],
        b"  1000  2000\n",
        b"  1.0K  2.0K\n",
        b"",
        0,
    );
}

#[test]
fn auto_padding() {
    check(
        &["--to=si"],
        b"    1000\n   20000\n",
        b"    1.0K\n     20K\n",
        b"",
        0,
    );
}

#[test]
fn delimiter() {
    check(
        &["-d,", "--field=2", "--to=si"],
        b"x,1000,y\n",
        b"x,1.0K,y\n",
        b"",
        0,
    );
}

#[test]
fn fail_mode() {
    check(
        &["--invalid=fail", "--to=si"],
        b"x\n1000\n",
        b"x\n1.0K\n",
        b"numfmt: invalid number: 'x'\n",
        2,
    );
}

#[test]
fn abort_mode() {
    check(
        &["--to=si", "--field=2"],
        b"1000 x\n2000 3000\n",
        b"1000 ",
        b"numfmt: invalid number: 'x'\n",
        2,
    );
}

#[test]
fn ignore_mode() {
    check(
        &["--invalid=ignore", "--to=si"],
        b"x\n1000\n",
        b"x\n1.0K\n",
        b"",
        0,
    );
}

#[test]
fn nul_in_line() {
    check(
        &["--to=si"],
        b"1000\x00junk\n2000\n",
        b"1.0K\n2.0K\n",
        b"",
        0,
    );
}

#[test]
fn debug() {
    check(&["--debug", "--invalid=warn", "x", "5"], b"", b"x\n5\n", b"numfmt: no conversion option specified\nnumfmt: invalid number: 'x'\nnumfmt: failed to convert some of the input numbers\n", 0);
}

#[test]
fn trailing_blank_delim() {
    check(
        &["-d,", "--from=si", "--field=-"],
        b"5 \n7 ,8\n",
        b"5\n",
        b"numfmt: invalid suffix in input '7 ': '8'\n",
        2,
    );
}

/// 変換エラーで中止したとき、シークできる標準入力の位置を処理した行の直後に戻す
/// (GNU は終了時に glibc が標準入力を `fflush` して読み過ぎた分を戻す)。
#[test]
fn abort_restores_stdin_position() {
    use std::io::{Seek, SeekFrom};
    let path = std::env::temp_dir().join(format!("numfmt-pos-{}", std::process::id()));
    std::fs::write(&path, b"1000\nx\n2000\n3000\n").unwrap();
    let mut file = std::fs::File::open(&path).unwrap();
    let out = Command::new(BIN)
        .args(["--to=si"])
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", "C")
        .stdin(Stdio::from(file.try_clone().unwrap()))
        .output()
        .unwrap();
    let pos = file.stream_position().unwrap();
    // 正常に最後まで読んだ場合は終わりの位置 (ファイルの長さ) になる
    file.seek(SeekFrom::Start(7)).unwrap();
    let out_ok = Command::new(BIN)
        .env("LC_ALL", "C")
        .stdin(Stdio::from(file.try_clone().unwrap()))
        .output()
        .unwrap();
    let pos_ok = file.stream_position().unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(out.stdout, b"1.0K\n");
    assert_eq!(out.stderr, b"numfmt: invalid number: 'x'\n");
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(pos, 7);
    assert_eq!(out_ok.stdout, b"2000\n3000\n");
    assert_eq!(pos_ok, 17);
}

/// 丸めの境目 (整数の計算で処理する経路と、そうでない経路の両方)。
#[test]
fn rounding_boundaries() {
    let input =
        b"999\n1000\n9900\n9901\n9950\n99949\n999500\n999501\n1023\n-1500\n-0\n9.95\n-0.4\n\
        999.5\n1023.5\n12 34\n";
    check(
        &["--to=si"],
        input,
        b"999\n1.0K\n9.9K\n10K\n10K\n100K\n1.0M\n1.0M\n1.1K\n-1.5K\n0\n10\n-0\n1.0K\n1.1K\n12 34\n",
        b"",
        0,
    );
    check(
        &["--to=iec-i", "--round=nearest"],
        input,
        b"999\n1000\n9.7Ki\n9.7Ki\n9.7Ki\n98Ki\n976Ki\n976Ki\n1023\n-1.5Ki\n0\n10\n-0\n1000\n\
          1.0Ki\n12 34\n",
        b"",
        0,
    );
}

#[test]
fn unit_to_unit_with_suffix() {
    check(
        &["--from=si", "--to=iec", "--suffix=B", "--padding=8"],
        b"1.1K\n3.1G\n-9.99M\n500E\n1Q\n2.5KB\n",
        b"   1.1KB\n   2.9GB\n  -9.6MB\n   434EB\n   808RB\n   2.5KB\n",
        b"",
        0,
    );
}

/// 変換できない行が混ざっても、その行だけをエラーにして続ける。
#[test]
fn invalid_lines_between_numbers() {
    check(
        &["--to=si", "--invalid=warn", "--format=<%6f>"],
        b"5\n1000\n\n77",
        b"<     5>\n<  1.0K>\n\n<    77>",
        b"numfmt: invalid number: ''\n",
        0,
    );
}

#[test]
fn invalid_ignore_copies_text() {
    let args = ["--invalid=ignore", "--to=si"];
    // 変換できない行と変換できる行が交互に続く
    let stdin = b"abc\n\n1000\nx\ty z\n+1\n-\n.\nab\0cd\n2000\n 3000\nlast".repeat(3);
    let want = b"abc\n\n1.0K\nx y z\n+1\n-\n.\nab\n2.0K\n 3.0K\nlast".repeat(3);
    check(&args, &stdin, &want, b"", 0);
    // 接尾辞は変換できない行からも取り除かれる
    check(
        &["--invalid=ignore", "--suffix=c"],
        b"abc\nab\n1c\n",
        b"ab\nab\n1c\n",
        b"",
        0,
    );
    // 選んでいないフィールドと、区切りの指定
    check(
        &["--invalid=ignore", "--to=si", "--field=2"],
        b"abc\na 1000\na b\n",
        b"abc\na 1.0K\na b\n",
        b"",
        0,
    );
    check(
        &["--invalid=ignore", "--to=si", "-d,", "--field=-"],
        b"a b,1000,c\n",
        b"a b,1.0K,c\n",
        b"",
        0,
    );
    // 変換できない行だけでも `--debug` の警告が出る
    check(
        &["--invalid=ignore", "--to=si", "--debug"],
        b"abc\n",
        b"abc\n",
        b"numfmt: failed to convert some of the input numbers\n",
        0,
    );
}
