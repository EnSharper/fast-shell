//! `who` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `who` の出力に合わせている。システムの utmp は環境によって
//! 違うため、glibc の utmp 形式のファイルをテストの中で作って `who FILE` で読む (Linux だけ)。
//! 端末の行は存在しない名前にして、アイドル時間 (`?`) と mesg の状態 (`?`) を固定する。

mod common;

use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_who");

const TRY_HELP: &str = "Try 'who --help' for more information.\n";

fn run_env(args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .env_remove("LANG")
        .env_remove("LC_TIME")
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", "C")
        .env("TZ", "UTC0");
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

#[cfg(not(target_vendor = "apple"))]
fn ok(stdout: &str) -> (String, String, i32) {
    (stdout.to_owned(), String::new(), 0)
}

#[test]
fn usage_errors() {
    let cases: [(&[&str], &str); 5] = [
        (&["-x"], "invalid option -- 'x'"),
        (&["--foo"], "unrecognized option '--foo'"),
        (
            &["--l"],
            "option '--l' is ambiguous; possibilities: '--login' '--lookup'",
        ),
        (&["--boot=1"], "option '--boot' doesn't allow an argument"),
        (&["a", "b", "c"], "extra operand 'c'"),
    ];
    for (args, msg) in cases {
        assert_eq!(
            result(run_env(args, &[])),
            (String::new(), format!("who: {msg}\n{TRY_HELP}"), 1),
            "{args:?}"
        );
    }
    // UTF-8 のロケールでは ‘…’ で引用する
    assert_eq!(
        result(run_env(
            &["-q", "a", "b", "c", "d"],
            &[("LC_ALL", "C.UTF-8")]
        )),
        (
            String::new(),
            format!("who: extra operand \u{2018}c\u{2019}\n{TRY_HELP}"),
            1
        )
    );
}

#[test]
fn help_and_version() {
    let help = fsh_testutil::assert_help(
        BIN,
        &["--help", "-x"],
        "Usage: who [OPTION]... [ FILE | ARG1 ARG2 ]\n",
    );
    assert!(
        help.contains("  -T, -w, --mesg    add user's message status as +, - or ?\n"),
        "{help}"
    );
    fsh_testutil::assert_version(BIN, &["--vers"], "who");
}

// macOS の utmpxname は `x` で終わらない名前を受け付けず、既定の utmpx を読む (gnulib と同じ)
#[cfg(not(target_vendor = "apple"))]
#[test]
fn unreadable_files_are_empty() {
    // glibc の getutxent と同じく、開けない・読めないファイルは 0 件 (エラーにしない)
    let missing = std::env::temp_dir().join(format!("fsh-who-missing-{}", std::process::id()));
    let dir = env!("CARGO_MANIFEST_DIR");
    for f in [missing.to_str().unwrap(), dir] {
        assert_eq!(result(run_env(&[f], &[])), ok(""), "{f}");
        assert_eq!(result(run_env(&["-q", f], &[])), ok("\n# users=0\n"), "{f}");
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use crate::common::{sample, temp_file, utmp_bytes};

    fn who(file: &std::path::Path, opts: &[&str], envs: &[(&str, &str)]) -> (String, String, i32) {
        let mut args = opts.to_vec();
        args.push(file.to_str().unwrap());
        result(run_env(&args, envs))
    }

    /// 32 ビットの glibc の GNU と同じく、2038 年より後の時刻 (符号ビットが立つ) を扱う。
    #[cfg(all(target_env = "gnu", target_pointer_width = "32"))]
    #[test]
    fn times_after_2038() {
        // 2040-01-01 00:00:00 UTC
        let mut recs = sample();
        for r in &mut recs {
            r.sec = 2_208_988_800_u32 as i32;
        }
        let f = temp_file("after-2038", &utmp_bytes(&recs));
        assert_eq!(
            who(&f, &["-b"], &[]),
            ok("         system boot  Jan  1 00:00\n")
        );
        let (out, err, code) = who(&f, &["-a"], &[]);
        assert_eq!((err.as_str(), code), ("", 0));
        for line in out.lines() {
            assert!(line.contains(" Jan  1 00:00"), "{line}");
        }
        std::fs::remove_file(f).unwrap();
    }

    #[test]
    fn formats() {
        let f = temp_file("formats", &utmp_bytes(&sample()));
        let cases: [(&[&str], &str); 13] = [
            (
                &[],
                "\
alice    nosuch/pts0  Nov 14 23:13 (example.invalid:0)
bob      nosuch/pts1  Nov 15 00:13
amy      nosuch/pts3  Dec 14 22:13
",
            ),
            (
                &["-a"],
                "           system boot  Nov 14 22:13
           run-level 5  Nov 14 22:14                   last=S
           clock change Nov 14 22:15
                        Nov 14 22:16               101 id=si
LOGIN      tty1         Nov 14 22:17               201 id=tty1
alice    ? nosuch/pts0  Nov 14 23:13   ?           301 (example.invalid:0)
bob      ? nosuch/pts1  Nov 15 00:13   ?           302
           pts/3        Nov 15 22:13               303 id=ts/3  term=1 exit=2
amy      ? nosuch/pts3  Dec 14 22:13   ?           305
",
            ),
            (&["-q"], "alice bob amy\n# users=3\n"),
            (
                &["-sH"],
                "\
NAME     LINE         TIME         COMMENT
alice    nosuch/pts0  Nov 14 23:13 (example.invalid:0)
bob      nosuch/pts1  Nov 15 00:13
amy      nosuch/pts3  Dec 14 22:13
",
            ),
            (&["-b"], "         system boot  Nov 14 22:13\n"),
            (
                &["-r"],
                "         run-level 5  Nov 14 22:14                   last=S\n",
            ),
            (
                &["-d"],
                "         pts/3        Nov 15 22:13               303 id=ts/3  term=1 exit=2\n",
            ),
            (
                &["-l"],
                "LOGIN    tty1         Nov 14 22:17               201 id=tty1\n",
            ),
            (
                &["-p"],
                "                      Nov 14 22:16        101 id=si\n",
            ),
            (&["-t"], "         clock change Nov 14 22:15\n"),
            (
                &["-T"],
                "\
alice    ? nosuch/pts0  Nov 14 23:13 (example.invalid:0)
bob      ? nosuch/pts1  Nov 15 00:13
amy      ? nosuch/pts3  Dec 14 22:13
",
            ),
            (
                &["-u"],
                "\
alice    nosuch/pts0  Nov 14 23:13   ?           301 (example.invalid:0)
bob      nosuch/pts1  Nov 15 00:13   ?           302
amy      nosuch/pts3  Dec 14 22:13   ?           305
",
            ),
            // 標準入力が端末でなければ何も表示しない
            (&["-m"], ""),
        ];
        for (opts, expected) in cases {
            assert_eq!(who(&f, opts, &[]), ok(expected), "{opts:?}");
        }
        std::fs::remove_file(f).unwrap();
    }

    #[test]
    fn locale_and_time_zone() {
        let f = temp_file("locale", &utmp_bytes(&sample()));
        assert_eq!(
            who(&f, &["-aH"], &[("LC_ALL", "C.UTF-8")]),
            ok("\
NAME       LINE         TIME             IDLE          PID COMMENT  EXIT
           system boot  2023-11-14 22:13
           run-level 5  2023-11-14 22:14                   last=S
           clock change 2023-11-14 22:15
                        2023-11-14 22:16               101 id=si
LOGIN      tty1         2023-11-14 22:17               201 id=tty1
alice    ? nosuch/pts0  2023-11-14 23:13   ?           301 (example.invalid:0)
bob      ? nosuch/pts1  2023-11-15 00:13   ?           302
           pts/3        2023-11-15 22:13               303 id=ts/3  term=1 exit=2
amy      ? nosuch/pts3  2023-12-14 22:13   ?           305
")
        );
        assert_eq!(
            who(&f, &[], &[("TZ", "JST-9")]),
            ok("\
alice    nosuch/pts0  Nov 15 08:13 (example.invalid:0)
bob      nosuch/pts1  Nov 15 09:13
amy      nosuch/pts3  Dec 15 07:13
")
        );
        std::fs::remove_file(f).unwrap();
    }

    #[test]
    fn truncated_record_is_ignored() {
        let mut data = utmp_bytes(&sample());
        let size = data.len() / sample().len();
        data.truncate(size * 6 + 10);
        let f = temp_file("partial", &data);
        assert_eq!(
            who(&f, &[], &[]),
            ok("alice    nosuch/pts0  Nov 14 23:13 (example.invalid:0)\n")
        );
        std::fs::remove_file(f).unwrap();
    }
}

/// 大きなファイルの記録をすべてメモリに読まない (GNU と同じく、残す記録だけを保持する)。
#[cfg(target_os = "linux")]
#[test]
fn large_file() {
    let path = std::env::temp_dir().join(format!("fsh-who-large-{}", std::process::id()));
    std::fs::File::create(&path)
        .unwrap()
        .set_len(200 << 20)
        .unwrap();
    // アドレス空間を 64 MiB までに制限する
    let run = |arg: &str| {
        Command::new("sh")
            .args(["-c", "ulimit -v 65536; exec \"$0\" \"$@\"", BIN, arg])
            .arg(&path)
            .env("LC_ALL", "C")
            .output()
            .unwrap()
    };
    let q = run("-q");
    // 記録をすべて残す指定では足りなくなる (GNU の xalloc_die)
    let a = run("-a");
    std::fs::remove_file(&path).unwrap();
    assert_eq!(result(q), ok("\n# users=0\n"));
    assert_eq!(
        result(a),
        (String::new(), "who: memory exhausted\n".to_owned(), 1)
    );
}
