//! `nproc` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `nproc` の出力に合わせている。処理装置の数は環境によって
//! 異なるため、OpenMP の環境変数で値を決めるか、オプションどうしの関係で確かめる。

use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_nproc");

/// 環境変数 `envs` を設定して実行する (OpenMP の環境変数と POSIXLY_CORRECT は既定で消す)。
fn run(args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .env("LC_ALL", "C")
        .env_remove("OMP_NUM_THREADS")
        .env_remove("OMP_THREAD_LIMIT")
        .env_remove("POSIXLY_CORRECT");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().unwrap()
}

/// (標準出力, 標準エラー, 終了コード)
fn result(out: Output) -> (String, String, i32) {
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn ok(s: &str) -> (String, String, i32) {
    (format!("{s}\n"), String::new(), 0)
}

/// 出力された数。
fn count(args: &[&str], envs: &[(&str, &str)]) -> u64 {
    let (out, err, code) = result(run(args, envs));
    assert_eq!((err.as_str(), code), ("", 0), "{args:?} {envs:?}");
    out.trim_end().parse().unwrap()
}

#[test]
fn omp_num_threads() {
    let cases = [
        ("1", "1"),
        ("3", "3"),
        ("100", "100"),
        (" 3 ", "3"),
        ("\t2\n", "2"),
        ("3,2,1", "3"),
        (" 5 ,x", "5"),
        ("007", "7"),
    ];
    for (value, expected) in cases {
        assert_eq!(
            result(run(&[], &[("OMP_NUM_THREADS", value)])),
            ok(expected),
            "{value:?}"
        );
    }
    // 不正な値・0 は無視する
    let current = count(&[], &[]);
    for value in ["", "0", "3x", "x", "-3", "+3", ",3", "1.5", "3 4"] {
        assert_eq!(
            count(&[], &[("OMP_NUM_THREADS", value)]),
            current,
            "{value:?}"
        );
    }
}

#[cfg(all(unix, target_pointer_width = "64"))]
#[test]
fn omp_num_threads_overflow() {
    // strtoul と同じく unsigned long の最大値になる
    assert_eq!(
        result(run(&[], &[("OMP_NUM_THREADS", "99999999999999999999999")])),
        ok("18446744073709551615")
    );
}

#[test]
fn omp_thread_limit() {
    let lim =
        |n: &str, l: &str| result(run(&[], &[("OMP_NUM_THREADS", n), ("OMP_THREAD_LIMIT", l)]));
    assert_eq!(lim("100", "7"), ok("7"));
    assert_eq!(lim("3", "7"), ok("3"));
    assert_eq!(lim("100", "7,1"), ok("7"));
    // 上限が 0 や不正なら制限しない
    assert_eq!(lim("100", "0"), ok("100"));
    assert_eq!(lim("100", "x"), ok("100"));
    // OMP_NUM_THREADS が無ければ処理装置の数を制限する
    assert_eq!(result(run(&[], &[("OMP_THREAD_LIMIT", "1")])), ok("1"));
    assert_eq!(
        result(run(&["--ignore=5"], &[("OMP_THREAD_LIMIT", "1")])),
        ok("1")
    );
}

#[test]
fn all_ignores_omp() {
    let all = count(&["--all"], &[]);
    assert!(all >= count(&[], &[]));
    assert_eq!(count(&["--all"], &[("OMP_NUM_THREADS", "1000")]), all);
    assert_eq!(count(&["--all"], &[("OMP_THREAD_LIMIT", "1")]), all);
    assert_eq!(count(&["--al"], &[]), all);
}

#[test]
fn ignore() {
    let env = [("OMP_NUM_THREADS", "8")];
    assert_eq!(result(run(&["--ignore=3"], &env)), ok("5"));
    assert_eq!(result(run(&["--ignore", "7"], &env)), ok("1"));
    // 結果は 1 未満にならない
    assert_eq!(result(run(&["--ignore=8"], &env)), ok("1"));
    assert_eq!(result(run(&["--i=100"], &env)), ok("1"));
    assert_eq!(result(run(&["--ignore=+2", "--ignore= 1"], &env)), ok("7"));
    let all = count(&["--all"], &[]);
    assert_eq!(count(&["--all", "--ignore=1"], &[]), (all - 1).max(1));
}

#[test]
fn ignore_errors() {
    let fatal = |arg: &str, msg: &str| {
        assert_eq!(
            result(run(&[arg], &[])),
            (String::new(), format!("nproc: {msg}\n"), 1),
            "{arg}"
        );
    };
    fatal("--ignore=x", "invalid number: 'x'");
    fatal("--ignore=", "invalid number: ''");
    fatal("--ignore=-1", "invalid number: '-1'");
    fatal("--ignore=1k", "invalid number: '1k'");
    fatal(
        "--ignore=99999999999999999999",
        "invalid number: '99999999999999999999': Value too large for defined data type",
    );
    // 引用符はロケールに従う
    let mut cmd = Command::new(BIN);
    cmd.args(["--ignore=x"]).env("LC_ALL", "C.UTF-8");
    assert_eq!(
        result(cmd.output().unwrap()),
        (String::new(), "nproc: invalid number: ‘x’\n".into(), 1)
    );
}

#[test]
fn usage_errors() {
    let usage = |args: &[&str], msg: &str| {
        assert_eq!(
            result(run(args, &[])),
            (
                String::new(),
                format!("nproc: {msg}\nTry 'nproc --help' for more information.\n"),
                1
            ),
            "{args:?}"
        );
    };
    usage(&["a"], "extra operand 'a'");
    usage(&["a", "b"], "extra operand 'a'");
    usage(&["--", "--all"], "extra operand '--all'");
    usage(&["--ignore"], "option '--ignore' requires an argument");
    usage(&["-x"], "invalid option -- 'x'");
    usage(&["--foo"], "unrecognized option '--foo'");
    usage(&["--all=1"], "option '--all' doesn't allow an argument");
    // 値の誤りはオペランドの検査より先
    assert_eq!(
        result(run(&["a", "--ignore=x"], &[])),
        (String::new(), "nproc: invalid number: 'x'\n".into(), 1)
    );
    // POSIXLY_CORRECT なら最初のオペランド以降はオプションとみなさない
    assert_eq!(
        result(run(&["a", "--ignore=x"], &[("POSIXLY_CORRECT", "1")])).1,
        "nproc: extra operand 'a'\nTry 'nproc --help' for more information.\n"
    );
}

#[test]
fn help_and_version() {
    let (out, err, code) = result(run(&["a", "--help"], &[]));
    assert!(out.starts_with("Usage: nproc [OPTION]...\n"), "{out}");
    assert_eq!((err.as_str(), code), ("", 0));
    // --ignore の誤りは読んだ時点で報告する
    assert_eq!(result(run(&["--he", "--ignore=x"], &[])).2, 0);
    assert_eq!(result(run(&["--ignore=x", "--help"], &[])).2, 1);
    let (out, _, code) = result(run(&["--version"], &[]));
    assert!(out.starts_with("nproc (fast-shell) "), "{out}");
    assert_eq!(code, 0);
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    let out = Command::new(BIN)
        .stdout(std::fs::File::create("/dev/full").unwrap())
        .env("LC_ALL", "C")
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "nproc: write error: No space left on device\n"
    );
    assert_eq!(out.status.code(), Some(1));
}
