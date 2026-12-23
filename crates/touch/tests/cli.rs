//! `touch` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `touch` の出力と結果に合わせている (TZ=UTC0)。

use fsh_testutil::workdir;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const BIN: &str = env!("CARGO_BIN_EXE_touch");

/// (標準出力, 標準エラー, 終了コード)
fn run_env(dir: &Path, args: &[&str], envs: &[(&str, &str)]) -> (String, String, i32) {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(dir)
        .env_remove("POSIXLY_CORRECT")
        .env_remove("_POSIX2_VERSION")
        .env("LC_ALL", "C")
        .env("TZ", "UTC0");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn run(dir: &Path, args: &[&str]) -> (String, String, i32) {
    run_env(dir, args, &[])
}

fn ok(dir: &Path, args: &[&str]) {
    assert_eq!(
        run(dir, args),
        (String::new(), String::new(), 0),
        "{args:?}"
    );
}

/// 失敗して標準エラーに出したメッセージ。
fn fails(dir: &Path, args: &[&str]) -> String {
    let (out, err, code) = run(dir, args);
    assert_eq!((out.as_str(), code), ("", 1), "{args:?}");
    err
}

/// エポックからの秒とナノ秒の時刻。
fn at(sec: u64, nsec: u32) -> SystemTime {
    UNIX_EPOCH + Duration::new(sec, nsec)
}

/// (アクセス時刻, 更新時刻)
fn times(dir: &Path, name: &str) -> (SystemTime, SystemTime) {
    let m = std::fs::metadata(dir.join(name)).unwrap();
    (m.accessed().unwrap(), m.modified().unwrap())
}

/// ファイルを作り、時刻を設定する。
fn make(dir: &Path, name: &str, atime: SystemTime, mtime: SystemTime) {
    let f = std::fs::File::create(dir.join(name)).unwrap();
    f.set_times(
        std::fs::FileTimes::new()
            .set_accessed(atime)
            .set_modified(mtime),
    )
    .unwrap();
}

/// 今の時刻の前後 (分解能の粗いファイルシステムのため 1 秒の幅を持たせる)。
fn is_recent(t: SystemTime) -> bool {
    let now = SystemTime::now();
    now - Duration::from_secs(60) <= t && t <= now + Duration::from_secs(1)
}

/// OS のエラーメッセージ (Windows では OS の文言になる)。
#[cfg(target_os = "linux")]
fn os_message(code: i32) -> String {
    fsh_common::io_error_message(&std::io::Error::from_raw_os_error(code))
}

const TRY: &str = "Try 'touch --help' for more information.\n";

#[test]
fn help_and_version() {
    let help = fsh_testutil::assert_help(BIN, &["--help"], "Usage: touch [OPTION]... FILE...\n");
    assert!(
        help.contains("Note that the -d and -t options accept different time-date formats.\n"),
        "{help}"
    );
    fsh_testutil::assert_version(BIN, &["--vers"], "touch");
}

#[test]
fn usage_errors() {
    let dir = workdir!("usage");
    assert_eq!(
        fails(&dir, &[]),
        format!("touch: missing file operand\n{TRY}")
    );
    assert_eq!(
        fails(&dir, &["-c", "-a"]),
        format!("touch: missing file operand\n{TRY}")
    );
    assert_eq!(
        fails(&dir, &["--time=x", "f"]),
        format!(
            "touch: invalid argument 'x' for '--time'\n\
             Valid arguments are:\n  - 'atime', 'access', 'use'\n  - 'mtime', 'modify'\n{TRY}"
        )
    );
    assert_eq!(
        fails(&dir, &["-t", "200001010000", "-d", "now", "f"]),
        format!("touch: cannot specify times from more than one source\n{TRY}")
    );
    assert_eq!(
        fails(&dir, &["-z"]),
        format!("touch: invalid option -- 'z'\n{TRY}")
    );
    // -t は読んだ時点で解析する (後ろの不正なオプションより先に報告する)
    assert_eq!(
        fails(&dir, &["-t", "x", "-z"]),
        "touch: invalid date format 'x'\n"
    );
    // -d・-r はファイルが無いことより先に報告する
    assert_eq!(
        fails(&dir, &["-d", "garbage"]),
        "touch: invalid date format 'garbage'\n"
    );
    let (_, err, _) = run(&dir, &["-r", "nonexist"]);
    assert!(err.starts_with("touch: failed to get attributes of 'nonexist': "));
    let (_, err, code) = run_env(&dir, &["-t", "x"], &[("LC_ALL", "C.UTF-8")]);
    assert_eq!(
        (err.as_str(), code),
        ("touch: invalid date format \u{2018}x\u{2019}\n", 1)
    );
    assert!(!dir.join("f").exists());
}

#[test]
fn creates_files() {
    let dir = workdir!("create");
    ok(&dir, &["a", "b"]);
    for name in ["a", "b"] {
        let m = std::fs::metadata(dir.join(name)).unwrap();
        assert!(m.is_file() && m.len() == 0);
        let (a, m) = times(&dir, name);
        assert!(is_recent(a) && is_recent(m));
    }
    // -c・-h では作らない (無くてもエラーにしない)
    ok(&dir, &["-c", "c"]);
    assert!(!dir.join("c").exists());
    ok(&dir, &["-c", "-h", "c"]);
    assert!(!dir.join("c").exists());
    let (_, err, code) = run(&dir, &["-h", "c"]);
    assert_eq!(code, 1);
    assert!(err.starts_with("touch: setting times of 'c': "), "{err}");
    let (_, err, code) = run(&dir, &["nodir/x", "d"]);
    assert_eq!(code, 1);
    assert!(err.starts_with("touch: cannot touch 'nodir/x': "), "{err}");
    // 失敗しても残りのファイルを処理する
    assert!(dir.join("d").exists());
    ok(&dir, &["-c", "nodir/x"]);
}

#[cfg(unix)]
#[test]
fn creation_mode() {
    use std::os::unix::fs::PermissionsExt;
    let dir = workdir!("mode");
    // 0666 & ~umask (umask はシェル経由で設定する)
    let out = Command::new("sh")
        .args(["-c", "umask 027 && exec \"$0\" f", BIN])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(out.status.success());
    let mode = std::fs::metadata(dir.join("f"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o640);
}

#[test]
fn stamp() {
    let dir = workdir!("stamp");
    make(&dir, "f", at(1000, 0), at(2000, 0));
    ok(&dir, &["-t", "200001020304.05", "f"]);
    assert_eq!(times(&dir, "f"), (at(946_782_245, 0), at(946_782_245, 0)));
    // 世紀を省略: 69〜99 は 19xx、00〜68 は 20xx
    // Windows の mktime (UCRT の _mktime64) は 1970〜3000 年だけを扱う
    #[cfg(not(windows))]
    {
        ok(&dir, &["-t", "6901010000", "f"]);
        assert_eq!(
            times(&dir, "f").1,
            at(0, 0) - Duration::from_secs(365 * 86400)
        );
    }
    #[cfg(windows)]
    assert_eq!(
        fails(&dir, &["-t", "6901010000", "f"]),
        "touch: invalid date format '6901010000'\n"
    );
    ok(&dir, &["-t", "7001020000", "f"]);
    assert_eq!(times(&dir, "f").1, at(86_400, 0));
    ok(&dir, &["-t", "3712312359.59", "f"]);
    assert_eq!(times(&dir, "f").1, at(2_145_916_799, 0));
    // 60 秒は次の秒
    ok(&dir, &["-t", "200001010000.60", "f"]);
    assert_eq!(times(&dir, "f").1, at(946_684_860, 0));
    for bad in [
        "200002300000",
        "2000010100",
        "20000101000",
        "200001010000.5",
        "200001010000.",
        "+200001010000",
        "",
    ] {
        assert_eq!(
            fails(&dir, &["-t", bad, "f"]),
            format!("touch: invalid date format '{bad}'\n")
        );
    }
}

#[test]
fn access_or_modification_only() {
    let dir = workdir!("am");
    make(&dir, "f", at(1000, 5), at(2000, 7));
    ok(&dir, &["-a", "-t", "200001010000", "f"]);
    assert_eq!(times(&dir, "f"), (at(946_684_800, 0), at(2000, 7)));
    ok(&dir, &["--time=modify", "-d", "@3000.25", "f"]);
    assert_eq!(
        times(&dir, "f"),
        (at(946_684_800, 0), at(3000, 250_000_000))
    );
    ok(&dir, &["-m", "f"]);
    let (a, m) = times(&dir, "f");
    assert_eq!(a, at(946_684_800, 0));
    assert!(is_recent(m));
    ok(&dir, &["--time=use", "f"]);
    assert!(is_recent(times(&dir, "f").0));
}

#[test]
fn date_and_reference() {
    let dir = workdir!("date");
    make(
        &dir,
        "r",
        at(1_000_000_000, 123_456_789),
        at(1_100_000_000, 987_654_321),
    );
    make(&dir, "f", at(5, 0), at(5, 0));
    ok(&dir, &["-d", "2001-02-03 04:05:06.5", "f"]);
    let t = at(981_173_106, 500_000_000);
    assert_eq!(times(&dir, "f"), (t, t));
    ok(&dir, &["-r", "r", "f", "new"]);
    let rt = times(&dir, "r");
    assert_eq!(times(&dir, "f"), rt);
    assert_eq!(times(&dir, "new"), rt);
    // -d と -r の併用は参照の時刻からの相対
    ok(&dir, &["-r", "r", "-d", "+1 hour", "f"]);
    assert_eq!(
        times(&dir, "f"),
        (
            at(1_000_003_600, 123_456_789),
            at(1_100_003_600, 987_654_321)
        )
    );
    ok(&dir, &["-m", "-r", "r", "-d", "-1 day", "f"]);
    assert_eq!(
        times(&dir, "f"),
        (
            at(1_000_003_600, 123_456_789),
            at(1_099_913_600, 987_654_321)
        )
    );
    ok(&dir, &["-d", "now", "f"]);
    let (a, m) = times(&dir, "f");
    assert!(is_recent(a) && is_recent(m));
    assert_eq!(
        fails(&dir, &["-r", "r", "-d", "bad", "f"]),
        "touch: invalid date format 'bad'\n"
    );
}

#[test]
fn obsolete_form() {
    let dir = workdir!("obsolete");
    let p2 = [("_POSIX2_VERSION", "199209")];
    let (out, err, code) = run_env(&dir, &["0102030499", "f"], &p2);
    assert_eq!(
        (out.as_str(), err.as_str(), code),
        (
            "",
            "touch: warning: 'touch 0102030499' is obsolete; use 'touch -t 199901020304.00'\n",
            0
        )
    );
    assert_eq!(times(&dir, "f").1, at(915_246_240, 0));
    assert!(!dir.join("0102030499").exists());
    // POSIXLY_CORRECT では警告しない
    let (_, err, code) = run_env(
        &dir,
        &["0102030499", "g"],
        &[p2[0], ("POSIXLY_CORRECT", "1")],
    );
    assert_eq!((err.as_str(), code), ("", 0));
    assert_eq!(times(&dir, "g").1, at(915_246_240, 0));
    // 2000 年以降 (00〜68) は受け付けない。オペランドが 1 つなら古い形式ではない
    ok(&dir, &["0102030405", "h"]);
    let (_, err, _) = run_env(&dir, &["0102030405", "i"], &p2);
    assert_eq!(err, "");
    assert!(dir.join("0102030405").exists());
    let (_, err, _) = run_env(&dir, &["01020304"], &p2);
    assert_eq!(err, "");
    assert!(dir.join("01020304").exists());
    // 既定の _POSIX2_VERSION (200809) では古い形式を使わない
    ok(&dir, &["0102030499", "j"]);
    assert!(dir.join("0102030499").exists());
}

#[cfg(unix)]
#[test]
fn symlinks_and_special_files() {
    let dir = workdir!("special");
    make(&dir, "t", at(100, 0), at(200, 0));
    std::os::unix::fs::symlink("t", dir.join("l")).unwrap();
    std::os::unix::fs::symlink("none", dir.join("broken")).unwrap();
    std::fs::create_dir(dir.join("d")).unwrap();
    // -h はリンク自体を変える
    ok(&dir, &["-h", "-t", "200001010000", "l"]);
    let lm = std::fs::symlink_metadata(dir.join("l")).unwrap();
    assert_eq!(lm.modified().unwrap(), at(946_684_800, 0));
    assert_eq!(times(&dir, "t"), (at(100, 0), at(200, 0)));
    // -h なしでは辿った先
    ok(&dir, &["-t", "200001010000", "l"]);
    assert_eq!(times(&dir, "t").1, at(946_684_800, 0));
    // 壊れたリンクは辿った先を作る
    ok(&dir, &["broken"]);
    assert!(dir.join("none").exists());
    ok(&dir, &["-t", "200001010000", "d"]);
    assert_eq!(times(&dir, "d").1, at(946_684_800, 0));
    // Linux の open は末尾の / に EISDIR を返すので、utimensat の ENOTDIR を報告する (GNU と同じ)
    #[cfg(target_os = "linux")]
    assert_eq!(
        fails(&dir, &["t/"]),
        format!(
            "touch: setting times of 't/': {}\n",
            os_message(libc_enotdir())
        )
    );
}

#[cfg(target_os = "linux")]
fn libc_enotdir() -> i32 {
    20
}

/// 起動時に閉じていた標準入力は閉じたまま扱う (GNU と同じく `/proc/self/fd/0` は無い)。
///
/// 閉じた fd を `/dev/null` で埋めたままだと `/dev/null` に解決されてしまう。回帰しても
/// `/dev/null` を変えないよう、作成できない `/proc` の中の名前に時刻を明示して試す
/// (時刻を明示すると所有者でなければ EPERM になるので、root 以外では変えられない)。
#[cfg(target_os = "linux")]
#[test]
fn closed_standard_input() {
    let out = Command::new("sh")
        .args(["-c", "exec \"$0\" \"$@\" <&-", BIN])
        .args(["-t", "200001010000", "/proc/self/fd/0"])
        .env("LC_ALL", "C")
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "touch: cannot touch '/proc/self/fd/0': No such file or directory\n"
    );
    assert_eq!(out.status.code(), Some(1));
}

#[cfg(unix)]
#[test]
fn standard_output() {
    let dir = workdir!("stdout");
    make(&dir, "o", at(100, 0), at(200, 0));
    let out = std::fs::File::create(dir.join("o")).unwrap();
    let status = Command::new(BIN)
        .args(["-t", "200001010000", "-"])
        .env("TZ", "UTC0")
        .stdout(out)
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(times(&dir, "o").1, at(946_684_800, 0));
    // 閉じた標準出力
    for (args, expected) in [
        (
            &["-"][..],
            "touch: setting times of '-': Bad file descriptor\n",
        ),
        (&["-c", "-"][..], ""),
    ] {
        let out = Command::new("sh")
            .args(["-c", "exec \"$0\" \"$@\" >&-", BIN])
            .args(args)
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        assert_eq!(String::from_utf8(out.stderr).unwrap(), expected);
        assert_eq!(out.status.success(), expected.is_empty());
    }
}

/// 更新時刻が 2038 年より後の項目 (32bit の glibc の `time_t` が 32 ビットの版の `stat` は `EOVERFLOW` に
/// なる)。
#[cfg(unix)]
#[test]
fn mtime_after_2038() {
    use std::os::unix::fs::MetadataExt;
    let dir = workdir!("y2038");
    std::fs::write(dir.join("a"), "").unwrap();
    let mtime = |f: &str| std::fs::metadata(dir.join(f)).unwrap().mtime();
    ok(&dir, &["-d", "@2300000000", "a"]);
    assert_eq!(mtime("a"), 2_300_000_000);
    ok(&dir, &["-r", "a", "b"]);
    assert_eq!(mtime("b"), 2_300_000_000);
    ok(&dir, &["-t", "204001020304.05", "a"]);
    // 地方時なので 1 日までずれる
    assert!((mtime("a") - 2_209_086_245).abs() <= 86_400);
}
