//! `dircolors` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `dircolors` の出力に合わせている。

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_dircolors");

/// 決まった環境変数だけを持つ環境で実行する (`env` は追加する変数)。
fn run_env(args: &[&str], env: &[(&str, &str)], stdin: Option<&[u8]>) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args).env_clear().env("LC_ALL", "C");
    // Windows では SystemRoot が無いとプロセスの起動に失敗することがある
    if let Some(root) = std::env::var_os("SystemRoot") {
        cmd.env("SystemRoot", root);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    let mut pipe = child.stdin.take().unwrap();
    if let Some(data) = stdin {
        pipe.write_all(data).unwrap();
    }
    drop(pipe);
    child.wait_with_output().unwrap()
}

/// (標準出力, 標準エラー, 終了コード)
fn result_env(args: &[&str], env: &[(&str, &str)], stdin: Option<&[u8]>) -> (String, String, i32) {
    let out = run_env(args, env, stdin);
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

/// `TERM=xterm`・`SHELL=/bin/sh` で実行する。
fn result(args: &[&str], stdin: Option<&[u8]>) -> (String, String, i32) {
    result_env(args, &[("TERM", "xterm"), ("SHELL", "/bin/sh")], stdin)
}

/// 標準出力だけ (標準エラーが空で終了コードが 0 であることも確かめる)。
fn stdout_of(args: &[&str], stdin: &[u8]) -> String {
    let (out, err, code) = result(args, Some(stdin));
    assert_eq!((err.as_str(), code), ("", 0), "{args:?}");
    out
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/dircolors")
        .join(name)
}

#[test]
fn print_database_matches_gnu() {
    let expected = std::fs::read_to_string(fixture("print-database.txt")).unwrap();
    assert_eq!(result(&["-p"], None), (expected.clone(), String::new(), 0));
    assert_eq!(result(&["--print-database"], None).0, expected);
}

#[test]
fn default_database_matches_gnu() {
    let bourne = std::fs::read_to_string(fixture("default-sh.txt")).unwrap();
    let csh = std::fs::read_to_string(fixture("default-csh.txt")).unwrap();
    assert_eq!(result(&["-b"], None), (bourne.clone(), String::new(), 0));
    assert_eq!(result(&["--sh"], None).0, bourne);
    assert_eq!(result(&["--bourne-shell"], None).0, bourne);
    assert_eq!(result(&["-c"], None), (csh.clone(), String::new(), 0));
    assert_eq!(result(&["--csh"], None).0, csh);
    assert_eq!(result(&["--c-shell"], None).0, csh);
    // 既定のデータベースを読み直しても同じ
    let db = std::fs::read(fixture("print-database.txt")).unwrap();
    assert_eq!(stdout_of(&["-b", "-"], &db), bourne);
}

#[test]
fn shell_guess() {
    let sh = |shell: &str| result_env(&[], &[("SHELL", shell), ("TERM", "dumb")], None);
    assert_eq!(sh("/bin/bash").0, "LS_COLORS='';\nexport LS_COLORS\n");
    assert_eq!(sh("/bin/csh").0, "setenv LS_COLORS ''\n");
    assert_eq!(sh("tcsh").0, "setenv LS_COLORS ''\n");
    // 最後の要素の末尾に `/` があれば csh ではない
    assert_eq!(sh("/bin/csh/").0, "LS_COLORS='';\nexport LS_COLORS\n");
    let msg = "dircolors: no SHELL environment variable, and no shell type option given\n";
    assert_eq!(sh(""), (String::new(), msg.into(), 1));
    assert_eq!(
        result_env(&[], &[("TERM", "dumb")], None),
        (String::new(), msg.into(), 1)
    );
    // `--print-ls-colors` は SHELL を見ない
    assert_eq!(
        result_env(&["--print-ls-colors"], &[("TERM", "dumb")], None).2,
        0
    );
}

#[test]
fn quoting() {
    let input = b"*.x a'b\n.y c:d=e\n*z\\: 1\n.w a\\\\:b\n.v ^=x\n.t a^:b\n*a=b x=y:z\n";
    assert_eq!(
        stdout_of(&["-b", "-"], input),
        "LS_COLORS='*.x=a'\\''b:*.y=c\\:d\\=e:*z\\:=1:*.w=a\\\\\\:b:*.v=^=x:*.t=a^:b:\
         *a\\=b=x\\=y\\:z:';\nexport LS_COLORS\n"
    );
    assert_eq!(
        stdout_of(&["--print-ls-colors", "-"], b"*.x a'b\n.y c:d\n"),
        "\x1b[a'bm*.x\ta'b\x1b[0m\n\x1b[c:dm*.y\tc:d\x1b[0m\n"
    );
}

#[test]
fn line_syntax() {
    let input = b"  # x\nDIR 01 # comment\nLINK#x 1\n\t.e\t3\t\n.f 4 5 6\n\x0b\x0c.g 7\r\nnorm 1\n\
                  options -F\nCOLOR tty\neightbit 1\nDIR 02\x00junk\n";
    assert_eq!(
        stdout_of(&["-c", "-"], input),
        "setenv LS_COLORS 'di=01:*.e=3:*.f=4 5 6:*.g=7:no=1:di=02:'\n"
    );
    // 改行で終わらない最後の行も読む
    assert_eq!(
        stdout_of(&["-c", "-"], b"DIR 01\n.c 02"),
        "setenv LS_COLORS 'di=01:*.c=02:'\n"
    );
    assert_eq!(stdout_of(&["-c", "-"], b""), "setenv LS_COLORS ''\n");
}

#[test]
fn errors_in_database() {
    // 最初の TERM の行より前と、一致しない TERM の区間の未知のキーワードは黙って無視する
    let input = b"FOO 1\nDIR\nTERM nomatch\nBAR 2\nTERM x*\nBAZ 3\n.c #x\nDIR 01\n";
    assert_eq!(
        result(&["-b", "-"], Some(input)),
        (
            String::new(),
            "dircolors: -:2: invalid line;  missing second token\n\
             dircolors: -:6: unrecognized keyword BAZ\n\
             dircolors: -:7: invalid line;  missing second token\n"
                .into(),
            1
        )
    );
}

#[test]
fn term_matching() {
    let input = b"DIR 01\nTERM xterm*\nTERM screen.*\nCOLORTERM ?*\n.a 1\nTERM dumb\n.b 2\n\
                  TERM [!x]*\n.c 3\nTERM none\n.d 4\n";
    let colors = |env: &[(&str, &str)]| {
        let mut env = env.to_vec();
        env.push(("SHELL", "/bin/sh"));
        let (out, err, code) = result_env(&["--print-ls-colors", "-"], &env, Some(input));
        assert_eq!((err.as_str(), code), ("", 0));
        out.lines()
            .map(|l| {
                l.split('\t')
                    .next()
                    .unwrap()
                    .rsplit('m')
                    .next()
                    .unwrap()
                    .to_owned()
            })
            .collect::<Vec<_>>()
            .join(",")
    };
    assert_eq!(colors(&[("TERM", "xterm-256color")]), "di,*.a");
    assert_eq!(colors(&[("TERM", "screen.linux")]), "di,*.a,*.c");
    assert_eq!(colors(&[("TERM", "dumb")]), "di,*.b,*.c");
    assert_eq!(
        colors(&[("TERM", "vt100"), ("COLORTERM", "truecolor")]),
        "di,*.a,*.c"
    );
    // COLORTERM が空なら `?*` に一致しない
    assert_eq!(colors(&[("TERM", "vt100"), ("COLORTERM", "")]), "di,*.c");
    // TERM が未設定か空なら `none`
    assert_eq!(colors(&[]), "di,*.c,*.d");
    assert_eq!(colors(&[("TERM", "")]), "di,*.c,*.d");
}

/// ファイルが見つからないときのメッセージ (ENOENT と Windows の ERROR_FILE_NOT_FOUND はどちらも 2)。
fn not_found() -> String {
    fsh_common::io_error_message(&std::io::Error::from_raw_os_error(2))
}

#[test]
fn file_errors() {
    assert_eq!(
        result(&["-b", "nonexistent"], None),
        (
            String::new(),
            format!("dircolors: nonexistent: {}\n", not_found()),
            1
        )
    );
    // 結合テストの作業ディレクトリはパッケージのルート
    assert_eq!(
        result(&["-b", "src"], None),
        (
            String::new(),
            "dircolors: src: read error: Is a directory\n".into(),
            1
        )
    );
}

#[test]
fn usage_errors() {
    let try_help = "Try 'dircolors --help' for more information.\n";
    assert_eq!(
        result(&["-p", "-b"], None),
        (
            String::new(),
            format!(
                "dircolors: the options to output non shell syntax,\n\
                 and to select a shell syntax are mutually exclusive\n{try_help}"
            ),
            1
        )
    );
    assert_eq!(
        result(&["--print-ls-colors", "-p"], None).1,
        format!(
            "dircolors: options --print-database and --print-ls-colors are mutually exclusive\n\
             {try_help}"
        )
    );
    assert_eq!(
        result(&["-p", "x"], None).1,
        format!(
            "dircolors: extra operand 'x'\n\
             file operands cannot be combined with --print-database (-p)\n{try_help}"
        )
    );
    assert_eq!(
        result(&["a", "b"], None).1,
        format!("dircolors: extra operand 'b'\n{try_help}")
    );
    assert_eq!(
        result(&["--pr"], None).1,
        format!(
            "dircolors: option '--pr' is ambiguous; possibilities: '--print-database' \
             '--print-ls-colors'\n{try_help}"
        )
    );
    assert_eq!(
        result(&["-x"], None),
        (
            String::new(),
            format!("dircolors: invalid option -- 'x'\n{try_help}"),
            1
        )
    );
}

#[test]
fn help_and_version() {
    let (out, err, code) = result(&["--help"], None);
    assert!(out.starts_with("Usage: dircolors [OPTION]... [FILE]\n"));
    assert_eq!((err.as_str(), code), ("", 0));
    let (out, _, code) = result(&["--version"], None);
    assert!(out.starts_with("dircolors (fast-shell) "));
    assert_eq!(code, 0);
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    let out = Command::new(BIN)
        .arg("-p")
        .stdout(std::fs::File::create("/dev/full").unwrap())
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "dircolors: write error: No space left on device\n"
    );
    assert_eq!(out.status.code(), Some(1));
}
