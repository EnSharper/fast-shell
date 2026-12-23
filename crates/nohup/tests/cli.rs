//! `nohup` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `nohup` の出力に合わせている。`cargo test` から起動する
//! 子プロセスの標準入出力は端末ではないので、端末の場合は (Linux で) 擬似端末を作って確かめる。

use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_nohup");

fn run_env(args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .env("LC_ALL", "C")
        .env_remove("POSIXLY_CORRECT");
    // PATH に読めないディレクトリ (root 以外で実行したときの /root/... 等) があると、見つからない
    // コマンドが EACCES (126) になるため、標準的なディレクトリだけにする
    #[cfg(unix)]
    cmd.env("PATH", "/usr/bin:/bin");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().unwrap()
}

/// (標準出力, 標準エラー, 終了コード)
fn result_env(args: &[&str], envs: &[(&str, &str)]) -> (String, String, i32) {
    let out = run_env(args, envs);
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn result(args: &[&str]) -> (String, String, i32) {
    result_env(args, &[])
}

const TRY: &str = "Try 'nohup --help' for more information.\n";

fn usage(msg: &str, code: i32) -> (String, String, i32) {
    (String::new(), format!("nohup: {msg}\n{TRY}"), code)
}

#[test]
fn help_and_version() {
    let help = fsh_testutil::assert_help(
        BIN,
        &["--help", "--foo"],
        "Usage: nohup COMMAND [ARG]...\n  or:  nohup OPTION\n\
         Run COMMAND, ignoring hangup signals.\n",
    );
    assert!(
        help.contains("To save output to FILE, use 'nohup COMMAND > FILE'.\n"),
        "{help}"
    );
    assert!(
        help.contains("  125  if the nohup command itself fails\n"),
        "{help}"
    );
    fsh_testutil::assert_version(BIN, &["--v"], "nohup");
}

#[test]
fn usage_errors() {
    assert_eq!(result(&[]), usage("missing operand", 125));
    assert_eq!(result(&["--"]), usage("missing operand", 125));
    assert_eq!(result(&["-n", "ls"]), usage("invalid option -- 'n'", 125));
    assert_eq!(
        result(&["--foo", "--help"]),
        usage("unrecognized option '--foo'", 125)
    );
    assert_eq!(
        result(&["--help=x"]),
        usage("option '--help' doesn't allow an argument", 125)
    );
    // POSIXLY_CORRECT なら nohup 自体のエラーは 127
    let posix = [("POSIXLY_CORRECT", "1")];
    assert_eq!(result_env(&[], &posix), usage("missing operand", 127));
    assert_eq!(
        result_env(&["-x"], &posix),
        usage("invalid option -- 'x'", 127)
    );
}

#[cfg(unix)]
#[test]
fn run_command() {
    // 端末が無ければ何も付け替えない
    assert_eq!(
        result(&["sh", "-c", "echo out; echo err >&2; exit 3"]),
        ("out\n".into(), "err\n".into(), 3)
    );
    // オプションの後ろはコマンドの引数 (最初のオペランド以降は解釈しない)
    assert_eq!(
        result(&["--", "sh", "-c", "echo $1", "x", "--help"]),
        ("--help\n".into(), String::new(), 0)
    );
    // SIGHUP を無視する
    assert_eq!(
        result(&["sh", "-c", "kill -HUP $$; echo alive"]),
        ("alive\n".into(), String::new(), 0)
    );
    assert_eq!(
        result(&["nosuch-command-fsh"]),
        (
            String::new(),
            "nohup: failed to run command 'nosuch-command-fsh': No such file or directory\n".into(),
            127
        )
    );
    assert_eq!(
        result(&["/"]),
        (
            String::new(),
            "nohup: failed to run command '/': Permission denied\n".into(),
            126
        )
    );
    assert_eq!(
        result_env(&["a b"], &[("LC_ALL", "C.UTF-8")]),
        (
            String::new(),
            "nohup: failed to run command 'a b': No such file or directory\n".into(),
            127
        )
    );
}

#[cfg(windows)]
#[test]
fn windows_commands() {
    // 標準入出力はコンソールではないので付け替えない
    assert_eq!(
        result(&["cmd", "/c", "echo x"]),
        ("x\r\n".into(), String::new(), 0)
    );
    assert_eq!(result(&["cmd", "/c", "exit 3"]).2, 3);
    let (out, err, code) = result(&["nosuch-command-fsh"]);
    assert_eq!((out.as_str(), code), ("", 127));
    assert!(
        err.starts_with("nohup: failed to run command 'nosuch-command-fsh': "),
        "{err}"
    );
}

#[cfg(target_os = "linux")]
mod tty {
    //! 擬似端末を標準入出力にして起動する。

    use std::fs::File;
    use std::io::Read;
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    use super::BIN;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fsh-nohup-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// 擬似端末の (主側, 従側)。
    fn openpty() -> (File, OwnedFd) {
        let (mut master, mut slave) = (0, 0);
        // SAFETY: 出力先の 2 つの int を渡し、名前・端末設定・大きさは渡さない (NULL)。
        let r = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        assert_eq!(r, 0);
        // SAFETY: openpty が開いた fd で、他の誰も所有していない。
        unsafe { (File::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) }
    }

    /// 端末に書かれた内容を、従側が閉じられるまで読む (改行は端末の `\r\n` を `\n` に戻す)。
    fn read_all(mut master: File) -> String {
        let mut buf = Vec::new();
        // 従側が閉じると EIO で終わる
        let _ = master.read_to_end(&mut buf);
        String::from_utf8(buf).unwrap().replace("\r\n", "\n")
    }

    struct Run {
        tty: String,
        stdout: String,
        code: i32,
    }

    /// `dir` で `script` を実行する。標準入力・標準エラーは端末、標準出力は端末 (`stdout_tty`) か
    /// パイプ。
    fn run(dir: &Path, script: &str, stdout_tty: bool, home: Option<&Path>) -> Run {
        let (master, slave) = openpty();
        let mut cmd = Command::new(BIN);
        cmd.args(["sh", "-c", script])
            .current_dir(dir)
            .env("LC_ALL", "C")
            .env("PATH", "/usr/bin:/bin")
            .env_remove("POSIXLY_CORRECT")
            .stdin(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::from(slave.try_clone().unwrap()));
        match home {
            Some(h) => cmd.env("HOME", h),
            None => cmd.env_remove("HOME"),
        };
        if stdout_tty {
            cmd.stdout(Stdio::from(slave.try_clone().unwrap()));
        } else {
            cmd.stdout(Stdio::piped());
        }
        let mut child = cmd.spawn().unwrap();
        drop(cmd);
        drop(slave);
        let mut stdout = String::new();
        if let Some(mut out) = child.stdout.take() {
            out.read_to_string(&mut stdout).unwrap();
        }
        let code = child.wait().unwrap().code().unwrap();
        Run {
            tty: read_all(master),
            stdout,
            code,
        }
    }

    /// 標準出力と標準エラーに書き、標準入力の開き方 (`/proc/PID/fdinfo` の flags) を出力する。
    ///
    /// システムの `cat` 等の外部コマンド (GNU か uutils かで文面・挙動が変わる) に頼らず、シェルの
    /// 組み込みだけで調べる。fd 0 を付け替える `< FILE` は読む間 fd 0 を変えるので、fd 0 の複製
    /// (同じ開き方を共有する) の fdinfo を読む。
    const SCRIPT: &str = "echo out; echo err >&2; exec 4<&0; \
        while read k v; do [ \"$k\" = flags: ] && echo \"flags=$v\"; done < /proc/$$/fdinfo/4; \
        echo end";

    /// [`SCRIPT`] の出力を確かめる。標準入力は書き込み専用 (`O_WRONLY`) で開いた `/dev/null`。
    fn check_script_output(out: &str) {
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 4, "{out}");
        assert_eq!(
            (lines[0], lines[1], lines[3]),
            ("out", "err", "end"),
            "{out}"
        );
        let flags = lines[2].strip_prefix("flags=").expect(out);
        let flags = u32::from_str_radix(flags, 8).unwrap();
        assert_eq!(flags & 3, 1, "O_WRONLY でない: {out}");
    }

    #[test]
    fn all_terminals() {
        let dir = temp_dir("all");
        let r = run(&dir, SCRIPT, true, None);
        assert_eq!(
            r.tty,
            "nohup: ignoring input and appending output to 'nohup.out'\n"
        );
        assert_eq!(r.code, 0);
        let file = dir.join("nohup.out");
        check_script_output(&std::fs::read_to_string(&file).unwrap());
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // 既存のファイルには追記し、モードは変えない
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        run(&dir, "echo again", true, None);
        assert!(std::fs::read_to_string(&file)
            .unwrap()
            .ends_with("end\nagain\n"));
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o644
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn stdout_not_terminal() {
        let dir = temp_dir("pipe");
        let r = run(&dir, SCRIPT, false, None);
        assert_eq!(
            r.tty,
            "nohup: ignoring input and redirecting stderr to stdout\n"
        );
        check_script_output(&r.stdout);
        assert!(!dir.join("nohup.out").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn home_fallback() {
        // root はディレクトリの権限に関わらず書けるので、カレントに nohup.out という名前の
        // ディレクトリを置いて開けなくする
        let dir = temp_dir("home");
        let cwd = dir.join("cwd");
        std::fs::create_dir_all(cwd.join("nohup.out")).unwrap();
        let home = dir.join("h o");
        std::fs::create_dir_all(&home).unwrap();
        let mut home_slash = home.clone().into_os_string();
        home_slash.push("//");
        let r = run(&cwd, "echo out", true, Some(Path::new(&home_slash)));
        assert_eq!(
            r.tty,
            format!(
                "nohup: ignoring input and appending output to '{}/nohup.out'\n",
                home.display()
            )
        );
        assert_eq!(
            std::fs::read_to_string(home.join("nohup.out")).unwrap(),
            "out\n"
        );
        // HOME が無ければ失敗する
        let r = run(&cwd, "echo out", true, None);
        assert_eq!(r.tty, "nohup: failed to open 'nohup.out': Is a directory\n");
        assert_eq!(r.code, 125);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 2 GiB 以上の nohup.out にも追記する (32bit の glibc の LFS でない `open` は `EOVERFLOW` に
    /// なり、`$HOME/nohup.out` に書いてしまう)。
    #[test]
    fn large_nohup_out() {
        use std::os::unix::fs::FileExt;

        const SIZE: u64 = 3 << 30;
        let dir = temp_dir("large");
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let file = File::create_new(dir.join("nohup.out")).unwrap();
        file.set_len(SIZE).unwrap();
        let r = run(&dir, "echo out", true, Some(&home));
        assert_eq!(
            r.tty,
            "nohup: ignoring input and appending output to 'nohup.out'\n"
        );
        assert_eq!(r.code, 0);
        assert!(!home.join("nohup.out").exists());
        assert_eq!(file.metadata().unwrap().len(), SIZE + 4);
        let mut tail = [0; 4];
        File::open(dir.join("nohup.out"))
            .unwrap()
            .read_exact_at(&mut tail, SIZE)
            .unwrap();
        assert_eq!(&tail, b"out\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn exec_failure_goes_to_original_stderr() {
        let dir = temp_dir("fail");
        let (master, slave) = openpty();
        let status = Command::new(BIN)
            .arg("nosuch-command-fsh")
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::null())
            .stdout(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::from(slave))
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(127));
        assert_eq!(
            read_all(master),
            "nohup: appending output to 'nohup.out'\n\
             nohup: failed to run command 'nosuch-command-fsh': No such file or directory\n"
        );
        assert_eq!(std::fs::read(dir.join("nohup.out")).unwrap(), b"");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn stdout_closed_stderr_terminal() {
        // 標準出力が閉じていて標準エラーが端末なら、標準エラーだけを nohup.out に向け、
        // 標準出力は閉じたまま渡す
        let dir = temp_dir("closed");
        let (master, slave) = openpty();
        let mut cmd = Command::new("sh");
        cmd.args([
            "-c",
            "exec \"$0\" sh -c 'echo err >&2; echo out; echo st=$? >&2' >&-",
            BIN,
        ])
        .current_dir(&dir)
        .env("LC_ALL", "C")
        .env("PATH", "/usr/bin:/bin")
        .env_remove("POSIXLY_CORRECT")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(slave));
        let status = cmd.status().unwrap();
        drop(cmd);
        assert_eq!(status.code(), Some(0));
        assert_eq!(
            read_all(master),
            "nohup: appending output to 'nohup.out'\nnohup: redirecting stderr to stdout\n"
        );
        let content = std::fs::read_to_string(dir.join("nohup.out")).unwrap();
        assert!(content.starts_with("err\n"), "{content}");
        // 子の標準出力は閉じている (書き込みに失敗する)
        assert!(
            content.ends_with("st=1\n") || content.ends_with("st=2\n"),
            "{content}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn stderr_write_failure() {
        // メッセージを標準エラーに書けなければ、コマンドを実行せずに 125
        let dir = temp_dir("full");
        let (master, slave) = openpty();
        let status = Command::new(BIN)
            .args(["sh", "-c", "echo ran"])
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .env("PATH", "/usr/bin:/bin")
            .env_remove("POSIXLY_CORRECT")
            .stdin(Stdio::null())
            .stdout(Stdio::from(slave))
            .stderr(fsh_testutil::dev_full())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(125));
        assert_eq!(read_all(master), "");
        assert_eq!(std::fs::read(dir.join("nohup.out")).unwrap(), b"");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn open_failure_posixly_correct() {
        let dir = temp_dir("posix");
        std::fs::create_dir(dir.join("nohup.out")).unwrap();
        let (master, slave) = openpty();
        let status = Command::new(BIN)
            .args(["sh", "-c", "echo ran"])
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .env("PATH", "/usr/bin:/bin")
            .env("POSIXLY_CORRECT", "1")
            .env_remove("HOME")
            .stdin(Stdio::null())
            .stdout(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::from(slave))
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(127));
        assert_eq!(
            read_all(master),
            "nohup: failed to open 'nohup.out': Is a directory\n"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
