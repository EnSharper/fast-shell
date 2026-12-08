//! `mknod` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `mknod` の出力に合わせている。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_mknod");

/// テスト用の一時ディレクトリ (テストごとに別の名前)。
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fsh-mknod-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_in(dir: &Path, args: &[&str], posixly_correct: bool) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args).current_dir(dir).env("LC_ALL", "C");
    if posixly_correct {
        cmd.env("POSIXLY_CORRECT", "1");
    } else {
        cmd.env_remove("POSIXLY_CORRECT");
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

fn run_locale(dir: &Path, args: &[&str], locale: &str) -> Output {
    Command::new(BIN)
        .args(args)
        .current_dir(dir)
        .env("LC_ALL", locale)
        .env_remove("POSIXLY_CORRECT")
        .output()
        .unwrap()
}

#[test]
fn usage_errors() {
    let dir = temp_dir("usage");
    let try_help = "Try 'mknod --help' for more information.\n";
    let cases: [(&[&str], &str); 13] = [
        (&[], "mknod: missing operand"),
        (&["n"], "mknod: missing operand after 'n'"),
        (
            &["n", "c"],
            "mknod: missing operand after 'c'\nSpecial files require major and minor device numbers.",
        ),
        (
            &["n", "x"],
            "mknod: missing operand after 'x'\nSpecial files require major and minor device numbers.",
        ),
        (&["n", "b", "1"], "mknod: missing operand after '1'"),
        (&["n", "p", "1"], "mknod: extra operand '1'"),
        (
            &["n", "pipe", "1", "2"],
            "mknod: extra operand '1'\nFifos do not have major and minor device numbers.",
        ),
        (&["n", "c", "1", "2", "3"], "mknod: extra operand '3'"),
        (&["n", "x", "1", "2"], "mknod: invalid device type 'x'"),
        (&["n", "", "1", "2"], "mknod: invalid device type ''"),
        (&["n", "c", "-1", "2"], "mknod: invalid option -- '1'"),
        (&["n", "p", "-m"], "mknod: option requires an argument -- 'm'"),
        (
            &["--context=x", "--foo"],
            "mknod: warning: ignoring --context; it requires an SELinux/SMACK-enabled kernel\nmknod: unrecognized option '--foo'",
        ),
    ];
    for (args, msg) in cases {
        assert_eq!(
            result(run_in(&dir, args, false)),
            (String::new(), format!("{msg}\n{try_help}"), 1),
            "{args:?}"
        );
    }
    // 引用はロケールに従う (gnulib の quote)
    assert_eq!(
        result(run_locale(&dir, &["n", "c"], "C.UTF-8")),
        (
            String::new(),
            format!("mknod: missing operand after \u{2018}c\u{2019}\nSpecial files require major and minor device numbers.\n{try_help}"),
            1
        )
    );
    // POSIXLY_CORRECT では最初のオペランド以降をオペランドとして扱う
    assert_eq!(
        result(run_in(&dir, &["n", "p", "-m", "600"], true)),
        (
            String::new(),
            format!("mknod: extra operand '-m'\nFifos do not have major and minor device numbers.\n{try_help}"),
            1
        )
    );
    // モードの検査はオペランドの数の検査より先
    for (args, msg) in [
        (&["-m", "foo"][..], "mknod: invalid mode\n"),
        (&["-m", "u=644", "n", "p"], "mknod: invalid mode\n"),
        (
            &["-m", "1777", "n"],
            "mknod: mode must specify only file permission bits\n",
        ),
        (
            &["-m", "u+s", "n", "p"],
            "mknod: mode must specify only file permission bits\n",
        ),
    ] {
        assert_eq!(
            result(run_in(&dir, args, false)),
            (String::new(), msg.to_owned(), 1),
            "{args:?}"
        );
    }
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn invalid_device_numbers() {
    let dir = temp_dir("devnum");
    for (args, msg) in [
        (&["n", "c", "x", "1"][..], "invalid major device number 'x'"),
        (&["n", "b", "08", "1"], "invalid major device number '08'"),
        (&["n", "c", "0x", "1"], "invalid major device number '0x'"),
        (&["n", "c", "1k", "1"], "invalid major device number '1k'"),
        (&["n", "c", "", "1"], "invalid major device number ''"),
        (
            &["n", "c", "--", "-1", "0"][..],
            "invalid major device number '-1'",
        ),
        (
            &["n", "c", "4294967296", "1"],
            "invalid major device number '4294967296'",
        ),
        (
            &["n", "c", "1", "0x100000000"],
            "invalid minor device number '0x100000000'",
        ),
        (&["n", "u", "1", "2 "], "invalid minor device number '2 '"),
        (&["n", "c", "x", "y"], "invalid major device number 'x'"),
    ] {
        assert_eq!(
            result(run_in(&dir, args, false)),
            (String::new(), format!("mknod: {msg}\n"), 1),
            "{args:?}"
        );
    }
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// major・minor が両方 `0xffffffff` なら `makedev` の結果が `NODEV` になる (glibc)。
#[cfg(target_os = "linux")]
#[test]
fn nodev() {
    let dir = temp_dir("nodev");
    assert_eq!(
        result(run_in(&dir, &["n", "c", "0xffffffff", "4294967295"], false)),
        (
            String::new(),
            "mknod: invalid device 0xffffffff 4294967295\n".to_owned(),
            1
        )
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// macOS の `makedev` は `(major << 24) | minor` を 32 ビットで計算するため、
/// `255 0xffffff` は `0xffffffff` (`(dev_t) -1` = `NODEV`) になる。
#[cfg(target_vendor = "apple")]
#[test]
fn nodev_apple() {
    let dir = temp_dir("nodev");
    assert_eq!(
        result(run_in(&dir, &["n", "c", "255", "0xffffff"], false)),
        (
            String::new(),
            "mknod: invalid device 255 0xffffff\n".to_owned(),
            1
        )
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn help_and_version() {
    let dir = temp_dir("help");
    for args in [&["--he"][..], &["-m", "x", "--help"], &["--help", "--foo"]] {
        let (out, err, code) = result(run_in(&dir, args, false));
        assert_eq!((err.as_str(), code), ("", 0), "{args:?}");
        assert!(
            out.starts_with(
                "Usage: mknod [OPTION]... NAME TYPE [MAJOR MINOR]\nCreate the special file NAME of the given TYPE.\n\n"
            ),
            "{out}"
        );
    }
    assert_eq!(
        result(run_in(&dir, &["--v", "--help"], false)).0,
        format!("mknod (fast-shell) {}\n", env!("CARGO_PKG_VERSION"))
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
fn mode_of(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::symlink_metadata(path)
        .unwrap()
        .permissions()
        .mode()
}

#[cfg(unix)]
#[test]
fn creates_fifos() {
    use std::os::unix::fs::FileTypeExt;
    let dir = temp_dir("fifo");
    let ok = (String::new(), String::new(), 0);
    let is_fifo = |name: &str| {
        std::fs::symlink_metadata(dir.join(name))
            .unwrap()
            .file_type()
            .is_fifo()
    };
    assert_eq!(result(run_in(&dir, &["-m", "600", "f1", "p"], false)), ok);
    assert!(is_fifo("f1"));
    assert_eq!(mode_of(&dir.join("f1")) & 0o7777, 0o600);
    assert_eq!(
        result(run_in(&dir, &["--mode=a=rwx", "f2", "pipe"], false)),
        ok
    );
    assert_eq!(mode_of(&dir.join("f2")) & 0o7777, 0o777);
    assert_eq!(
        result(run_in(&dir, &["-Z", "--context", "f3", "p"], false)),
        ok
    );
    assert!(is_fifo("f3"));
    assert_eq!(
        result(run_in(&dir, &["f3", "p"], false)),
        (String::new(), "mknod: f3: File exists\n".to_owned(), 1)
    );
    assert_eq!(result(run_in(&dir, &["--", "a:b", "p"], false)), ok);
    assert_eq!(
        result(run_in(&dir, &["--", "a:b", "p"], false)),
        (String::new(), "mknod: 'a:b': File exists\n".to_owned(), 1)
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// `ugoa` を省いた変更 (`=rw`・`+x` 等) には umask が掛かり、`-m` を省けば umask が掛かったまま。
#[cfg(target_os = "linux")]
#[test]
fn umask() {
    let dir = temp_dir("umask");
    for (umask, mode, name, expected) in [
        ("077", Some("=rw"), "f1", 0o600),
        ("022", Some("=rw"), "f2", 0o644),
        ("027", Some("a=rw,+x"), "f3", 0o776),
        ("777", Some("640"), "f4", 0o640),
        ("027", None, "f5", 0o640),
        ("000", None, "f6", 0o666),
    ] {
        let m = mode.map_or(String::new(), |m| format!("-m {m}"));
        let out = Command::new("sh")
            .args([
                "-c",
                &format!("umask {umask}; exec \"$0\" {m} {name} p"),
                BIN,
            ])
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        assert_eq!(result(out), (String::new(), String::new(), 0), "{mode:?}");
        assert_eq!(
            mode_of(&dir.join(name)) & 0o7777,
            expected,
            "{umask} {mode:?}"
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// デバイスファイルは root でなければ作れない (EPERM)。root ならモードと番号も確かめる。
#[cfg(target_os = "linux")]
#[test]
#[expect(clippy::disallowed_macros, reason = "テストで省いた確認を表示する")]
fn device_files() {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let dir = temp_dir("dev");
    for (args, name, block, major, minor, perm) in [
        (
            &["-m", "640", "d1", "c", "1", "3"][..],
            "d1",
            false,
            1,
            3,
            0o640,
        ),
        (
            &["-m", "a=r", "d2", "block", "0x7", "010"],
            "d2",
            true,
            7,
            8,
            0o444,
        ),
        (
            &["d3", "unbuffered", "4095", "1048575"],
            "d3",
            false,
            4095,
            1_048_575,
            0o644,
        ),
        (&["d4", "u", " 0", "0"], "d4", false, 0, 0, 0o644),
    ] {
        let out = Command::new("sh")
            .args(["-c", "umask 022; exec \"$0\" \"$@\"", BIN])
            .args(args)
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        let r = result(out);
        if r.1.ends_with("Operation not permitted\n") {
            assert_eq!(
                r,
                (
                    String::new(),
                    format!("mknod: {name}: Operation not permitted\n"),
                    1
                )
            );
            eprintln!("root でないためデバイスファイルの確認を省いた: {args:?}");
            continue;
        }
        assert_eq!(r, (String::new(), String::new(), 0), "{args:?}");
        let meta = std::fs::symlink_metadata(dir.join(name)).unwrap();
        let ft = meta.file_type();
        assert_eq!((ft.is_block_device(), ft.is_char_device()), (block, !block));
        let rdev = meta.rdev();
        assert_eq!(
            (libc::major(rdev), libc::minor(rdev), meta.mode() & 0o7777),
            (major, minor, perm),
            "{args:?}"
        );
    }
    // カーネルが受け付けない番号
    let out = run_in(&dir, &["d5", "c", "4096", "0"], false);
    let err = result(out).1;
    assert!(
        err == "mknod: d5: Invalid argument\n" || err == "mknod: d5: Operation not permitted\n",
        "{err}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(windows)]
#[test]
fn unsupported_on_windows() {
    let dir = temp_dir("windows");
    for args in [&["f", "p"][..], &["f", "c", "1", "2"]] {
        assert_eq!(
            result(run_in(&dir, args, false)),
            (
                String::new(),
                "mknod: f: Function not implemented\n".to_owned(),
                1
            )
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    let full = std::fs::File::create("/dev/full").unwrap();
    let out = Command::new(BIN)
        .arg("--help")
        .env("LC_ALL", "C")
        .stdout(full)
        .output()
        .unwrap();
    assert_eq!(
        result(out),
        (
            String::new(),
            "mknod: write error: No space left on device\n".to_owned(),
            1
        )
    );
}
