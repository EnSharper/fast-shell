//! `kill` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `kill` に合わせている。シグナルはテストが起動した子プロセス
//! (と、子だけを入れた新しいプロセスグループ) にだけ送る。

use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_kill");

fn run_env(args: &[&str], locale: &str, posixly_correct: bool) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args).env("LC_ALL", locale);
    if posixly_correct {
        cmd.env("POSIXLY_CORRECT", "1");
    } else {
        cmd.env_remove("POSIXLY_CORRECT");
    }
    cmd.output().unwrap()
}

/// (標準出力, 標準エラー, 終了コード)
fn run(args: &[&str]) -> (String, String, i32) {
    let out = run_env(args, "C", false);
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn usage_error(args: &[&str]) -> String {
    let (out, err, code) = run(args);
    assert_eq!((out.as_str(), code), ("", 1), "{args:?}");
    let try_line = "Try 'kill --help' for more information.\n";
    err.strip_suffix(try_line)
        .unwrap_or_else(|| panic!("{args:?}: {err}"))
        .to_owned()
}

#[test]
fn help_and_version() {
    let (out, err, code) = run(&["--he", "-a"]);
    assert!(out.starts_with("Usage: kill [-s SIGNAL | -SIGNAL] PID...\n"));
    assert_eq!((err.as_str(), code), ("", 0));
    assert_eq!(
        run(&["--v"]).0,
        format!("kill (fast-shell) {}\n", env!("CARGO_PKG_VERSION"))
    );
    // 先に現れたエラーが優先される
    assert_eq!(
        usage_error(&["-a", "--help"]),
        "kill: invalid option -- 'a'\n"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn list_all() {
    let (out, err, code) = run(&["-l"]);
    assert_eq!((err.as_str(), code), ("", 0));
    let names: Vec<&str> = out.lines().collect();
    assert_eq!(names.len(), 62);
    assert_eq!(&names[..4], ["HUP", "INT", "QUIT", "ILL"]);
    assert_eq!(names[28], "POLL");
    assert_eq!(&names[30..33], ["SYS", "RTMIN", "RTMIN+1"]);
    assert_eq!(&names[46..49], ["RTMIN+15", "RTMAX-14", "RTMAX-13"]);
    assert_eq!(names[61], "RTMAX");

    let (out, err, code) = run(&["--table"]);
    assert_eq!((err.as_str(), code), ("", 0));
    let rows: Vec<&str> = out.lines().collect();
    assert_eq!(rows.len(), 62);
    assert_eq!(rows[0], " 1 HUP      Hangup");
    assert_eq!(rows[8], " 9 KILL     Killed");
    assert_eq!(rows[32], "35 RTMIN+1  Real-time signal 1");
    assert_eq!(rows[61], "64 RTMAX    Real-time signal 30");
    assert_eq!(run(&["-L"]).0, out);
}

#[cfg(target_os = "linux")]
#[test]
fn list_operands() {
    // 番号は名前に、名前は番号にする。番号は $? の値として 0x7F (255 以上は 0xFF) で切り詰める
    let (out, err, code) = run(&[
        "-l", "9", "HUP", "sigint", "130", "256", "0", "EXIT", "FOO", "34", "rtmax-1", "32", "255",
    ]);
    assert_eq!(out, "KILL\n1\n2\nINT\nEXIT\nEXIT\n0\nRTMIN\n63\n");
    assert_eq!(
        err,
        "kill: 'FOO': invalid signal\nkill: '32': invalid signal\nkill: '255': invalid signal\n"
    );
    assert_eq!(code, 1);

    let (out, err, code) = run(&["-t", "9", "FOO", "RTMIN", "0"]);
    assert_eq!(
        out,
        " 9 KILL     Killed\n34 RTMIN    Real-time signal 0\n 0 EXIT     Unknown signal 0\n"
    );
    assert_eq!((err.as_str(), code), ("kill: 'FOO': invalid signal\n", 1));

    // オペランドの後ろの -l も解釈する。-l の後ろの -9 はオペランド
    assert_eq!(run(&["9", "-l"]).0, "KILL\n");
    assert_eq!(
        run(&["-l", "-9"]),
        (String::new(), "kill: '-9': invalid signal\n".to_owned(), 1)
    );
}

#[test]
fn usage_errors() {
    assert_eq!(usage_error(&[]), "kill: no process ID specified\n");
    // INT (2)・TERM (15) は全ターゲット (Windows の MSVC の表を含む) で同じ番号
    assert_eq!(usage_error(&["-15"]), "kill: no process ID specified\n");
    assert_eq!(usage_error(&["-s", "2"]), "kill: no process ID specified\n");
    assert_eq!(
        usage_error(&["-l", "-t"]),
        "kill: multiple -l or -t options specified\n"
    );
    assert_eq!(
        usage_error(&["-INT", "-l"]),
        "kill: cannot combine signal with -l or -t\n"
    );
    assert_eq!(
        usage_error(&["-2", "-s", "15", "2"]),
        "kill: '15': multiple signals specified\n"
    );
    assert_eq!(
        usage_error(&["-s", "FOO", "1"]),
        "kill: 'FOO': invalid signal\n"
    );
    assert_eq!(usage_error(&["-9x", "1"]), "kill: '9x': invalid signal\n");
    assert_eq!(usage_error(&["-l9"]), "kill: invalid option -- 9\n");
    assert_eq!(usage_error(&["-lHUP"]), "kill: invalid option -- H\n");
    assert_eq!(usage_error(&["-x"]), "kill: invalid option -- 'x'\n");
    assert_eq!(
        usage_error(&["-s"]),
        "kill: option requires an argument -- 's'\n"
    );
    assert_eq!(
        usage_error(&["--signal"]),
        "kill: option '--signal' requires an argument\n"
    );
    assert_eq!(
        usage_error(&["--list=1"]),
        "kill: option '--list' doesn't allow an argument\n"
    );
    assert_eq!(
        usage_error(&["--foo=1"]),
        "kill: unrecognized option '--foo=1'\n"
    );
    let out = run_env(&["-s", "x", "1"], "C.UTF-8", false);
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "kill: \u{2018}x\u{2019}: invalid signal\nTry 'kill --help' for more information.\n"
    );
}

#[test]
fn invalid_process_ids() {
    let (out, err, code) = run(&["abc", "", "1x", "2147483648", "0x10", "--", "-2147483649"]);
    assert_eq!((out.as_str(), code), ("", 1));
    assert_eq!(
        err,
        "kill: 'abc': invalid process id\n\
         kill: '': invalid process id\n\
         kill: '1x': invalid process id\n\
         kill: '2147483648': invalid process id\n\
         kill: '0x10': invalid process id\n\
         kill: '-2147483649': invalid process id\n"
    );
    // 2 つ目以降の引数の `-N` からは PID になり、それより前のオペランドは捨てられる (GNU と同じ)
    assert_eq!(
        run(&["abc", "-2147483649", "0x10"]),
        (
            String::new(),
            "kill: '-2147483649': invalid process id\nkill: '0x10': invalid process id\n"
                .to_owned(),
            1
        )
    );
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::{Child, ExitStatus};
    use std::time::{Duration, Instant};

    /// テストだけが使う子プロセス。終了時に必ず SIGKILL を送って回収する。
    struct Sleeper(Child);

    impl Sleeper {
        fn new(new_group: bool) -> Self {
            let mut cmd = Command::new("sleep");
            cmd.arg("1000");
            if new_group {
                cmd.process_group(0);
            }
            Sleeper(cmd.spawn().unwrap())
        }

        fn pid(&self) -> String {
            self.0.id().to_string()
        }

        /// 終了を最大 10 秒待つ。
        fn wait(&mut self) -> Option<ExitStatus> {
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(10) {
                if let Some(s) = self.0.try_wait().unwrap() {
                    return Some(s);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            None
        }
    }

    impl Drop for Sleeper {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn sends_signals() {
        for (args, sig) in [
            (&[][..], 15),
            (&["-9"][..], 9),
            (&["-HUP"][..], 1),
            (&["-s", "usr1"][..], libc::SIGUSR1),
            (&["--signal=SIGINT"][..], 2),
            (&["-n", "137"][..], 9),
        ] {
            let mut child = Sleeper::new(false);
            let pid = child.pid();
            let mut all = args.to_vec();
            all.push(&pid);
            assert_eq!(run(&all), (String::new(), String::new(), 0), "{args:?}");
            assert_eq!(child.wait().and_then(|s| s.signal()), Some(sig), "{args:?}");
        }
        // オプションがオペランドの後ろにあってもよい
        let mut a = Sleeper::new(false);
        let mut b = Sleeper::new(false);
        assert_eq!(run(&[&a.pid(), "-s", "2", &b.pid()]).2, 0);
        assert_eq!(a.wait().and_then(|s| s.signal()), Some(2));
        assert_eq!(b.wait().and_then(|s| s.signal()), Some(2));
    }

    #[test]
    fn signal_zero_checks_existence() {
        let mut child = Sleeper::new(false);
        let pid = child.pid();
        assert_eq!(run(&["-0", &pid]), (String::new(), String::new(), 0));
        assert_eq!(run(&["-s", "EXIT", &pid]).2, 0);
        assert!(child.0.try_wait().unwrap().is_none());
        // pid_max (最大 2^22) を超える PID のプロセスは無い
        let (out, err, code) = run(&["-0", &pid, "99999999", " +99999999"]);
        assert_eq!((out.as_str(), code), ("", 1));
        assert_eq!(
            err,
            "kill: '99999999': No such process\nkill: ' +99999999': No such process\n"
        );
    }

    /// `-N` が 2 つ目以降の引数にあれば負の PID (プロセスグループ)。テスト用に作ったグループにだけ送る。
    #[test]
    fn negative_pid_is_process_group() {
        let mut group = Sleeper::new(true);
        let mut other = Sleeper::new(false);
        let pgid = format!("-{}", group.pid());
        assert_eq!(run(&["-s", "KILL", &pgid]).2, 0);
        assert_eq!(group.wait().and_then(|s| s.signal()), Some(9));

        // GNU と同じく、-N より前のオペランドは捨てられる (並べ替えの途中で解析を終えるため)
        let mut group = Sleeper::new(true);
        let pgid = format!("-{}", group.pid());
        assert_eq!(run(&[&other.pid(), &pgid]).2, 0);
        assert_eq!(group.wait().and_then(|s| s.signal()), Some(15));
        assert!(other.0.try_wait().unwrap().is_none());

        // POSIXLY_CORRECT では最初のオペランドで解析を終えるので、どちらにも送る
        let mut group = Sleeper::new(true);
        let pgid = format!("-{}", group.pid());
        let out = run_env(&[&other.pid(), &pgid], "C", true);
        assert_eq!(out.status.code(), Some(0));
        assert_eq!(group.wait().and_then(|s| s.signal()), Some(15));
        assert_eq!(other.wait().and_then(|s| s.signal()), Some(15));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn write_errors() {
        let out = Command::new(BIN)
            .arg("-l")
            .stdout(std::fs::File::create("/dev/full").unwrap())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(
            String::from_utf8(out.stderr).unwrap(),
            "kill: write error: No space left on device\n"
        );
    }
}
