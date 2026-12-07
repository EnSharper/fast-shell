//! `id` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `id` の出力に合わせている。ユーザー・グループの
//! データベースは環境によって違うため、どの Unix にもある root (UID 0) を使うか、
//! システムの `id` (GNU) と比べる。

use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_id");

const TRY_HELP: &str = "Try 'id --help' for more information.\n";

fn run_env(args: &[&str], posixly_correct: bool) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args).env("LC_ALL", "C");
    if posixly_correct {
        cmd.env("POSIXLY_CORRECT", "1");
    } else {
        cmd.env_remove("POSIXLY_CORRECT");
    }
    cmd.output().unwrap()
}

fn run(args: &[&str]) -> Output {
    run_env(args, false)
}

/// (標準出力, 標準エラー, 終了コード)
fn result(out: Output) -> (String, String, i32) {
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

/// SELinux が無効と判定されるか (`id -Z` が `works only on an SELinux-enabled kernel` で失敗する)。
fn selinux_disabled() -> bool {
    result(run(&["-Z"]))
        .1
        .contains("works only on an SELinux-enabled kernel")
}

fn fail(msg: &str) -> (String, String, i32) {
    (String::new(), format!("id: {msg}\n"), 1)
}

#[test]
fn usage_errors() {
    let cases: [(&[&str], &str); 5] = [
        (&["-x"], "invalid option -- 'x'"),
        (&["--foo"], "unrecognized option '--foo'"),
        (
            &["--gr"],
            "option '--gr' is ambiguous; possibilities: '--group' '--groups'",
        ),
        (&["--user=1"], "option '--user' doesn't allow an argument"),
        (&["-xZ"], "invalid option -- 'x'"),
    ];
    for (args, msg) in cases {
        assert_eq!(
            result(run(args)),
            (String::new(), format!("id: {msg}\n{TRY_HELP}"), 1),
            "{args:?}"
        );
    }
}

#[test]
fn option_conflicts() {
    let cases: [(&[&str], &str); 6] = [
        (&["-ug"], "cannot print \"only\" of more than one choice"),
        (
            &["-G", "--user", "root"],
            "cannot print \"only\" of more than one choice",
        ),
        (
            &["-n"],
            "cannot print only names or real IDs in default format",
        ),
        (
            &["-ar", "root"],
            "cannot print only names or real IDs in default format",
        ),
        (&["-z"], "option --zero not permitted in default format"),
        (
            &["-z", "nosuch"],
            "option --zero not permitted in default format",
        ),
    ];
    for (args, msg) in cases {
        assert_eq!(result(run(args)), fail(msg), "{args:?}");
    }
}

/// SELinux が無効なシステムでは `-Z` を現れた時点で拒む。
#[test]
fn context_without_selinux() {
    if !selinux_disabled() {
        return;
    }
    let msg = "--context (-Z) works only on an SELinux-enabled kernel";
    for args in [
        &["-Z"][..],
        &["-Z", "--help"],
        &["-Zx"],
        &["-uZ"],
        &["root", "-Z"],
    ] {
        assert_eq!(result(run(args)), fail(msg), "{args:?}");
    }
    // その前の --help は有効
    assert_eq!(result(run(&["--help", "-Z"])).2, 0);
}

#[test]
fn help_and_version() {
    let (out, err, code) = result(run(&["-u", "--help"]));
    assert_eq!((err.as_str(), code), ("", 0));
    assert!(out.starts_with("Usage: id [OPTION]... [USER]...\nPrint user and group information for each specified USER,\n"), "{out}");
    assert_eq!(
        result(run(&["--v", "--help"])).0,
        format!("id (fast-shell) {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn no_such_user() {
    assert_eq!(
        result(run(&["fsh-no-such-user"])),
        fail("'fsh-no-such-user': no such user")
    );
    // 名前でも数字でもない指定・UID の範囲外・-1
    for spec in ["+fsh-no-such-user", "-1", "4294967295", "0x10", "+"] {
        assert_eq!(
            result(run(&["-u", "--", spec])),
            fail(&format!("'{spec}': no such user")),
            "{spec}"
        );
    }
    // 制御文字はエスケープし、UTF-8 では ‘…’ で囲む
    assert_eq!(result(run(&["a\nb"])), fail("'a\\nb': no such user"));
    let out = Command::new(BIN)
        .arg("é")
        .env("LC_ALL", "C.UTF-8")
        .output()
        .unwrap();
    assert_eq!(result(out), fail("\u{2018}\u{e9}\u{2019}: no such user"));
}

/// 空の指定は `no such user` (Linux ではそれまでの errno が付く。GNU と同じ)。
#[cfg(target_os = "linux")]
#[test]
fn empty_user() {
    if !selinux_disabled() {
        return;
    }
    assert_eq!(
        result(run(&["-u", ""])),
        fail("'': no such user: No such file or directory")
    );
    // 名前を引いた後は errno が 0 になる
    let (out, err, code) = result(run(&["-u", "0", ""]));
    assert_eq!(
        (out.as_str(), err.as_str(), code),
        ("0\n", "id: '': no such user\n", 1)
    );
}

/// 数字が `unsigned long` の幅であふれたら `ERANGE` が付き、次の空の指定にも残る (GNU と同じ)。
#[cfg(unix)]
#[test]
fn numeric_overflow() {
    // strerror (ERANGE) (glibc は Numerical result out of range、macOS は Result too large)
    let erange = format!(
        ": {}",
        fsh_common::io_error_message(&std::io::Error::from_raw_os_error(libc::ERANGE))
    );
    let erange = erange.as_str();
    for spec in [
        "99999999999999999999",
        "18446744073709551616",
        "99999999999999999999x",
        " 99999999999999999999",
        "+99999999999999999999",
    ] {
        assert_eq!(
            result(run(&["-u", "--", spec, ""])),
            (
                String::new(),
                format!("id: '{spec}': no such user{erange}\nid: '': no such user{erange}\n"),
                1
            ),
            "{spec}"
        );
    }
    // 64 ビットの unsigned long には収まる (UID の範囲外なので no such user だけ)
    let wide = if cfg!(target_pointer_width = "64") {
        ""
    } else {
        erange
    };
    for spec in ["18446744073709551615", "4294967296", "4294967296x"] {
        assert_eq!(
            result(run(&["-u", spec, ""])).1,
            format!("id: '{spec}': no such user{wide}\nid: '': no such user{wide}\n"),
            "{spec}"
        );
    }
}

/// 数字の指定 (先頭の空白と `+` を許す) と、名前の表示。
#[cfg(unix)]
#[test]
fn numeric_user() {
    for spec in ["0", "+0", " 0", "00", "root"] {
        assert_eq!(
            result(run(&["-u", "--", spec])),
            ("0\n".into(), String::new(), 0),
            "{spec}"
        );
        assert_eq!(
            result(run(&["-un", spec])),
            ("root\n".into(), String::new(), 0),
            "{spec}"
        );
        assert_eq!(result(run(&["-ur", spec])).0, "0\n");
    }
    // 複数のユーザーとエラーの順序
    let out = Command::new(BIN)
        .args(["-u", "root", "fsh-no-such-user", "0"])
        .env("LC_ALL", "C")
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(out.stdout, b"0\n0\n");
    assert_eq!(out.stderr, b"id: 'fsh-no-such-user': no such user\n");
    assert_eq!(out.status.code(), Some(1));
}

/// `-z` の区切りと、複数のユーザーでの `-G` の記録の終わり (NUL 2 つ)。
#[cfg(unix)]
#[test]
fn zero() {
    assert_eq!(run(&["-uz", "root", "0"]).stdout, b"0\x000\x00");
    let out = run(&["-Gz", "root", "root"]).stdout;
    assert!(out.ends_with(b"\0\0") && out.starts_with(b"0\0"), "{out:?}");
    let half = out.len() / 2;
    assert_eq!(out[..half], out[half..]);
    let single = run(&["-Gz", "root"]).stdout;
    assert!(
        single.ends_with(b"\0") && !single.ends_with(b"\0\0"),
        "{single:?}"
    );
}

/// システムの `id` (GNU coreutils) と同じ出力になる。
#[cfg(target_os = "linux")]
#[test]
fn same_as_system_id() {
    let gnu = |args: &[&str]| {
        Command::new("id")
            .args(args)
            .env("LC_ALL", "C")
            .env_remove("POSIXLY_CORRECT")
            .output()
            .ok()
    };
    let is_gnu = gnu(&["--version"])
        .is_some_and(|o| String::from_utf8_lossy(&o.stdout).contains("GNU coreutils"));
    if !is_gnu {
        return;
    }
    let cases: [&[&str]; 13] = [
        &[],
        &["-u"],
        &["-un"],
        &["-ur"],
        &["-g"],
        &["-gn"],
        &["-gr"],
        &["-G"],
        &["-Gn"],
        &["-Gnz"],
        &["root"],
        &["-Gn", "root"],
        &["-a", "0", "root"],
    ];
    for args in cases {
        let want = gnu(args).unwrap();
        let got = run(args);
        assert_eq!(
            (got.stdout, got.status.code()),
            (want.stdout, want.status.code()),
            "{args:?}"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    for args in [&["--help"][..], &["-u"], &[]] {
        let full = std::fs::File::create("/dev/full").unwrap();
        let out = Command::new(BIN).args(args).stdout(full).output().unwrap();
        assert_eq!(
            result(out),
            (
                String::new(),
                "id: write error: No space left on device\n".into(),
                1
            ),
            "{args:?}"
        );
    }
    // エラーの表示の前の書き出しで失敗したら、理由を付けない (GNU の close_stdout)
    let full = std::fs::File::create("/dev/full").unwrap();
    let out = Command::new(BIN)
        .args(["-u", "root", "fsh-no-such-user"])
        .env("LC_ALL", "C")
        .stdout(full)
        .output()
        .unwrap();
    assert_eq!(
        result(out),
        (
            String::new(),
            "id: 'fsh-no-such-user': no such user\nid: write error\n".into(),
            1
        )
    );
}

#[cfg(windows)]
#[test]
fn current_user() {
    let (out, err, code) = result(run(&[]));
    assert_eq!((err.as_str(), code), ("", 0));
    assert!(out.starts_with("uid="), "{out:?}");
    let (out, _, code) = result(run(&["-un"]));
    assert_eq!(code, 0);
    let name = out.trim_end();
    // 実行中のユーザーの名前で引ける
    assert_eq!(result(run(&["-u", name])).2, 0);
}
