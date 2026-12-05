//! `printf` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `printf` (x86-64 Linux、glibc 2.39) の出力に合わせている。

use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_printf");

fn run_with(args: &[&str], locale: &str, posixly_correct: bool) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .env_remove("LC_CTYPE")
        .env_remove("LANG")
        .env("LC_ALL", locale)
        .stdin(Stdio::null());
    if posixly_correct {
        cmd.env("POSIXLY_CORRECT", "1");
    } else {
        cmd.env_remove("POSIXLY_CORRECT");
    }
    cmd.output().unwrap()
}

/// (標準出力, 標準エラー, 終了コード)。
fn all(args: &[&str], locale: &str) -> (String, String, i32) {
    let out = run_with(args, locale, false);
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

/// 成功を確かめて標準出力を返す (C ロケール)。
fn ok(args: &[&str]) -> String {
    let (out, err, code) = all(args, "C");
    assert_eq!((err.as_str(), code), ("", 0), "{args:?}");
    out
}

fn ok_bytes(args: &[&str], locale: &str) -> Vec<u8> {
    let out = run_with(args, locale, false);
    assert!(
        out.status.success() && out.stderr.is_empty(),
        "{args:?}: {out:?}"
    );
    out.stdout
}

/// `\` と `rest` をつなげる (`\u` の並びをソースに直接書かないため)。
fn bs(rest: &str) -> String {
    format!("\\{rest}")
}

#[test]
fn strings_and_repetition() {
    assert_eq!(ok(&["hello"]), "hello");
    assert_eq!(ok(&["%s\n", "a", "b", "c"]), "a\nb\nc\n");
    assert_eq!(ok(&["%s %s\n", "a", "b", "c"]), "a b\nc \n");
    assert_eq!(
        ok(&["[%5s|%-5s|%.2s|%7.3s]", "ab", "cd", "xyz", "hello"]),
        "[   ab|cd   |xy|    hel]"
    );
    assert_eq!(
        ok(&["%*s|%-*s|%.*s", "4", "a", "3", "b", "1", "xyz"]),
        "   a|b  |x"
    );
    assert_eq!(ok(&["%c%c|%3c", "abc", "", "z"]), "a\0|  z");
    assert_eq!(ok(&["%s|%d|%c|"]), "|0|\0|");
    assert_eq!(ok(&["--", "%s", "x"]), "x");
    assert_eq!(ok(&["%%|%s%%", "x"]), "%|x%");
}

#[test]
fn integers() {
    assert_eq!(
        ok(&["%d %i %o %u %x %X", "42", "-7", "8", "-1", "255", "255"]),
        "42 -7 10 18446744073709551615 ff FF"
    );
    assert_eq!(
        ok(&[
            "%5d|%-5d|%05d|%+d|% d|%.3d|%8.3d",
            "42",
            "42",
            "-42",
            "5",
            "5",
            "7",
            "-7"
        ]),
        "   42|42   |-0042|+5| 5|007|    -007"
    );
    assert_eq!(
        ok(&[
            "%#o|%#x|%#X|%#o|%#x|%.0d|%#.0o",
            "8",
            "255",
            "255",
            "0",
            "0",
            "0",
            "0"
        ]),
        "010|0xff|0XFF|0|0||0"
    );
    assert_eq!(
        ok(&["%#08x|%-#8x|%+u|% x", "255", "255", "5", "5"]),
        "0x0000ff|0xff    |5|5"
    );
    assert_eq!(
        ok(&["%d %d %d %d %d", "0x1f", "010", "0b101", "'a", "\"b"]),
        "31 8 5 97 98"
    );
    assert_eq!(
        ok(&["%hhd %ld %lld %jd %zd", "1", "2", "3", "4", "5"]),
        "1 2 3 4 5"
    );
    assert_eq!(ok(&["%'d", "1234567"]), "1234567");
}

#[test]
fn numeric_warnings() {
    assert_eq!(
        all(&["%d|%d|%d|", "abc", "12x", " 7"], "C"),
        (
            "0|12|7|".into(),
            "printf: 'abc': expected a numeric value\nprintf: '12x': value not completely converted\n".into(),
            1
        )
    );
    assert_eq!(
        all(&["%d %u\n", "99999999999999999999", "-99999999999999999999"], "C"),
        (
            "9223372036854775807 18446744073709551615\n".into(),
            "printf: '99999999999999999999': Numerical result out of range\nprintf: '-99999999999999999999': Numerical result out of range\n".into(),
            1
        )
    );
    assert_eq!(
        all(&["%d %d\n", "'ab", "08"], "C"),
        (
            "97 0\n".into(),
            "printf: warning: b: character(s) following character constant have been ignored\nprintf: '08': value not completely converted\n".into(),
            1
        )
    );
    // 文字定数の余分な文字は終了コードを変えず、POSIXLY_CORRECT では警告も出さない
    assert_eq!(all(&["%d", "'ab"], "C").2, 0);
    let out = run_with(&["%d", "'ab"], "C", true);
    assert_eq!(
        (out.stdout.as_slice(), out.stderr.as_slice()),
        (&b"97"[..], &b""[..])
    );
    // UTF-8 のロケールでは文字コード、C ではバイト
    assert_eq!(
        all(&["%d %x", "'\u{e9}", "'\u{e9}x"], "C.UTF-8"),
        (
            "233 e9".into(),
            "printf: warning: x: character(s) following character constant have been ignored\n"
                .into(),
            0
        )
    );
    let out = run_with(&["%d", "'\u{e9}"], "C", false);
    assert_eq!(out.stdout, b"195");
    // 余分な部分 (0xA9) は UTF-8 として不正なバイト。Windows の標準エラーには U+FFFD に
    // 置き換えて書く (`fsh_common::report_error_bytes`)
    let rest: &[u8] = if cfg!(windows) {
        "\u{fffd}".as_bytes()
    } else {
        b"\xa9"
    };
    let expected = [
        &b"printf: warning: "[..],
        rest,
        b": character(s) following character constant have been ignored\n",
    ]
    .concat();
    assert_eq!(out.stderr, expected);
    // UTF-8 のロケールの引用符
    assert_eq!(
        all(&["%d", "x"], "C.UTF-8").1,
        "printf: \u{2018}x\u{2019}: expected a numeric value\n"
    );
}

#[test]
fn floats() {
    assert_eq!(
        ok(&[
            "%f %.2f %e %g %G",
            "1.5",
            "2.345",
            "12345",
            "0.0001",
            "1e-10"
        ]),
        "1.500000 2.35 1.234500e+04 0.0001 1E-10"
    );
    assert_eq!(
        ok(&[
            "%a %A %10.3f| %-8.1e| %+.0f",
            "1",
            "0.1",
            "3.14159",
            "-2.5",
            "2.5"
        ]),
        "0x8p-3 0XC.CCCCCCCCCCCCCCDP-7      3.142| -2.5e+00| +2"
    );
    assert_eq!(
        ok(&["%f %F %g %e", "inf", "-inf", "nan", "0x1p-2"]),
        "inf -INF nan 2.500000e-01"
    );
    assert_eq!(ok(&["%.20f", "0.1"]), "0.10000000000000000000");
    assert_eq!(ok(&["%.3Lf %f", "1", "'A"]), "1.000 65.000000");
    assert_eq!(
        all(&["%g %g\n", "1e5000", "1x"], "C"),
        ("inf 1\n".into(), "printf: '1e5000': Numerical result out of range\nprintf: '1x': value not completely converted\n".into(), 1)
    );
}

#[test]
fn escapes() {
    assert_eq!(
        ok(&["\\a\\b\\e\\f\\n\\r\\t\\v\\\\\\\"\\q"]),
        "\x07\x08\x1b\x0c\n\r\t\x0b\\\"\\q"
    );
    assert_eq!(
        ok_bytes(&["\\101\\0101\\x41\\x414\\777|\\"], "C"),
        b"A\x081AA4\xff|\\"
    );
    assert_eq!(ok_bytes(&["\\777"], "C"), b"\xff");
    assert_eq!(ok(&["a\\cb", "x"]), "a");
    assert_eq!(
        all(&["a\\x"], "C"),
        (
            "a".into(),
            "printf: missing hexadecimal number in escape\n".into(),
            1
        )
    );
    assert_eq!(
        all(&["%d\\c", "x"], "C"),
        (
            "0".into(),
            "printf: 'x': expected a numeric value\n".into(),
            0
        )
    );
}

#[test]
fn unicode_escapes() {
    let fmt = [
        bs("u00e9"),
        bs("U0001F600"),
        bs("u0041"),
        bs("U00110000"),
        bs("U000E0041"),
    ]
    .concat();
    assert_eq!(
        ok_bytes(&[&fmt], "C.UTF-8"),
        "\u{e9}\u{1F600}A\\U00110000\u{E0041}".as_bytes()
    );
    // C ロケールでは ASCII 以外を \uXXXX のまま出力し、タグ文字は消える
    assert_eq!(ok_bytes(&[&fmt], "C"), b"\\u00E9\\U0001F600A\\U00110000");
    let (out, err, code) = all(&[&format!("a{}", bs("ud800"))], "C.UTF-8");
    assert_eq!((out.as_str(), code), ("a", 1));
    assert_eq!(
        err,
        format!("printf: invalid universal character name {}\n", bs("ud800"))
    );
    assert_eq!(
        all(&[&bs("u12")], "C").1,
        "printf: missing hexadecimal number in escape\n"
    );
}

#[test]
fn percent_b() {
    assert_eq!(
        ok(&["%b|%b|%b", "a\\tb", "\\0101\\101", "\\08"]),
        "a\tb|AA|\x008"
    );
    assert_eq!(ok(&["%b%s", "x\\cy", "z"]), "x");
    assert_eq!(ok(&["[%b]", "a", "b"]), "[a][b]");
    assert_eq!(ok(&["%b"]), "");
}

#[test]
fn percent_q() {
    assert_eq!(
        ok(&[
            "%q|%q|%q|%q|%q|%q",
            "",
            "abc",
            "a b",
            "it's",
            "a:b",
            "{a,b}"
        ]),
        "''|abc|'a b'|\"it's\"|a:b|{a,b}"
    );
    assert_eq!(
        ok(&["%q|%q|%q", "a\nb", "$'x", "a b'c\x01"]),
        "'a'$'\\n''b'|'$'\\''x'|'''a b'\\''c'$'\\001'"
    );
    assert_eq!(ok(&["%q", "\u{e9}"]), "''$'\\303\\251'");
    assert_eq!(ok_bytes(&["%q", "\u{e9}"], "C.UTF-8"), "\u{e9}".as_bytes());
    // glibc で未割り当てのコードポイントは印字できない文字として扱う
    assert_eq!(ok_bytes(&["%q", "\u{5cb}"], "C.UTF-8"), b"''$'\\327\\213'");
}

#[test]
fn errors() {
    assert_eq!(
        all(&[], "C"),
        (
            "".into(),
            "printf: missing operand\nTry 'printf --help' for more information.\n".into(),
            1
        )
    );
    assert_eq!(all(&["--"], "C").2, 1);
    assert_eq!(
        all(&["ab%zy", "x"], "C"),
        (
            "ab".into(),
            "printf: %zy: invalid conversion specification\n".into(),
            1
        )
    );
    assert_eq!(
        all(&["%"], "C").1,
        "printf: %: invalid conversion specification\n"
    );
    for spec in ["%#d", "%0s", "%.3c", "%'x", "%5b", "%-q", "%y"] {
        let (_, err, code) = all(&[spec, "1"], "C");
        assert_eq!(
            (err, code),
            (
                format!("printf: {spec}: invalid conversion specification\n"),
                1
            )
        );
    }
    assert_eq!(
        all(&["%*d", "3000000000", "1"], "C"),
        (
            "".into(),
            "printf: invalid field width: '3000000000'\n".into(),
            1
        )
    );
    assert_eq!(
        all(&["%.*d", "3000000000", "1"], "C"),
        (
            "".into(),
            "printf: invalid precision: '3000000000'\n".into(),
            1
        )
    );
    assert_eq!(
        all(&["%.*d|", "-3000000000", "1"], "C"),
        ("1|".into(), "".into(), 0)
    );
    // 幅が INT_MAX を超えると glibc は EOVERFLOW で、GNU は最後に write error
    assert_eq!(
        all(&["a%9999999999db\n", "1"], "C"),
        ("ab\n".into(), "printf: write error\n".into(), 1)
    );
    assert_eq!(
        all(&["x\n", "y"], "C"),
        (
            "x\n".into(),
            "printf: warning: ignoring excess arguments, starting with 'y'\n".into(),
            0
        )
    );
}

#[test]
fn help_and_version() {
    assert!(ok(&["--help"]).starts_with("Usage: printf FORMAT [ARGUMENT]...\n"));
    assert!(ok(&["--version"]).starts_with("printf (fast-shell) "));
    // 引数が 1 つでなければ書式として扱う。省略形も書式
    assert_eq!(all(&["--help", "x"], "C").0, "--help");
    assert_eq!(ok(&["--he"]), "--he");
    assert_eq!(ok(&["%s", "--help"]), "--help");
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    let out = Command::new(BIN)
        .args(["%s\n", "x"])
        .env("LC_ALL", "C")
        .stdout(
            std::fs::OpenOptions::new()
                .write(true)
                .open("/dev/full")
                .unwrap(),
        )
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        out.stderr,
        b"printf: write error: No space left on device\n"
    );
}

/// 1 つの変換の出力が `INT_MAX - 1` バイト以上なら、glibc と同じくその変換だけを捨てて続け、
/// 最後に `write error` (出力は /dev/null に捨てる)。
#[cfg(target_os = "linux")]
#[test]
fn conversion_too_long() {
    let run = |args: &[&str]| {
        let out = Command::new(BIN)
            .args(args)
            .env("LC_ALL", "C")
            .stdout(std::fs::File::create("/dev/null").unwrap())
            .output()
            .unwrap();
        (
            String::from_utf8(out.stderr).unwrap(),
            out.status.code().unwrap(),
        )
    };
    for args in [
        &["a%2147483646s|b", "1"][..],
        &["%*d", "-2147483647", "1"],
        &["%.2147483645d", "-1"],
        &["%2147483646f", "1"],
    ] {
        assert_eq!(run(args), ("printf: write error\n".into(), 1), "{args:?}");
    }
}
