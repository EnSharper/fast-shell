//! `uptime` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `uptime` の出力に合わせている。utmp のファイルは who の
//! 結合テストと同じ形式のものをテストの中で作る (Linux だけ)。現在時刻とロードアベレージは
//! 実行のたびに変わるため、その部分は書式だけを確かめる。

#[path = "../../who/tests/common/mod.rs"]
mod common;

use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_uptime");

const TRY_HELP: &str = "Try 'uptime --help' for more information.\n";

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

fn fail(msg: &str) -> (String, String, i32) {
    (String::new(), format!("uptime: {msg}\n{TRY_HELP}"), 1)
}

/// 先頭の現在時刻 (` HH:MM:SS  `) を確かめて、残りを返す。
fn strip_clock(out: &str) -> &str {
    let b = out.as_bytes();
    assert!(b.len() > 11, "{out:?}");
    let digits = [1, 2, 4, 5, 7, 8];
    assert!(digits.iter().all(|&i| b[i].is_ascii_digit()), "{out:?}");
    assert_eq!(
        (b[0], b[3], b[6], &b[9..11]),
        (b' ', b':', b':', &b"  "[..])
    );
    &out[11..]
}

/// 末尾のロードアベレージ (`,  load average: 0.00, 0.00, 0.00`) を確かめて、その前を返す。
/// ロードアベレージの無いプラットフォームでは改行だけを除く。
fn strip_loads(rest: &str) -> &str {
    let rest = rest.strip_suffix('\n').unwrap();
    if cfg!(windows) {
        return rest;
    }
    let (head, loads) = rest.split_once(",  load average: ").unwrap();
    let loads: Vec<&str> = loads.split(", ").collect();
    assert_eq!(loads.len(), 3, "{rest:?}");
    for l in loads {
        let (int, frac) = l.split_once('.').unwrap();
        assert!(!int.is_empty() && int.bytes().all(|c| c.is_ascii_digit()));
        assert!(frac.len() == 2 && frac.bytes().all(|c| c.is_ascii_digit()));
    }
    head
}

#[test]
fn usage_errors() {
    assert_eq!(result(run(&["-x"])), fail("invalid option -- 'x'"));
    assert_eq!(
        result(run(&["--foo", "--help"])),
        fail("unrecognized option '--foo'")
    );
    assert_eq!(
        result(run(&["--help=x"])),
        fail("option '--help' doesn't allow an argument")
    );
    assert_eq!(result(run(&["a", "b", "c"])), fail("extra operand 'b'"));
    assert_eq!(
        result(run(&["--", "a", "--help"])),
        fail("extra operand '--help'")
    );
    // POSIXLY_CORRECT なら最初のオペランドで解析を止める
    assert_eq!(
        result(run_env(&["a", "--help"], true)),
        fail("extra operand '--help'")
    );
}

#[test]
fn help_and_version() {
    // 最初に現れたオプションで決まる (GNU の parse_gnu_standard_options_only)
    let (out, err, code) = result(run(&["a", "--help", "--foo"]));
    assert!(out.starts_with(
        "Usage: uptime [OPTION]... [FILE]\n\
         Print the current time, the length of time the system has been up,\n"
    ));
    assert!(out.contains("      --help        display this help and exit\n"));
    assert_eq!((err.as_str(), code), ("", 0));
    let (out, _, code) = result(run(&["--v"]));
    assert!(out.starts_with("uptime (fast-shell) "));
    assert_eq!(code, 0);
}

/// 既定の utmp を読む場合は、起動時刻の記録が無くても推定した起動時刻で表示する。
#[test]
fn default_file() {
    let (out, err, code) = result(run(&[]));
    assert_eq!((err.as_str(), code), ("", 0), "{out:?}");
    let rest = strip_loads(strip_clock(&out));
    assert!(rest.starts_with("up "), "{rest:?}");
    assert!(
        rest.ends_with(" user") || rest.ends_with(" users"),
        "{rest:?}"
    );
}

