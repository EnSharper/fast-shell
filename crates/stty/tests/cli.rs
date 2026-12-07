//! `stty` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `stty` の出力に合わせている。端末の設定を変える試験は、
//! 試験ごとに作った擬似端末に対してだけ行う (Linux のみ)。

use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_stty");

/// 標準入力を空 (端末でない) にして実行する。
fn run(args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .env("LC_ALL", "C")
        .env_remove("POSIXLY_CORRECT")
        .env_remove("COLUMNS")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

/// (標準出力, 標準エラー, 終了コード)
fn result(out: Output) -> (String, String, i32) {
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn err(msg: &str) -> (String, String, i32) {
    (String::new(), format!("stty: {msg}\n"), 1)
}

/// 端末でないもの (`/dev/null`) に tcgetattr したときのエラーの文言。GNU と同じく OS の errno の
/// 文言をそのまま出すので、プラットフォームによって変わる (macOS は ENODEV)。Windows は ENOTTY の
/// glibc の文言に固定している。
fn not_a_tty_message() -> String {
    #[cfg(target_vendor = "apple")]
    {
        fsh_common::io_error_message(&std::io::Error::from_raw_os_error(libc::ENODEV))
    }
    #[cfg(not(target_vendor = "apple"))]
    {
        "Inappropriate ioctl for device".into()
    }
}

fn usage_err(msg: &str) -> (String, String, i32) {
    (
        String::new(),
        format!("stty: {msg}\nTry 'stty --help' for more information.\n"),
        1,
    )
}

#[test]
fn not_a_terminal() {
    let notty = format!("'standard input': {}", not_a_tty_message());
    for args in [
        &[][..],
        &["-a"],
        &["-g"],
        &["raw"],
        &["size"],
        &["rows", "x"],
    ] {
        assert_eq!(result(run(args)), err(&notty), "{args:?}");
    }
}

#[test]
fn invalid_arguments_are_checked_first() {
    assert_eq!(result(run(&["foo"])), usage_err("invalid argument 'foo'"));
    assert_eq!(result(run(&["-ek"])), usage_err("invalid argument '-ek'"));
    assert_eq!(
        result(run(&["--foo"])),
        usage_err("invalid argument '--foo'")
    );
    assert_eq!(result(run(&["-F"])), usage_err("invalid argument '-F'"));
    assert_eq!(
        result(run(&["raw", "--"])),
        usage_err("invalid argument '--'")
    );
    assert_eq!(
        result(run(&["intr"])),
        usage_err("missing argument to 'intr'")
    );
    assert_eq!(
        result(run(&["intr", "-F", "x"])),
        usage_err("missing argument to 'intr'")
    );
    assert_eq!(
        result(run(&["ispeed", "1"])),
        usage_err("invalid ispeed '1'")
    );
    assert_eq!(
        result(run(&["min", "256"])),
        err("invalid integer argument: '256': Numerical result out of range")
    );
    assert_eq!(
        result(run(&["intr", "ab"])),
        err("invalid integer argument: 'ab'")
    );
    // 入力と出力に別の速度を設定できる環境 (macOS・glibc 2.42 以降) では検査を通り、
    // 端末でないエラーになる
    let expected = if separate_speeds() {
        err(&format!("'standard input': {}", not_a_tty_message()))
    } else {
        err("asymmetric input (9600), output (4800) speeds not supported")
    };
    assert_eq!(result(run(&["ispeed", "9600", "ospeed", "4800"])), expected);
}

/// 入力と出力に別の速度を設定できるか (macOS と glibc 2.42 以降。Windows は glibc 2.39 を模倣する)。
fn separate_speeds() -> bool {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: gnu_get_libc_version は静的な NUL 終端の文字列を返す。
        let v = unsafe { std::ffi::CStr::from_ptr(libc::gnu_get_libc_version()) };
        let mut parts = v
            .to_str()
            .unwrap()
            .split('.')
            .map(|p| p.parse::<u32>().unwrap_or(0));
        let version = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
        version >= (2, 42)
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        cfg!(target_vendor = "apple")
    }
}

#[test]
fn option_errors() {
    assert_eq!(
        result(run(&["-a", "-g"])),
        err("the options for verbose and stty-readable output styles are\nmutually exclusive")
    );
    assert_eq!(
        result(run(&["-all"])),
        err("when specifying an output style, modes may not be set")
    );
    assert_eq!(
        result(run(&["intr", "-g"])),
        err("when specifying an output style, modes may not be set")
    );
    assert_eq!(
        result(run(&["-F", "a", "--file=b"])),
        err("only one device may be specified")
    );
    // `--` の後ろは無視して表示になる
    let notty = format!("'standard input': {}", not_a_tty_message());
    assert_eq!(result(run(&["--", "foo"])), err(&notty));
    assert_eq!(result(run(&["-drain"])), err(&notty));
}

#[cfg(unix)]
#[test]
fn device_errors() {
    let missing = format!("{}/stty-missing/x", env!("CARGO_TARGET_TMPDIR"));
    assert_eq!(
        result(run(&["-F", &missing])),
        err(&format!("{missing}: No such file or directory"))
    );
    assert_eq!(
        result(run(&["-F", "/dev/null", "-g"])),
        err(&format!("/dev/null: {}", not_a_tty_message()))
    );
}

#[test]
fn locale_quotes() {
    let out = Command::new(BIN)
        .arg("foo")
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(
        result(out),
        usage_err("invalid argument \u{2018}foo\u{2019}")
    );
}

#[test]
fn help_and_version() {
    let (out, _, code) = result(run(&["raw", "--help"]));
    assert!(out.starts_with("Usage: stty [-F DEVICE | --file=DEVICE] [SETTING]...\n"));
    assert_eq!(code, 0);
    let (out, _, code) = result(run(&["--vers"]));
    assert!(out.starts_with("stty (fast-shell) "));
    assert_eq!(code, 0);
}

/// 擬似端末を使う試験 (Linux のみ)。
#[cfg(target_os = "linux")]
mod pty {
    use std::ffi::CStr;
    use std::fs::{File, OpenOptions};

    use super::*;

    /// 試験ごとに作る擬似端末。drop で閉じる。
    struct Pty {
        master: libc::c_int,
        path: String,
    }

    impl Pty {
        /// 擬似端末を作れない環境 (`/dev/ptmx` の無いサンドボックス等) では `None`。
        fn open() -> Option<Pty> {
            // SAFETY: posix_openpt は新しい fd を返すだけ。
            let master = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY) };
            if master < 0 {
                return None;
            }
            let mut name = [0 as libc::c_char; 128];
            // SAFETY: master は開いた擬似端末の親側で、name は name.len() バイトの書き込み可能な領域。
            let ok = unsafe {
                libc::grantpt(master) == 0
                    && libc::unlockpt(master) == 0
                    && libc::ptsname_r(master, name.as_mut_ptr(), name.len()) == 0
            };
            // SAFETY: ptsname_r が成功していれば name は NUL で終わる。
            let path = ok.then(|| unsafe { CStr::from_ptr(name.as_ptr()) });
            let pty = Pty {
                master,
                path: path?.to_str().ok()?.to_owned(),
            };
            pty.slave().ok()?;
            Some(pty)
        }

        fn slave(&self) -> std::io::Result<File> {
            OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(libc::O_NOCTTY)
                .open(&self.path)
        }

        /// 子側を標準入力にして実行する。
        fn run(&self, args: &[&str], columns: Option<&str>) -> (String, String, i32) {
            let mut cmd = Command::new(BIN);
            cmd.args(args)
                .env("LC_ALL", "C")
                .env_remove("COLUMNS")
                .stdin(self.slave().unwrap());
            if let Some(c) = columns {
                cmd.env("COLUMNS", c);
            }
            result(cmd.output().unwrap())
        }

        /// `-F` で指定して実行する。
        fn run_f(&self, args: &[&str]) -> (String, String, i32) {
            let mut all = vec!["-F", self.path.as_str()];
            all.extend_from_slice(args);
            result(run(&all))
        }

        /// `-g` の出力そのもの。
        fn save_raw(&self) -> String {
            self.run(&["-g"], None).0
        }

        /// `-g` の出力から c_cflag の `CIBAUD` (入力速度) を除いたもの。glibc 2.42 以降の
        /// tcgetattr は入力速度をここにも入れるため、glibc の版によらずに比べられるようにする。
        fn save(&self) -> String {
            const CIBAUD: u32 = 0o2003600000;
            let raw = self.save_raw();
            let mut fields: Vec<String> = raw.trim_end().split(':').map(str::to_owned).collect();
            let cflag = u32::from_str_radix(&fields[2], 16).unwrap();
            fields[2] = format!("{:x}", cflag & !CIBAUD);
            fields.join(":") + "\n"
        }
    }

    impl Drop for Pty {
        fn drop(&mut self) {
            // SAFETY: master はこの試験が開いた fd。
            unsafe { libc::close(self.master) };
        }
    }

    use std::os::unix::fs::OpenOptionsExt;

    const DEFAULT_SAVE: &str =
        "500:5:bf:8a3b:3:1c:7f:15:4:0:1:0:11:13:1a:0:12:f:17:16:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0\n";

    fn ok(out: &str) -> (String, String, i32) {
        (out.into(), String::new(), 0)
    }

    #[test]
    fn display() {
        let Some(pty) = Pty::open() else { return };
        // 擬似端末の初期設定 (カーネルの既定値)
        assert_eq!(pty.save(), DEFAULT_SAVE);
        assert_eq!(
            pty.run(&[], None),
            ok("speed 38400 baud; line = 0;\n-brkint -imaxbel\n")
        );
        assert_eq!(
            pty.run(&["-a"], Some("60")),
            ok("\
speed 38400 baud; rows 0; columns 0; line = 0;
intr = ^C; quit = ^\\; erase = ^?; kill = ^U; eof = ^D;
eol = <undef>; eol2 = <undef>; swtch = <undef>; start = ^Q;
stop = ^S; susp = ^Z; rprnt = ^R; werase = ^W; lnext = ^V;
discard = ^O; min = 1; time = 0;
-parenb -parodd -cmspar cs8 -hupcl -cstopb cread -clocal
-crtscts
-ignbrk -brkint -ignpar -parmrk -inpck -istrip -inlcr -igncr
icrnl ixon -ixoff -iuclc -ixany -imaxbel -iutf8
opost -olcuc -ocrnl onlcr -onocr -onlret -ofill -ofdel nl0
cr0 tab0 bs0 vt0 ff0
isig icanon iexten echo echoe echok -echonl -noflsh -xcase
-tostop -echoprt echoctl echoke -flusho -extproc
")
        );
    }

    #[test]
    fn settings() {
        let Some(pty) = Pty::open() else { return };
        let initial = pty.save_raw();
        assert_eq!(
            pty.run_f(&["raw", "intr", "^X", "erase", "^H", "-echo"]),
            ok("")
        );
        assert_eq!(
            pty.run_f(&[]),
            ok(
                "speed 38400 baud; line = 0;\nintr = ^X; erase = ^H; min = 1; time = 0;\n\
                -brkint -icrnl -imaxbel\n-opost\n-isig -icanon -echo\n"
            )
        );
        assert_eq!(
            pty.save(),
            "0:4:bf:8a30:18:1c:8:15:4:0:1:0:11:13:1a:0:12:f:17:16:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0\n"
        );
        // -g の形式を読み戻す
        assert_eq!(pty.run_f(&[initial.trim_end()]), ok(""));
        assert_eq!(pty.save_raw(), initial);
        assert_eq!(pty.save(), DEFAULT_SAVE);

        assert_eq!(
            pty.run_f(&["rows", "30", "cols", "100", "size"]),
            ok("30 100\n")
        );
        assert_eq!(pty.run_f(&["9600", "speed"]), ok("9600\n"));
        // sane は brkint・imaxbel を立てる (ixon は変えない)
        assert_eq!(pty.run_f(&["sane", "38400"]), ok(""));
        assert_eq!(
            pty.save(),
            "2502:5:bf:8a3b:3:1c:7f:15:4:0:1:0:11:13:1a:0:12:f:17:16:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0:0\n"
        );
    }

    #[test]
    fn partial_failure() {
        let Some(pty) = Pty::open() else { return };
        // 擬似端末は文字の大きさを変えられないので、読み戻すと違っている
        assert_eq!(
            pty.run(&["cs5"], None),
            err("'standard input': unable to perform all requested operations")
        );
        assert_eq!(
            pty.run(&["line", "300"], None),
            (
                String::new(),
                "stty: invalid line discipline '300'\n".repeat(2),
                0
            )
        );
        assert_eq!(pty.save(), DEFAULT_SAVE);
    }
}
