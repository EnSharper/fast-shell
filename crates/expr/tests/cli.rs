//! `expr` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `expr` の実際の出力に合わせている。

use std::process::{Command, Output};

const EXPR: &str = env!("CARGO_BIN_EXE_expr");

fn run_with(args: &[&str], locale: &str) -> Output {
    Command::new(EXPR)
        .args(args)
        .env("LC_ALL", locale)
        .env_remove("POSIXLY_CORRECT")
        .output()
        .unwrap()
}

/// 標準出力と終了コードを確かめる (標準エラーは空)。
fn assert_out(args: &[&str], locale: &str, stdout: &str, code: i32) {
    let out = run_with(args, locale);
    assert_eq!(String::from_utf8_lossy(&out.stdout), stdout, "{args:?}");
    assert_eq!(out.status.code(), Some(code), "{args:?}");
    assert!(
        out.stderr.is_empty(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// 標準エラーと終了コードを確かめる (標準出力は空)。
fn assert_err(args: &[&str], locale: &str, stderr: &str, code: i32) {
    let out = run_with(args, locale);
    assert!(out.stdout.is_empty(), "{args:?}");
    assert_eq!(String::from_utf8_lossy(&out.stderr), stderr, "{args:?}");
    assert_eq!(out.status.code(), Some(code), "{args:?}");
}

#[test]
fn arithmetic() {
    for (args, out, code) in [
        (&["1", "+", "2", "*", "3"][..], "7\n", 0),
        (&["(", "1", "+", "2", ")", "*", "3"], "9\n", 0),
        (&["1", "-", "2", "-", "3"], "-4\n", 0),
        (&["12", "/", "3", "/", "2"], "2\n", 0),
        (&["-7", "/", "2"], "-3\n", 0),
        (&["-7", "%", "2"], "-1\n", 0),
        (&["7", "%", "-2"], "1\n", 0),
        (&["-5", "+", "5"], "0\n", 1),
        (&["007", "+", "0"], "7\n", 0),
        (
            &["9223372036854775807", "+", "1"],
            "9223372036854775808\n",
            0,
        ),
        (
            &["-9223372036854775808", "/", "-1"],
            "9223372036854775808\n",
            0,
        ),
        (
            &["99999999999999999999999", "*", "99999999999999999999"],
            "9999999999999999999899900000000000000000001\n",
            0,
        ),
        (
            &[
                "123456789012345678901234567890123456789",
                "%",
                "-98765432109876543210",
            ],
            "15297067891529706789\n",
            0,
        ),
    ] {
        assert_out(args, "C", out, code);
    }
}

#[test]
fn strings_and_logic() {
    for (args, out, code) in [
        (&[""][..], "\n", 1),
        (&["-"], "-\n", 0),
        (&["-00"], "-00\n", 1),
        (&["a", "&", "b"], "a\n", 0),
        (&["a", "&", ""], "0\n", 1),
        (&["", "|", ""], "0\n", 1),
        (&["0", "|", "b"], "b\n", 0),
        // 評価しない右辺の 0 での除算・不正な正規表現はエラーにならない
        (&["1", "|", "a", "/", "0"], "1\n", 0),
        (&["0", "&", "a", ":", "\\("], "0\n", 1),
        (&["10", "<", "9"], "0\n", 1),
        (&["10", "<", "9a"], "1\n", 0),
        (&["-0", "=", "0"], "1\n", 0),
        (&["a", "==", "a"], "1\n", 0),
        (&["+", "length"], "length\n", 0),
        (&["--", "--"], "--\n", 0),
        (&["--help", "x"], "", 2),
        (&["--hel=x"], "--hel=x\n", 0),
        (&["-x"], "-x\n", 0),
    ] {
        if code == 2 {
            assert_err(
                args,
                "C",
                "expr: syntax error: unexpected argument 'x'\n",
                2,
            );
        } else {
            assert_out(args, "C", out, code);
        }
    }
}

#[test]
fn functions() {
    for (args, out, code) in [
        (&["length", "hello"][..], "5\n", 0),
        (&["length", ""], "0\n", 1),
        (&["substr", "hello", "2", "3"], "ell\n", 0),
        (&["substr", "hello", "2", "100"], "ello\n", 0),
        (&["substr", "hello", "0", "1"], "\n", 1),
        (&["substr", "hello", "-1", "1"], "\n", 1),
        (&["substr", "hello", "a", "1"], "\n", 1),
        (&["index", "hello", "lo"], "3\n", 0),
        (&["index", "hello", "z"], "0\n", 1),
        (&["abc", ":", "a\\(.\\)"], "b\n", 0),
        (&["abc", ":", "b"], "0\n", 1),
        (&["abc", ":", ".*"], "3\n", 0),
        (&["a", ":", "\\(b\\)*"], "\n", 1),
        (&["abab", ":", "\\(ab\\)\\1"], "ab\n", 0),
        (&["match", "abc", "a*"], "1\n", 0),
        (&["a\nb", ":", "a$"], "0\n", 1),
    ] {
        assert_out(args, "C", out, code);
    }
}

#[test]
fn multibyte() {
    for (args, c, utf8) in [
        (&["length", "héllo"][..], "6\n", "5\n"),
        (&["substr", "héllo", "2", "3"], "él\n", "éll\n"),
        (&["index", "héllo", "l"], "4\n", "3\n"),
        (&["héllo", ":", "h.l"], "0\n", "3\n"),
        (&["héllo", ":", ".*"], "6\n", "5\n"),
    ] {
        let code = |s: &str| i32::from(s == "0\n");
        assert_out(args, "C", c, code(c));
        assert_out(args, "C.UTF-8", utf8, code(utf8));
    }
}

#[test]
fn errors() {
    for (args, msg, code) in [
        (
            &[][..],
            "expr: missing operand\nTry 'expr --help' for more information.\n",
            2,
        ),
        (
            &["--"],
            "expr: missing operand\nTry 'expr --help' for more information.\n",
            2,
        ),
        (&["1", "/", "0"], "expr: division by zero\n", 2),
        (&["1", "%", "0"], "expr: division by zero\n", 2),
        (&["a", "+", "1"], "expr: non-integer argument\n", 2),
        (&["+1", "+", "1"], "expr: non-integer argument\n", 2),
        (
            &["1", "2"],
            "expr: syntax error: unexpected argument '2'\n",
            2,
        ),
        (
            &["1", "+"],
            "expr: syntax error: missing argument after '+'\n",
            2,
        ),
        (
            &["length"],
            "expr: syntax error: missing argument after 'length'\n",
            2,
        ),
        (
            &["(", "1"],
            "expr: syntax error: expecting ')' after '1'\n",
            2,
        ),
        (
            &["(", "1", "2"],
            "expr: syntax error: expecting ')' instead of '2'\n",
            2,
        ),
        (&[")"], "expr: syntax error: unexpected ')'\n", 2),
        (&["a", ":", "\\("], "expr: Unmatched ( or \\(\n", 2),
        (&["a", ":", "\\)"], "expr: Unmatched ) or \\)\n", 2),
        (&["a", ":", "["], "expr: Invalid regular expression\n", 2),
        (
            &["a", ":", "[a"],
            "expr: Unmatched [, [^, [:, [., or [=\n",
            2,
        ),
        (&["a", ":", "\\1"], "expr: Invalid back reference\n", 2),
        (
            &["a", ":", "a\\{2,1\\}"],
            "expr: Invalid content of \\{\\}\n",
            2,
        ),
    ] {
        assert_err(args, "C", msg, code);
    }
    assert_err(
        &["1", "2"],
        "C.UTF-8",
        "expr: syntax error: unexpected argument ‘2’\n",
        2,
    );
}

#[test]
fn help_and_version() {
    for arg in ["--help", "--he", "--version", "--v"] {
        let out = run_with(&[arg], "C");
        assert_eq!(out.status.code(), Some(0));
        assert!(out.stderr.is_empty());
        let text = String::from_utf8(out.stdout).unwrap();
        if arg.starts_with("--h") {
            assert!(text.starts_with("Usage: expr EXPRESSION\n"), "{text}");
        } else {
            assert!(text.starts_with("expr (fast-shell) "), "{text}");
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    let out = Command::new(EXPR)
        .arg("1")
        .stdout(std::fs::File::create("/dev/full").unwrap())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "expr: write error: No space left on device\n"
    );
}

/// 深い入れ子 (GNU は 8 MiB のスタックで括弧 1 万 2 千段程度で異常終了する) も評価できる。
///
/// Windows はコマンドライン全体が 32767 文字までなので、それに収まる深さにする (それでも主スレッドの
/// 既定の 1 MiB のスタックでは足りない深さで、大きなスタックのスレッドで評価する経路を通る)。
#[test]
fn deep_nesting() {
    let (parens, lengths) = if cfg!(windows) {
        (6_000, 4_000)
    } else {
        (30_000, 60_000)
    };
    let mut args = vec!["("; parens];
    args.push("1");
    args.extend(std::iter::repeat_n(")", parens));
    assert_out(&args, "C", "1\n", 0);
    let mut args = vec!["length"; lengths];
    args.push("abc");
    assert_out(&args, "C", "1\n", 0);
}

/// 標準エラーに書けなければ、GNU の `close_stdout` と同じく終了コードは `EXPR_FAILURE` (3)。
#[cfg(target_os = "linux")]
#[test]
fn stderr_write_failure() {
    for (args, stdout) in [(&["1", "+", "a"][..], ""), (&[][..], "")] {
        // /dev/full (ENOSPC) と、読み込み専用の /dev/null (EBADF。閉じた標準エラーに当たる)
        for err in [
            std::fs::File::create("/dev/full").unwrap(),
            std::fs::File::open("/dev/null").unwrap(),
        ] {
            let out = Command::new(EXPR)
                .args(args)
                .env("LC_ALL", "C")
                .stderr(err)
                .output()
                .unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stdout), stdout, "{args:?}");
            assert_eq!(out.status.code(), Some(3), "{args:?}");
        }
    }
}

/// 標準エラーに書けなければ 3 (C の `main` から戻る経路の終了時のフック。全プラットフォーム)。
///
/// 読み込み専用で開いたファイルを標準エラーにする (書き込みは Unix では `EBADF`、Windows では
/// `ERROR_ACCESS_DENIED` で失敗する)。
#[test]
fn stderr_write_failure_read_only() {
    let path = std::env::temp_dir().join(format!("fsh-expr-ro-{}", std::process::id()));
    std::fs::write(&path, b"").unwrap();
    let out = Command::new(EXPR)
        .args(["1", "+", "a"])
        .env("LC_ALL", "C")
        .stderr(std::fs::File::open(&path).unwrap())
        .output()
        .unwrap();
    std::fs::remove_file(&path).unwrap();
    assert!(out.stdout.is_empty());
    assert_eq!(out.status.code(), Some(3));
}