// macOS の utmpxname は `x` で終わらない名前を受け付けず、既定の utmpx を読む (gnulib と同じ)
#[cfg(not(target_vendor = "apple"))]
#[test]
fn unknown_boot_time() {
    // 読めないファイルは 0 件で、起動時刻が分からない (終了コード 1)
    let dir = env!("CARGO_MANIFEST_DIR");
    let (out, err, code) = result(run(&[dir]));
    assert_eq!(code, 1);
    if cfg!(target_os = "linux") {
        assert_eq!(err, "uptime: couldn't get boot time: Is a directory\n");
    } else {
        assert!(err.starts_with("uptime: couldn't get boot time"), "{err:?}");
    }
    assert_eq!(
        strip_loads(strip_clock(&out)),
        "up ???? days ??:??,  0 users"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn utmp_files() {
    use common::{temp_file, utmp_bytes, Rec};

    let now = i32::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
    )
    .unwrap();
    let rec = |ut_type, user: &'static [u8], sec| Rec {
        ut_type,
        pid: 1,
        line: b"pts/1",
        id: b"p1",
        user,
        host: b"",
        sec,
        term: 0,
        exit: 0,
    };
    let boot = |sec| rec(2, b"reboot", sec);
    let check = |tag: &str, recs: &[Rec<'_>], expected: &str| {
        let f = temp_file(tag, &utmp_bytes(recs));
        let (out, err, code) = result(run(&[f.to_str().unwrap()]));
        std::fs::remove_file(&f).unwrap();
        assert_eq!((err.as_str(), code), ("", 0), "{tag}");
        assert_eq!(strip_loads(strip_clock(&out)), expected, "{tag}");
    };
    // 30 秒の余裕を持たせて、実行中に分が変わらないようにする
    check("min", &[boot(now - 30)], "up   0:00,  0 users");
    check(
        "hours",
        &[boot(now - 30 - 5 * 3600 - 7 * 60), rec(7, b"alice", now)],
        "up   5:07,  1 user",
    );
    check(
        "day",
        &[
            boot(now - 30 - 86_400 - 23 * 3600),
            rec(7, b"a", now),
            rec(7, b"b", now),
            // 名前の空の記録・利用者のプロセス以外は数えない
            rec(7, b"", now),
            rec(8, b"c", now),
            rec(6, b"LOGIN", now),
        ],
        "up 1 day 23:00,  2 users",
    );
    // 起動時刻の記録が複数あれば最後のもの
    check(
        "days",
        &[boot(now - 86_400), boot(now - 30 - 1000 * 86_400 - 60)],
        "up 1000 days  0:01,  0 users",
    );

    // 起動時刻が無い・0・未来なら分からない (終了コード 1)
    let unknown = |tag: &str, recs: &[Rec<'_>], users: &str, msg: &str| {
        let f = temp_file(tag, &utmp_bytes(recs));
        let (out, err, code) = result(run(&[f.to_str().unwrap()]));
        std::fs::remove_file(&f).unwrap();
        assert_eq!((err.as_str(), code), (msg, 1), "{tag}");
        assert_eq!(
            strip_loads(strip_clock(&out)),
            format!("up ???? days ??:??,  {users}"),
            "{tag}"
        );
    };
    let msg = "uptime: couldn't get boot time\n";
    unknown("none", &[rec(7, b"a", now)], "1 user", msg);
    unknown("zero", &[boot(0)], "0 users", msg);
    unknown("empty", &[], "0 users", msg);
    // 起動時刻が未来なら、メッセージは出さずに ???? にする
    unknown("future", &[boot(now + 3600)], "0 users", "");

    // 存在しないファイルは open の errno を添える
    let missing = std::env::temp_dir().join(format!("fsh-uptime-missing-{}", std::process::id()));
    let (out, err, code) = result(run(&[missing.to_str().unwrap()]));
    assert_eq!(
        (err.as_str(), code),
        (
            "uptime: couldn't get boot time: No such file or directory\n",
            1
        )
    );
    assert_eq!(
        strip_loads(strip_clock(&out)),
        "up ???? days ??:??,  0 users"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    let out = Command::new(BIN)
        .env("LC_ALL", "C")
        .stdout(std::fs::File::create("/dev/full").unwrap())
        .output()
        .unwrap();
    assert_eq!(
        (
            String::from_utf8(out.stderr).unwrap().as_str(),
            out.status.code()
        ),
        ("uptime: write error: No space left on device\n", Some(1))
    );
}
