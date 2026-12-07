//! `tty` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `tty` の出力に合わせている。

use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_tty");

/// 標準入力を空 (端末でない) にして実行する。
fn run(args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .env("LC_ALL", "C")
        .env_remove("POSIXLY_CORRECT")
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

#[test]
fn not_a_tty() {
    assert_eq!(result(run(&[])), ("not a tty\n".into(), String::new(), 1));
    for silent in ["-s", "--silent", "--quiet", "--qu"] {
        assert_eq!(result(run(&[silent])), (String::new(), String::new(), 1));
    }
}

/// 擬似端末を標準入力にすると、その端末のファイル名を出力する。
#[cfg(target_os = "linux")]
#[test]
fn terminal() {
    use std::ffi::CStr;
    use std::fs::OpenOptions;

    // 擬似端末を作れない環境 (`/dev/ptmx` の無いサンドボックス等) では確かめない
    // SAFETY: posix_openpt は新しい fd を返すだけ。
    let master = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY) };
    if master < 0 {
        return;
    }
    let mut name = [0 as libc::c_char; 128];
    // SAFETY: master は開いた擬似端末の親側で、name は name.len() バイトの書き込み可能な領域。
    let ok = unsafe {
        libc::grantpt(master) == 0
            && libc::unlockpt(master) == 0
            && libc::ptsname_r(master, name.as_mut_ptr(), name.len()) == 0
    };
    if !ok {
        // SAFETY: master はこのテストが開いた fd。
        unsafe { libc::close(master) };
        return;
    }
    // SAFETY: ptsname_r が成功したので name は NUL で終わる。
    let path = unsafe { CStr::from_ptr(name.as_ptr()) }
        .to_str()
        .unwrap()
        .to_owned();
    let Ok(first) = OpenOptions::new().read(true).open(&path) else {
        // SAFETY: master はこのテストが開いた fd。
        unsafe { libc::close(master) };
        return;
    };
    let slave = || OpenOptions::new().read(true).open(&path).unwrap();

    let out = Command::new(BIN).stdin(first).output().unwrap();
    assert_eq!(result(out), (format!("{path}\n"), String::new(), 0));
    let out = Command::new(BIN).arg("-s").stdin(slave()).output().unwrap();
    assert_eq!(result(out), (String::new(), String::new(), 0));
    // SAFETY: master はこのテストが開いた fd。
    unsafe { libc::close(master) };
}

#[test]
fn usage_errors() {
    let try_help = "Try 'tty --help' for more information.\n";
    assert_eq!(
        result(run(&["-x"])),
        (
            String::new(),
            format!("tty: invalid option -- 'x'\n{try_help}"),
            2
        )
    );
    assert_eq!(
        result(run(&["--silent=1"])),
        (
            String::new(),
            format!("tty: option '--silent' doesn't allow an argument\n{try_help}"),
            2
        )
    );
    assert_eq!(
        result(run(&["-s", "a", "b"])),
        (
            String::new(),
            format!("tty: extra operand 'a'\n{try_help}"),
            2
        )
    );
}

#[test]
fn help_and_version() {
    let (out, err, code) = result(run(&["a", "--he"]));
    assert_eq!((err.as_str(), code), ("", 0));
    assert!(out.starts_with(
        "Usage: tty [OPTION]...\n\
         Print the file name of the terminal connected to standard input.\n\n\
         \x20 -s, --silent, --quiet   print nothing, only return an exit status\n"
    ));
    assert_eq!(
        result(run(&["-s", "--vers"])).0,
        format!("tty (fast-shell) {}\n", env!("CARGO_PKG_VERSION"))
    );
}

/// 書き込みエラーは終了コード 3。
#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    for args in [&[][..], &["--help"]] {
        let full = std::fs::File::create("/dev/full").unwrap();
        let out = Command::new(BIN)
            .args(args)
            .stdin(Stdio::null())
            .stdout(full)
            .output()
            .unwrap();
        assert_eq!(
            result(out),
            (
                String::new(),
                "tty: write error: No space left on device\n".into(),
                3
            )
        );
    }
    // -s は何も書かない
    let full = std::fs::File::create("/dev/full").unwrap();
    let out = Command::new(BIN)
        .arg("-s")
        .stdin(Stdio::null())
        .stdout(full)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
}
