//! `stat` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `stat` の出力 (`LC_ALL=C`・`TZ=UTC`) に合わせている。

use std::fs::{File, FileTimes};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, UNIX_EPOCH};

const BIN: &str = env!("CARGO_BIN_EXE_stat");

/// statx を使う Linux と、stat を使うそれ以外でエラーメッセージの関数名が異なる。
const STAT_NAME: &str = if cfg!(target_os = "linux") {
    "statx"
} else {
    "stat"
};

/// テスト用の一時ディレクトリ (テストごとに別の名前)。`f` に `hello` を書き、
/// 更新時刻・アクセス時刻を 1700000000.123456789 にする。
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fsh-stat-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("f");
    std::fs::write(&f, "hello").unwrap();
    let t = UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_789);
    File::options()
        .write(true)
        .open(&f)
        .unwrap()
        .set_times(FileTimes::new().set_accessed(t).set_modified(t))
        .unwrap();
    dir
}

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(dir)
        .env("LC_ALL", "C")
        .env("TZ", "UTC")
        .env_remove("QUOTING_STYLE")
        .env_remove("POSIXLY_CORRECT");
    cmd
}

/// (標準出力, 標準エラー, 終了コード)
fn result(out: Output) -> (String, String, i32) {
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn run(dir: &Path, args: &[&str]) -> (String, String, i32) {
    result(command(dir, args).output().unwrap())
}

/// エラー番号 `code` の OS のエラー文 (本体と同じく `fsh_common::io_error_message` で作る)。
/// 2 は Unix の ENOENT、Windows の `ERROR_FILE_NOT_FOUND`。
fn os_error(code: i32) -> String {
    fsh_common::io_error_message(&std::io::Error::from_raw_os_error(code))
}

fn ok(stdout: &str) -> (String, String, i32) {
    (stdout.to_owned(), String::new(), 0)
}

#[test]
fn usage_errors() {
    let dir = temp_dir("usage");
    let try_help = "Try 'stat --help' for more information.\n";
    let cases: [(&[&str], &str); 4] = [
        (&[], "stat: missing operand\n"),
        (&["-c", "%n"], "stat: missing operand\n"),
        (&["-x", "f"], "stat: invalid option -- 'x'\n"),
        (
            &["--cached=x", "f"],
            "stat: invalid argument 'x' for '--cached'\nValid arguments are:\n  - 'default'\n  - 'never'\n  - 'always'\n",
        ),
    ];
    for (args, msg) in cases {
        assert_eq!(
            run(&dir, args),
            (String::new(), format!("{msg}{try_help}"), 1),
            "{args:?}"
        );
    }
}

#[test]
fn help_and_version() {
    let help =
        fsh_testutil::assert_help(BIN, &["--help", "-x"], "Usage: stat [OPTION]... FILE...\n");
    assert!(
        help.contains("  %W   time of file birth, seconds since Epoch; 0 if unknown\n"),
        "{help}"
    );
    fsh_testutil::assert_version(BIN, &["--version"], "stat");
}

#[test]
fn format_directives() {
    let dir = temp_dir("format");
    let fmt =
        "%s|%Y|%.3Y|%y|%X|%10.3Y|%-10.3Y|%010.3Y|%.Y|%.12Y|%a|%04a|%#a|%A|%F|%n|%N|%5n|%-5n|%.1n";
    // Windows は時刻が 100 ナノ秒単位で、モードは属性から作る近似 (読み書きできるファイルは 0666)
    let (ns, mode, perm) = if cfg!(windows) {
        ("123456700", "666", "-rw-rw-rw-")
    } else {
        ("123456789", "644", "-rw-r--r--")
    };
    assert_eq!(
        run(&dir, &["-c", fmt, "f"]),
        ok(&format!(
            "5|1700000000|1700000000.123|2023-11-14 22:13:20.{ns} +0000|1700000000|\
             1700000000.123|1700000000.123|1700000000.123|1700000000.{ns}|\
             1700000000.{ns}000|{mode}|0{mode}|0{mode}|{perm}|regular file|f|'f'|    f|f    |f\n"
        ))
    );
    // 指定子でない文字・修飾子の後ろに d/r が無い場合は `?`
    assert_eq!(
        run(&dir, &["-c", "%H|%L|%Hx|%q|%%", "f"]),
        ok("?|?|?x|?|%\n")
    );
    // -c は改行を付け、--printf は付けない
    assert_eq!(run(&dir, &["-c", "%s", "f", "f"]), ok("5\n5\n"));
    assert_eq!(run(&dir, &["--printf", "%s", "f", "f"]), ok("55"));
}

#[test]
fn time_zones() {
    let dir = temp_dir("tz");
    let mut cmd = command(&dir, &["-c", "%y", "f"]);
    cmd.env("TZ", "Asia/Tokyo");
    // タイムゾーンのデータが無い環境では UTC として扱われるため、Unix で確認する
    if cfg!(unix) && Path::new("/usr/share/zoneinfo/Asia/Tokyo").exists() {
        assert_eq!(
            result(cmd.output().unwrap()),
            ok("2023-11-15 07:13:20.123456789 +0900\n")
        );
        let mut cmd = command(&dir, &["-c", "%y", "f"]);
        cmd.env("TZ", "America/New_York");
        assert_eq!(
            result(cmd.output().unwrap()),
            ok("2023-11-14 17:13:20.123456789 -0500\n")
        );
    }
}

#[test]
fn printf_escapes() {
    let dir = temp_dir("escape");
    assert_eq!(
        run(&dir, &["--printf", "a\\tb\\\\n\\x41\\101\\q|%%|%s\\n", "f"]),
        (
            "a\tb\\nAAq|%|5\n".to_owned(),
            "stat: warning: unrecognized escape '\\q'\n".to_owned(),
            0
        )
    );
    assert_eq!(
        run(&dir, &["--printf", "x\\", "f"]),
        (
            "x\\".to_owned(),
            "stat: warning: backslash at end of format\n".to_owned(),
            0
        )
    );
    // -c ではエスケープを解釈しない
    assert_eq!(run(&dir, &["-c", "a\\tb", "f"]), ok("a\\tb\n"));
}

#[test]
fn invalid_directive() {
    let dir = temp_dir("directive");
    for (fmt, out, msg) in [
        ("x%5%", "x", "'%5%'"),
        ("%-", "", "'%-'"),
        ("%s%.%", "5", "'%.%'"),
    ] {
        assert_eq!(
            run(&dir, &["-c", fmt, "f"]),
            (
                out.to_owned(),
                format!("stat: {msg}: invalid directive\n"),
                1
            ),
            "{fmt}"
        );
    }
    // 末尾の `%` 1 文字はそのまま出力する
    assert_eq!(run(&dir, &["-c", "abc%", "f"]), ok("abc%\n"));
}

#[test]
fn errors() {
    let dir = temp_dir("errors");
    assert_eq!(
        run(&dir, &["-c", "%n", "nonexist", "f"]),
        (
            "f\n".to_owned(),
            format!("stat: cannot {STAT_NAME} 'nonexist': {}\n", os_error(2)),
            1
        )
    );
    assert_eq!(
        run(&dir, &["-f", "-"]),
        (
            String::new(),
            "stat: using '-' to denote standard input does not work in file system mode\n"
                .to_owned(),
            1
        )
    );
    assert_eq!(run(&dir, &["-f", "-c", "%n", "."]), ok(".\n"));
}

#[test]
fn quoting_styles() {
    let dir = temp_dir("quoting");
    std::fs::write(dir.join("a b"), "").unwrap();
    for (style, expected) in [
        (None, "'a b'"),
        (Some("literal"), "a b"),
        (Some("shell"), "'a b'"),
        (Some("shell-always"), "'a b'"),
        (Some("c"), "\"a b\""),
        (Some("c-maybe"), "a b"),
        (Some("escape"), "a b"),
        (Some("locale"), "'a b'"),
        (Some("clocale"), "\"a b\""),
        (Some("lit"), "a b"),
    ] {
        let mut cmd = command(&dir, &["-c", "%N", "a b"]);
        if let Some(s) = style {
            cmd.env("QUOTING_STYLE", s);
        }
        assert_eq!(
            result(cmd.output().unwrap()),
            ok(&format!("{expected}\n")),
            "{style:?}"
        );
    }
    let mut cmd = command(&dir, &["-c", "%N", "a b"]);
    cmd.env("QUOTING_STYLE", "bogus");
    assert_eq!(
        result(cmd.output().unwrap()),
        (
            "'a b'\n".to_owned(),
            "stat: ignoring invalid value of environment variable QUOTING_STYLE: 'bogus'\n"
                .to_owned(),
            0
        )
    );
    // 既定の書式の %N は引用しない
    let (out, _, code) = run(&dir, &["a b"]);
    assert!(out.starts_with("  File: a b\n"), "{out}");
    assert_eq!(code, 0);
}

#[cfg(unix)]
#[test]
fn symlinks() {
    let dir = temp_dir("symlinks");
    std::os::unix::fs::symlink("f", dir.join("l")).unwrap();
    assert_eq!(
        run(&dir, &["-c", "%N|%F|%s", "l"]),
        ok("'l' -> 'f'|symbolic link|1\n")
    );
    assert_eq!(
        run(&dir, &["-L", "-c", "%N|%F", "l"]),
        ok("'l'|regular file\n")
    );
    // GNU は 1 つ目の出力で書き換えた接頭辞を使い回すため、取り除くフラグが 1 つなら `s` が残る。
    // また、書式に `%N` という並びが無ければ QUOTING_STYLE を読まず、引用しない
    assert_eq!(run(&dir, &["-c", "%0N|%#-0N", "l"]), ok("l -> fs|l -> f\n"));
}

#[test]
fn standard_input() {
    let dir = temp_dir("stdin");
    let out = command(&dir, &["-c", "%n %s", "-"])
        .stdin(File::open(dir.join("f")).unwrap())
        .stdout(Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(result(out), ok("- 5\n"));
}

#[test]
fn file_system_terse() {
    let dir = temp_dir("fs");
    let (out, err, code) = run(&dir, &["-f", "-t", "."]);
    assert!(out.starts_with(". "), "{out}");
    assert_eq!(out.split(' ').count(), 11, "{out}");
    assert_eq!((err.as_str(), code), ("", 0));
    let (out, _, _) = run(&dir, &["-t", "f"]);
    assert!(out.starts_with("f 5 "), "{out}");
    assert!(out.contains(" 1700000000 1700000000 "), "{out}");
}

/// 巨大な精度でも異常終了せず、GNU と同じバイト数 (2147483661) を出力する
/// (埋め草をメモリに溜めないため、32 ビットのターゲットでも動く)。
#[test]
#[ignore = "2 GiB をパイプで読むため重い。cargo test -- --ignored で実行"]
fn huge_precision_is_streamed() {
    use std::io::Read;
    let dir = temp_dir("huge");
    let mut child = command(&dir, &["-c", "[%.99999999999999999999Y]", "f"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut buf = vec![0u8; 1 << 20];
    let mut total = 0u64;
    let mut head = Vec::new();
    loop {
        let n = stdout.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        if head.len() < 30 {
            head.extend_from_slice(&buf[..n.min(30)]);
        }
        total += n as u64;
    }
    assert!(child.wait().unwrap().success());
    assert_eq!(total, 2_147_483_661);
    // Windows は時刻が 100 ナノ秒単位
    let expected: &[u8] = if cfg!(windows) {
        b"[1700000000.123456700000"
    } else {
        b"[1700000000.123456789000"
    };
    assert!(head.starts_with(expected), "{head:?}");
}

/// エラーメッセージの前の書き出しで失敗し、その後に 0 バイトの出力 (`%.0N`) しか無ければ、
/// GNU と同じく `write error` に原因を付けない。
#[cfg(target_os = "linux")]
#[test]
fn write_error_after_empty_output() {
    let dir = temp_dir("devfull");
    std::os::unix::fs::symlink("f", dir.join("l")).unwrap();
    let out = command(&dir, &["--printf=%.0N", "l", "nonexist", "f"])
        .stdout(fsh_testutil::dev_full())
        .output()
        .unwrap();
    assert_eq!(
        result(out),
        (
            String::new(),
            format!(
                "stat: cannot statx 'nonexist': {}\nstat: write error\n",
                os_error(2)
            ),
            1
        )
    );
}

/// `path` (正規化した絶対パス) を含むマウントポイント (親へたどって装置番号が変わる手前)。
#[cfg(unix)]
fn expected_mount_point(path: &Path) -> String {
    use std::os::unix::fs::MetadataExt;
    let mut cur = std::fs::canonicalize(path).unwrap();
    if !cur.is_dir() {
        cur.pop();
    }
    let dev = std::fs::metadata(&cur).unwrap().dev();
    while let Some(parent) = cur.parent() {
        if std::fs::metadata(parent).unwrap().dev() != dev {
            break;
        }
        cur = parent.to_path_buf();
    }
    cur.to_str().unwrap().to_owned()
}

/// `%m` は普通のファイルとディレクトリで、それを含むマウントポイントを出力する。
#[cfg(unix)]
#[test]
fn mount_point() {
    let dir = temp_dir("mount-point");
    let mp = expected_mount_point(&dir);
    assert_eq!(run(&dir, &["-c", "%m", "f"]), ok(&format!("{mp}\n")));
    assert_eq!(run(&dir, &["-c", "%m", "."]), ok(&format!("{mp}\n")));
    assert_eq!(
        run(&dir, &["-c", "%m", dir.to_str().unwrap()]),
        ok(&format!("{mp}\n"))
    );
    assert_eq!(run(&dir, &["-c", "%m", "/"]), ok("/\n"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// 移れないディレクトリでは、GNU と同じく誤りを出して `?` を出力し、終了コード 1。
/// root は移れてしまうため、root でない場合だけ確かめる。
#[cfg(unix)]
#[test]
fn mount_point_unsearchable_dir() {
    use std::os::unix::fs::PermissionsExt;
    // SAFETY: geteuid は常に成功する。
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let dir = temp_dir("mount-point-perm");
    let d = dir.join("d");
    std::fs::create_dir(&d).unwrap();
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o600)).unwrap();
    let r = run(&dir, &["-c", "%m", "d"]);
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        r,
        (
            "?\n".to_owned(),
            format!("stat: cannot change to directory 'd': {}\n", os_error(13)),
            1
        )
    );
}

/// 更新時刻が 2038 年より後の項目 (32bit の glibc の `time_t` が 32 ビットの版の `stat` は `EOVERFLOW` に
/// なる)。
#[cfg(unix)]
#[test]
fn mtime_after_2038() {
    let dir = temp_dir("y2038");
    std::fs::write(dir.join("f"), "").unwrap();
    let far = std::time::UNIX_EPOCH + std::time::Duration::from_secs(2_300_000_000);
    std::fs::File::open(dir.join("f"))
        .unwrap()
        .set_modified(far)
        .unwrap();
    let (out, err, code) = run(&dir, &["-c", "%Y %y", "f"]);
    assert_eq!((err.as_str(), code), ("", 0));
    assert!(out.starts_with("2300000000 2042-11-"), "{out}");
}
