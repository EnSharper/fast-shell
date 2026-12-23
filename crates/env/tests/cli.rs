//! `env` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `env` の出力に合わせている。

use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_env");

/// 決まった環境変数だけを持つ環境で実行する。
fn run_with(args: &[&str], locale: &str) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .env_clear()
        .env("LC_ALL", locale)
        .env("FSH_A", "1")
        .env("FSH_B", "x y");
    if let Some(path) = std::env::var_os("PATH") {
        cmd.env("PATH", path);
    }
    // Windows では SystemRoot が無いとプロセスの起動に失敗することがある
    if let Some(root) = std::env::var_os("SystemRoot") {
        cmd.env("SystemRoot", root);
    }
    cmd.output().unwrap()
}

/// (標準出力, 標準エラー, 終了コード)
fn result_with(args: &[&str], locale: &str) -> (String, String, i32) {
    let out = run_with(args, locale);
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn result(args: &[&str]) -> (String, String, i32) {
    result_with(args, "C")
}

fn ok(stdout: &str) -> (String, String, i32) {
    (stdout.into(), String::new(), 0)
}

const TRY: &str = "Try 'env --help' for more information.\n";

fn usage(msg: &str) -> (String, String, i32) {
    (String::new(), format!("{msg}{TRY}"), 125)
}

#[test]
fn print_environment() {
    let (out, err, code) = result(&[]);
    assert_eq!((err.as_str(), code), ("", 0));
    for line in ["FSH_A=1", "FSH_B=x y", "LC_ALL=C"] {
        assert!(out.lines().any(|l| l == line), "{line}: {out}");
    }
    assert_eq!(result(&["-i"]), ok(""));
    assert_eq!(result(&["-"]), ok(""));
    assert_eq!(result(&["--", "-"]), ok(""));
    assert_eq!(result(&["-i", "A=1", "B=2"]), ok("A=1\nB=2\n"));
    assert_eq!(result(&["-i0", "A=1", "B=2"]), ok("A=1\0B=2\0"));
    assert_eq!(result(&["--ignore-env", "--null", "A=1"]), ok("A=1\0"));
    // 同じ名前はその位置で置き換わる
    assert_eq!(result(&["-", "A=1", "B=2", "A=3"]), ok("A=3\nB=2\n"));
}

#[test]
fn unset_variables() {
    let (out, _, code) = result(&["-u", "FSH_A", "--unset=FSH_B"]);
    assert_eq!(code, 0);
    assert!(!out.contains("FSH_"), "{out}");
    let (out, _, _) = result(&["-u", "FSH_A", "FSH_A=2"]);
    assert!(out.lines().any(|l| l == "FSH_A=2"), "{out}");
    assert_eq!(result(&["-u", "NOPE", "-i"]).2, 0);
    assert_eq!(
        result(&["-u", "a=b"]),
        (
            String::new(),
            "env: cannot unset 'a=b': Invalid argument\n".into(),
            125
        )
    );
    assert_eq!(
        result_with(&["-u", ""], "C.UTF-8").1,
        "env: cannot unset \u{2018}\u{2019}: Invalid argument\n"
    );
    // -i があれば -u は無視する
    assert_eq!(result(&["-i", "-u", "a=b"]), ok(""));
}

#[test]
fn usage_errors() {
    assert_eq!(result(&["-x"]), usage("env: invalid option -- 'x'\n"));
    assert_eq!(
        result(&["-u"]),
        usage("env: option requires an argument -- 'u'\n")
    );
    assert_eq!(
        result(&["--null=1"]),
        usage("env: option '--null' doesn't allow an argument\n")
    );
    assert_eq!(
        result(&["-i cmd"]),
        usage("env: invalid option -- ' '\nenv: use -[v]S to pass options in shebang lines\n")
    );
    assert_eq!(
        result(&["-0", "cmd"]),
        usage("env: cannot specify --null (-0) with command\n")
    );
    assert_eq!(
        result(&["-C", "/"]),
        usage("env: must specify command with --chdir (-C)\n")
    );
    assert_eq!(
        result(&["--ignore-signal=FOO", "cmd"]),
        usage("env: 'FOO': invalid signal\n")
    );
    assert_eq!(
        result(&["--block-signal=INT,0", "cmd"]),
        usage("env: '0': invalid signal\n")
    );
}

#[test]
fn help_and_version() {
    fsh_testutil::assert_help(
        BIN,
        &["-i", "--he", "-x"],
        "Usage: env [OPTION]... [-] [NAME=VALUE]... [COMMAND [ARG]...]\n",
    );
    fsh_testutil::assert_version(BIN, &["--vers"], "env");
}

#[test]
fn split_string_errors() {
    let fatal = |msg: &str| (String::new(), format!("env: {msg}\n"), 125);
    assert_eq!(
        result(&["-S", "echo 'a"]),
        fatal("no terminating quote in -S string")
    );
    assert_eq!(
        result(&["-S", "echo a\\"]),
        fatal("invalid backslash at end of string in -S")
    );
    assert_eq!(
        result(&["-S", "echo \\q"]),
        fatal("invalid sequence '\\q' in -S")
    );
    assert_eq!(
        result(&["-S", "echo \"\\c\""]),
        fatal("'\\c' must not appear in double-quoted -S string")
    );
    assert_eq!(
        result(&["-S", "echo $FSH_A x"]),
        fatal("only ${VARNAME} expansion is supported, error at: $FSH_A x")
    );
    // 分割した引数からオプションの解析をやり直す
    assert_eq!(result(&["-S", "-x"]), usage("env: invalid option -- 'x'\n"));
    assert_eq!(
        result(&["-S", "-i A=1 B=${FSH_A}", "C=2"]),
        ok("A=1\nB=1\nC=2\n")
    );
    assert_eq!(result(&["-S", "-i A=1 #B=2", "C=2"]), ok("A=1\nC=2\n"));
}

#[test]
fn debug_output() {
    let (out, err, code) = result(&["-u", "X", "-vS", "-i A=${FSH_B}"]);
    assert_eq!((out.as_str(), code), ("A=x y\n", 0));
    assert_eq!(
        err,
        "expanding ${FSH_B} into 'x y'\n\
         split -S:  '-i A=${FSH_B}'\n \
         into:    '-i'\n     \
         &    'A=x y'\n\
         cleaning environ\n\
         setenv:   A=x y\n"
    );
    let (_, err, _) = result_with(&["-v", "-u", "FSH_A"], "C.UTF-8");
    assert_eq!(err, "unset:    FSH_A\n");
}

#[cfg(unix)]
#[test]
fn run_command() {
    // OS によらず同じ結果になるよう、sh の echo で変数を表示する (BSD の printenv は名前を 1 つしか取らない)
    let show = ["sh", "-c", "echo \"${FSH_A-unset}\""];
    assert_eq!(result(&show), ok("1\n"));
    assert_eq!(result(&[&["FSH_A=2"][..], &show].concat()), ok("2\n"));
    assert_eq!(
        result(&[&["-u", "FSH_A"][..], &show].concat()),
        ok("unset\n")
    );
    // `'…'` の中の `$` は展開しない。分割した引数の後ろに残りの引数が続く
    assert_eq!(
        result(&["-S", "sh -c 'echo \"$FSH_A\"; echo \"$0\"'", "x y"]),
        ok("1\nx y\n")
    );
    assert_eq!(result(&["-C", "/", "pwd"]), ok("/\n"));
    assert_eq!(result(&["sh", "-c", "exit 3"]).2, 3);
    let (out, err, code) = result(&["-v", "-C", "/", "sh", "-c", "pwd", "a b"]);
    assert_eq!((out.as_str(), code), ("/\n", 0));
    assert_eq!(
        err,
        "chdir:    '/'\n\
         executing: sh\n   \
         arg[0]= 'sh'\n   \
         arg[1]= '-c'\n   \
         arg[2]= 'pwd'\n   \
         arg[3]= 'a b'\n"
    );
}

#[cfg(unix)]
#[test]
fn command_errors() {
    assert_eq!(
        result(&["fsh_surely_missing_command"]),
        (
            String::new(),
            "env: 'fsh_surely_missing_command': No such file or directory\n".into(),
            127
        )
    );
    assert_eq!(
        result(&["fsh missing"]),
        (
            String::new(),
            "env: 'fsh missing': No such file or directory\n\
             env: use -[v]S to pass options in shebang lines\n"
                .into(),
            127
        )
    );
    assert_eq!(
        result_with(&["/"], "C.UTF-8"),
        (
            String::new(),
            "env: \u{2018}/\u{2019}: Permission denied\n".into(),
            126
        )
    );
    assert_eq!(
        result(&["-C", "/fsh/nonexistent", "true"]),
        (
            String::new(),
            "env: cannot change directory to '/fsh/nonexistent': No such file or directory\n"
                .into(),
            125
        )
    );
}

#[cfg(target_os = "linux")]
#[test]
fn signals() {
    // 親から引き継いだシグナルの状態 (nohup・trap 等) に依存しないよう、外側の env で
    // すべてのシグナルを既定に戻し、ブロックを解除してから確かめる
    let clean = |args: &[&str]| {
        let mut all = vec!["--default-signal", BIN];
        all.extend_from_slice(args);
        result(&all)
    };
    let status = |args: &[&str]| {
        let mut all = args.to_vec();
        all.extend(["grep", "-E", "^Sig(Blk|Ign)", "/proc/self/status"]);
        clean(&all)
    };
    assert_eq!(
        status(&["--ignore-signal=INT,usr1", "--block-signal=sigterm,1"]),
        ok("SigBlk:\t0000000000004001\nSigIgn:\t0000000000000202\n")
    );
    assert_eq!(
        status(&["--block-signal", "--default-signal=INT"]).0,
        "SigBlk:\tfffffffe7ffbfefd\nSigIgn:\t0000000000000000\n"
    );
    let (_, err, code) = clean(&[
        "--ignore-signal=INT,PIPE",
        "--block-signal=PIPE",
        "--list-signal-handling",
        "true",
    ]);
    assert_eq!(code, 0);
    assert_eq!(
        err,
        "INT        ( 2): IGNORE\nPIPE       (13): BLOCK,IGNORE\n"
    );
    assert_eq!(
        clean(&["--default-signal=KILL", "true"]),
        (
            String::new(),
            "env: failed to set signal action for signal 9: Invalid argument\n".into(),
            125
        )
    );
    let (_, err, _) = clean(&[
        "-v",
        "--ignore-signal=RTMIN+1",
        "--block-signal=130",
        "true",
    ]);
    assert_eq!(
        err,
        "Reset signal RTMIN+1 (35) to IGNORE\n\
         signal INT (2) mask set to BLOCK\n\
         executing: true\n   \
         arg[0]= 'true'\n"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn write_error_exits_with_125() {
    fsh_testutil::assert_write_error_status(BIN, &[], "env", 125);
}

/// 標準エラーに書けなければ、GNU の close_stdout と同じく終了コードは 125 (書かなければ影響しない。
/// exec に成功すればコマンドの終了コード)。
#[cfg(target_os = "linux")]
#[test]
fn stderr_write_error_exits_with_125() {
    use std::process::Stdio;
    let status = |args: &[&str]| {
        let full = fsh_testutil::dev_full();
        Command::new(BIN)
            .args(args)
            .env("LC_ALL", "C")
            .stdout(Stdio::null())
            .stderr(full)
            .status()
            .unwrap()
            .code()
    };
    assert_eq!(status(&["fsh-no-such-command"]), Some(125));
    assert_eq!(status(&["/"]), Some(125));
    assert_eq!(status(&["--bogus"]), Some(125));
    // -v の出力 (GNU の devmsg) に失敗しても、終了時に 125
    assert_eq!(status(&["-i", "-v"]), Some(125));
    // 標準エラーに何も書かなければ影響しない
    assert_eq!(status(&["-i"]), Some(0));
    assert_eq!(status(&["sh", "-c", "exit 3"]), Some(3));
    // -v でも exec に成功すればコマンドの終了コード
    assert_eq!(status(&["-v", "sh", "-c", "exit 4"]), Some(4));

    // 閉じた標準エラー (`2>&-`) でも同じ
    let closed = |cmd: &str| {
        Command::new("sh")
            .args(["-c", &format!("exec \"$0\" {cmd} 2>&-"), BIN])
            .env("LC_ALL", "C")
            .stdout(Stdio::null())
            .status()
            .unwrap()
            .code()
    };
    assert_eq!(closed("fsh-no-such-command"), Some(125));
    assert_eq!(closed("-i -v"), Some(125));
    assert_eq!(closed("-i"), Some(0));
}

#[cfg(windows)]
#[test]
fn windows_commands() {
    // コマンドの終了コードを引き継ぐ
    assert_eq!(result(&["cmd", "/c", "exit 3"]).2, 3);
    // 変数名の大文字・小文字を区別しない
    let (out, _, code) = result(&["-u", "path"]);
    assert_eq!(code, 0);
    assert!(
        !out.lines()
            .any(|l| l.to_ascii_uppercase().starts_with("PATH=")),
        "{out}"
    );
    assert_eq!(result(&["fsh_surely_missing_command"]).2, 127);
    assert_eq!(
        result(&["=x"]),
        (
            String::new(),
            "env: cannot set '': Invalid argument\n".into(),
            125
        )
    );
}

/// 書き込みは成功し、終了時の標準出力の `close` で初めて失敗が分かった場合も、GNU と同じく失敗として報告する。
#[test]
fn stdout_close_errors_are_reported() {
    let dir = fsh_testutil::workdir!("stdout_close_errors");
    std::fs::write(dir.join("in"), "a\n").unwrap();
    let args = &["no-such-command-xyz"];
    let Some(out) = fsh_testutil::run_with_close_failure(BIN, args, &dir, "so", Some("so")) else {
        return;
    };
    // 終了コードは env 自体のエラーの 125 (127 ではない)
    assert!(
        out.stderr
            .ends_with("env: write error: Input/output error\n"),
        "{}",
        out.stderr
    );
    assert_eq!(out.code, Some(125));
}
