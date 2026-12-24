//! `date` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `date` の出力 (`LC_ALL=C`) に合わせている。現在時刻に依存しない
//! よう、時刻は `-d` で与える。IANA のタイムゾーン名を使うテストは Unix だけで行う。時計を設定する
//! `-s` は root では実行しない。

use std::path::Path;
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_date");

fn date(args: &[&str], tz: &str, stdin: &[u8]) -> Output {
    use std::io::Write;
    let mut child = Command::new(BIN)
        .args(args)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", "C")
        .env("TZ", tz)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    child.wait_with_output().unwrap()
}

/// IANA のタイムゾーンのデータが無いか (あればそのテストを飛ばす)。
fn zoneinfo_missing(tz: &str) -> bool {
    cfg!(unix)
        && tz.contains('/')
        && !tz.contains(',')
        && !Path::new("/usr/share/zoneinfo")
            .join(tz.trim_start_matches(':'))
            .exists()
}

/// 標準出力・標準エラー・終了コードを確かめる。
#[expect(clippy::disallowed_macros, reason = "テストで省いた確認を表示する")]
fn check(args: &[&str], tz: &str, stdout: &[u8], stderr: &[u8], code: i32) {
    if zoneinfo_missing(tz) {
        eprintln!("skip: no zoneinfo for {tz}");
        return;
    }
    let out = date(args, tz, b"");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(stdout),
        "{args:?}"
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(stderr),
        "{args:?}"
    );
    assert_eq!(out.status.code(), Some(code), "{args:?}");
}

fn is_root() -> bool {
    #[cfg(unix)]
    {
        // SAFETY: geteuid は常に成功する。
        unsafe { libc::geteuid() == 0 }
    }
    #[cfg(not(unix))]
    {
        false
    }
}

#[cfg(unix)]
#[test]
fn basic_epoch() {
    check(
        &["-d", "@1700000000"],
        "Asia/Tokyo",
        b"Wed Nov 15 07:13:20 JST 2023\n",
        b"",
        0,
    );
}

#[test]
fn utc_rfc_email() {
    check(
        &["-u", "-d", "@1700000000", "-R"],
        "Asia/Tokyo",
        b"Tue, 14 Nov 2023 22:13:20 +0000\n",
        b"",
        0,
    );
}

#[cfg(unix)]
#[test]
fn rfc3339_ns() {
    check(
        &["-d", "@1700000000.123456789", "--rfc-3339=ns"],
        "Asia/Tokyo",
        b"2023-11-15 07:13:20.123456789+09:00\n",
        b"",
        0,
    );
}

#[cfg(unix)]
#[test]
fn rfc3339_seconds() {
    check(
        &["-d", "@1700000000", "--rfc-3339=seconds"],
        "America/New_York",
        b"2023-11-14 17:13:20-05:00\n",
        b"",
        0,
    );
}

#[test]
fn rfc3339_date() {
    check(
        &["-d", "@1700000000", "--rfc-3339=date"],
        "UTC0",
        b"2023-11-14\n",
        b"",
        0,
    );
}

#[cfg(unix)]
#[test]
fn iso_default() {
    check(
        &["-d", "@1700000000", "-I"],
        "Asia/Tokyo",
        b"2023-11-15\n",
        b"",
        0,
    );
}

#[cfg(unix)]
#[test]
fn iso_seconds() {
    check(
        &["-d", "@1700000000", "-Iseconds"],
        "Asia/Kathmandu",
        b"2023-11-15T03:58:20+05:45\n",
        b"",
        0,
    );
}

#[cfg(unix)]
#[test]
fn iso_ns() {
    check(
        &["-d", "@1700000000.5", "--iso-8601=ns"],
        "Asia/Tokyo",
        b"2023-11-15T07:13:20,500000000+09:00\n",
        b"",
        0,
    );
}

#[cfg(unix)]
#[test]
fn iso_hours() {
    check(
        &["-d", "@1700000000", "-Ihours"],
        "Asia/Tokyo",
        b"2023-11-15T07+09:00\n",
        b"",
        0,
    );
}

#[cfg(unix)]
#[test]
fn iso_minutes() {
    check(
        &["-d", "@1700000000", "-Iminutes"],
        "Asia/Tokyo",
        b"2023-11-15T07:13+09:00\n",
        b"",
        0,
    );
}

#[cfg(unix)]
#[test]
fn format_flags() {
    check(
        &[
            "-d",
            "@1700000000.000123",
            "+%-d|%_H|%^a|%#Z|%:z|%::z|%:::z|%N|%3N|%q|%+6Y|%10F|%s",
        ],
        "America/St_Johns",
        b"14|18|TUE|nst|-03:30|-03:30:00|-03:30|000123000|000|4|+02023|2023-11-14|1700000000\n",
        b"",
        0,
    );
}

/// `%-N` は時計の分解能の桁数になる (Linux は 1 ナノ秒なので 9 桁。macOS は 1 マイクロ秒で 6 桁)。
#[cfg(target_os = "linux")]
#[test]
fn format_resolution_nanoseconds() {
    check(
        &["-d", "@1700000000.000123", "+%-N"],
        "UTC0",
        b"000123000\n",
        b"",
        0,
    );
}

#[test]
fn format_week() {
    check(
        &["-d", "2021-01-03", "+%U %W %V %G %g %j %u %w"],
        "UTC0",
        b"01 00 53 2020 20 003 7 0\n",
        b"",
        0,
    );
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
fn format_bad() {
    check(
        &["-d", "@0", "+%5%|%Q|%:x|%E|%Od|%Ey|%"],
        "UTC0",
        b"   %5%|%Q|%:x|%E|01|70|%\n",
        b"",
        0,
    );
}

/// 32 ビットの `time_t` に収まらない日時 (i686 でも 64 ビットの `time_t` で扱う)。
#[cfg(unix)]
#[test]
fn beyond_32bit_time_t() {
    check(
        &["-d", "@3000000000", "+%F %T"],
        "UTC0",
        b"2065-01-24 05:20:00\n",
        b"",
        0,
    );
    check(
        &["-d", "2038-01-19 03:14:07 UTC +10 seconds", "+%s"],
        "UTC0",
        b"2147483657\n",
        b"",
        0,
    );
    check(
        &["-d", "1900-01-01", "+%s"],
        "UTC0",
        b"-2208988800\n",
        b"",
        0,
    );
}

#[cfg(all(target_os = "linux", target_env = "gnu", target_pointer_width = "64"))]
#[test]
fn format_negative_year() {
    check(
        &["-d", "@-62167219201", "+%Y|%C|%y|%G|%c"],
        "UTC0",
        b"-001|-0|01|-001|Fri Dec 31 23:59:59 -1\n",
        b"",
        0,
    );
}

#[cfg(unix)]
#[test]
fn dst_gap() {
    check(
        &["-d", "2024-03-10 02:30"],
        "America/New_York",
        b"",
        b"date: invalid date '2024-03-10 02:30'\n",
        1,
    );
}

#[cfg(unix)]
#[test]
fn dst_overlap() {
    check(
        &["-d", "2024-11-03 01:30 EDT", "+%F %T %Z"],
        "America/New_York",
        b"2024-11-03 01:30:00 EDT\n",
        b"",
        0,
    );
}

#[cfg(unix)]
#[test]
fn tz_in_string() {
    if zoneinfo_missing("Asia/Tokyo") {
        return;
    }
    check(
        &["-d", "TZ=\"Asia/Tokyo\" 2024-01-01 09:00", "+%F %T %Z"],
        "UTC0",
        b"2024-01-01 00:00:00 UTC\n",
        b"",
        0,
    );
}

#[test]
fn relative_month() {
    check(
        &["-d", "2024-01-31 +1 month", "+%F"],
        "UTC0",
        b"2024-03-02\n",
        b"",
        0,
    );
}

#[test]
fn relative_ago() {
    check(
        &["-d", "2024-01-01 12:00 2 days ago", "+%F %T"],
        "UTC0",
        b"2023-12-30 12:00:00\n",
        b"",
        0,
    );
}

#[test]
fn zone_offset() {
    check(
        &["-d", "2024-01-01T12:00:00.5-05:30", "+%s.%N"],
        "UTC0",
        b"1704130200.500000000\n",
        b"",
        0,
    );
}

#[test]
fn zone_name() {
    check(
        &["-d", "2024-01-01 12:00 JST", "+%s"],
        "UTC0",
        b"1704078000\n",
        b"",
        0,
    );
}

#[test]
fn posix_style_numbers() {
    check(
        &["-d", "20240101 1230", "+%F %T"],
        "UTC0",
        b"2024-01-01 12:30:00\n",
        b"",
        0,
    );
}

#[test]
fn invalid_date() {
    check(
        &["-d", "bogus"],
        "UTC0",
        b"",
        b"date: invalid date 'bogus'\n",
        1,
    );
}

#[cfg(all(target_os = "linux", target_env = "gnu", target_pointer_width = "64"))]
#[test]
fn out_of_range() {
    check(
        &["-d", "@99999999999999999"],
        "UTC0",
        b"",
        b"date: time '99999999999999999' is out of range\n",
        1,
    );
}

#[test]
fn debug() {
    check(&["--debug", "-d", "2024-01-01 12:00 +1 day"], "UTC0", b"Tue Jan  2 11:00:00 UTC 2024\n", b"date: parsed date part: (Y-M-D) 2024-01-01\ndate: parsed time part: 12:00:00 UTC+01\ndate: parsed relative part: +1 day(s)\ndate: input timezone: parsed date/time string (+01)\ndate: using specified time as starting value: '12:00:00'\ndate: starting date/time: '(Y-M-D) 2024-01-01 12:00:00 TZ=+01'\ndate: after date adjustment (+0 years, +0 months, +1 days),\ndate:     new date/time = '(Y-M-D) 2024-01-02 12:00:00 TZ=+01'\ndate: '(Y-M-D) 2024-01-02 12:00:00 TZ=+01' = 1704193200 epoch-seconds\ndate: timezone: Universal Time\ndate: final: 1704193200.000000000 (epoch-seconds)\ndate: final: (Y-M-D) 2024-01-02 11:00:00 (UTC)\ndate: final: (Y-M-D) 2024-01-02 11:00:00 (UTC+00)\ndate: output format: '%a %b %e %H:%M:%S %Z %Y'\n", 0);
}

#[test]
fn lacks_plus() {
    check(&["-d", "now", "x"], "UTC0", b"", b"date: the argument 'x' lacks a leading '+';\nwhen using an option to specify date(s), any non-option\nargument must be a format string beginning with '+'\nTry 'date --help' for more information.\n", 1);
}

#[test]
fn extra_operand() {
    check(
        &["+%s", "x"],
        "UTC0",
        b"",
        b"date: extra operand 'x'\nTry 'date --help' for more information.\n",
        1,
    );
}

#[test]
fn multiple_formats() {
    check(
        &["-R", "-I"],
        "UTC0",
        b"",
        b"date: multiple output formats specified\n",
        1,
    );
}

#[test]
fn exclusive() {
    check(&["-d", "now", "--resolution"], "UTC0", b"", b"date: the options to specify dates for printing are mutually exclusive\nTry 'date --help' for more information.\n", 1);
}

#[test]
fn print_and_set() {
    if is_root() {
        // root では時計を設定し得る -s を実行しない
        return;
    }
    check(&["-s", "now", "-d", "now"], "UTC0", b"", b"date: the options to print and set the time may not be used together\nTry 'date --help' for more information.\n", 1);
}

#[test]
fn bad_iso_arg() {
    check(&["--iso-8601=x"], "UTC0", b"", b"date: invalid argument 'x' for '--iso-8601'\nValid arguments are:\n  - 'hours'\n  - 'minutes'\n  - 'date'\n  - 'seconds'\n  - 'ns'\nTry 'date --help' for more information.\n", 1);
}

#[test]
fn bad_rfc3339_arg() {
    check(&["--rfc-3339=hours"], "UTC0", b"", b"date: invalid argument 'hours' for '--rfc-3339'\nValid arguments are:\n  - 'date'\n  - 'seconds'\n  - 'ns'\nTry 'date --help' for more information.\n", 1);
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
fn resolution() {
    check(&["--resolution"], "UTC0", b"0.000000001\n", b"", 0);
}

#[test]
fn rfc_ambiguous() {
    check(&["--rfc"], "UTC0", b"", b"date: option '--rfc' is ambiguous; possibilities: '--rfc-email' '--rfc-3339'\nTry 'date --help' for more information.\n", 1);
}

#[test]
fn two_digit_year() {
    check(&["-d", "1/2/70", "+%F"], "UTC0", b"1970-01-02\n", b"", 0);
    check(&["-d", "1/2/30", "+%F"], "UTC0", b"2030-01-02\n", b"", 0);
}

/// 1969 年 (69 は 19xx)。Windows の UCRT は 1970 年より前を変換できない。
#[cfg(unix)]
#[test]
fn two_digit_year_1969() {
    check(&["-d", "1/2/69", "+%F"], "UTC0", b"1969-01-02\n", b"", 0);
}

/// Windows では 1970 年より前の日時は解釈できない (README の「プラットフォームごとの扱い」)。
#[cfg(windows)]
#[test]
fn before_1970_on_windows() {
    check(
        &["-d", "1/2/69", "+%F"],
        "UTC0",
        b"",
        b"date: invalid date '1/2/69'\n",
        1,
    );
}

#[test]
fn military_zone() {
    check(
        &["-d", "2024-01-01 12:00 Z", "+%s"],
        "UTC0",
        b"1704110400\n",
        b"",
        0,
    );
}

#[cfg(unix)]
#[test]
fn posix_tz_string() {
    check(
        &["-d", "@1720000000", "+%F %T %Z %z"],
        "EST5EDT,M3.2.0,M11.1.0",
        b"2024-07-03 05:46:40 EDT -0400\n",
        b"",
        0,
    );
}

#[cfg(unix)]
#[test]
fn lord_howe() {
    check(
        &["-d", "@1720000000", "+%F %T %Z %:::z"],
        "Australia/Lord_Howe",
        b"2024-07-03 20:16:40 +1030 +10:30\n",
        b"",
        0,
    );
}

#[test]
fn batch_file() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("date-batch");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("dates");
    std::fs::write(&f, b"2024-01-01\nbad date\n@0\n@5\0junk\nbad\0y").unwrap();
    let out = date(&["-f", f.to_str().unwrap(), "+%s"], "UTC0", b"");
    assert_eq!(out.stdout, b"1704067200\n0\n5\n");
    assert_eq!(
        out.stderr,
        b"date: invalid date 'bad date'\ndate: invalid date 'bad'\n"
    );
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn batch_stdin() {
    // 空行は今日の 0 時 (GNU と同じく "0" と同じ扱い) なので +%F で比べない
    let out = date(&["-f", "-", "+%s"], "UTC0", b"@1\nbad\n@2");
    assert_eq!(out.stdout, b"1\n2\n");
    assert_eq!(out.stderr, b"date: invalid date 'bad'\n");
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn batch_missing_file() {
    let out = date(&["-f", "/nonexistent/x"], "UTC0", b"");
    assert_eq!(out.stdout, b"");
    assert!(
        out.stderr.starts_with(b"date: /nonexistent/x: "),
        "{:?}",
        out.stderr
    );
    assert_eq!(out.status.code(), Some(1));
}

#[cfg(unix)]
#[test]
fn reference_file() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("date-ref");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("ref");
    std::fs::write(&f, "").unwrap();
    let t = std::time::UNIX_EPOCH + std::time::Duration::new(1_234_567_890, 123_456_789);
    std::fs::File::options()
        .write(true)
        .open(&f)
        .unwrap()
        .set_modified(t)
        .unwrap();
    let out = date(&["-r", f.to_str().unwrap(), "+%s.%N"], "UTC0", b"");
    assert_eq!(out.stdout, b"1234567890.123456789\n");
    let missing = dir.join("missing");
    let out = date(&["-r", missing.to_str().unwrap()], "UTC0", b"");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        format!("date: {}: No such file or directory\n", missing.display())
    );
    assert_eq!(out.status.code(), Some(1));
}

#[cfg(unix)]
#[test]
fn set_without_permission() {
    if is_root() {
        // root では実際に時計が変わってしまうため実行しない
        return;
    }
    let out = date(&["-s", "@0", "+%s"], "UTC0", b"");
    assert_eq!(out.stdout, b"0\n");
    assert_eq!(
        out.stderr,
        b"date: cannot set date: Operation not permitted\n"
    );
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn posix_operand_invalid() {
    // 不正な MMDDhhmm は時計を設定する前に失敗する
    if is_root() {
        return;
    }
    check(
        &["13011230"],
        "UTC0",
        b"",
        b"date: invalid date '13011230'\n",
        1,
    );
}

#[test]
fn help_and_version() {
    fsh_testutil::assert_help(BIN, &["--help"], "Usage: date [OPTION]... [+FORMAT]\n");
    fsh_testutil::assert_version(BIN, &["--version"], "date");
}

/// 書き込みに失敗しても `-f` の解釈は最後まで続け、最後のエラーメッセージの後に出力が無ければ
/// `write error` に理由を付けない (GNU と同じ)。
#[cfg(target_os = "linux")]
#[test]
fn batch_write_error() {
    use std::io::Write;
    let run = |input: &[u8]| {
        let mut child = Command::new(BIN)
            .args(["-f", "-"])
            .env("LC_ALL", "C")
            .env("TZ", "UTC0")
            .stdin(Stdio::piped())
            .stdout(fsh_testutil::dev_full())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        child.wait_with_output().unwrap()
    };
    let out = run(b"@0\nbad\nbad2\n@5\nbad3\n");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "date: invalid date 'bad'\ndate: invalid date 'bad2'\ndate: invalid date 'bad3'\ndate: write error\n"
    );
    assert_eq!(out.status.code(), Some(1));
    let out = run(b"@0\nbad\n@5\n");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "date: invalid date 'bad'\ndate: write error: No space left on device\n"
    );
    assert_eq!(out.status.code(), Some(1));
}

/// `-f` の行の間で使い回す変換の結果と作業領域が、異なる TZ・同じ時刻・解釈できない行が混ざっても
/// 影響しない。
#[cfg(unix)]
#[test]
fn file_reuses_state_between_lines() {
    let input = b"2024-01-02 03:04:05\n\
        TZ=\"EST5EDT,M3.2.0,M11.1.0\" 2024-07-01 12:00\n\
        @1700000000\n\
        @1700000000\n\
        2023-11-14 22:13:20 UTC\n\
        TZ=\"<LONGERTHANTHEINLINEBUFFER>-1\" 2024-01-01\n\
        2024-02-30\n\
        2024-03-31 a.m.\n\
        17-JUN-1992 12:00 +0900 3 days ago\n";
    let invalid = "date: invalid date '2024-02-30'\ndate: invalid date '2024-03-31 a.m.'\n";
    let cases = [
        (
            "<+09>-9",
            "2024-01-02 03:04:05 +09 1704132245\n\
             2024-07-02 01:00:00 +09 1719849600\n\
             2023-11-15 07:13:20 +09 1700000000\n\
             2023-11-15 07:13:20 +09 1700000000\n\
             2023-11-15 07:13:20 +09 1700000000\n\
             2024-01-01 08:00:00 +09 1704063600\n\
             1992-06-14 12:00:00 +09 708490800\n",
        ),
        (
            "<LONGERTHANTHEINLINEBUFFER>-1",
            "2024-01-02 03:04:05 LONGERTHANTHEINLINEBUFFER 1704161045\n\
             2024-07-01 17:00:00 LONGERTHANTHEINLINEBUFFER 1719849600\n\
             2023-11-14 23:13:20 LONGERTHANTHEINLINEBUFFER 1700000000\n\
             2023-11-14 23:13:20 LONGERTHANTHEINLINEBUFFER 1700000000\n\
             2023-11-14 23:13:20 LONGERTHANTHEINLINEBUFFER 1700000000\n\
             2024-01-01 00:00:00 LONGERTHANTHEINLINEBUFFER 1704063600\n\
             1992-06-14 04:00:00 LONGERTHANTHEINLINEBUFFER 708490800\n",
        ),
    ];
    for (tz, want) in cases {
        let out = date(&["-f", "-", "+%F %T %Z %s"], tz, input);
        assert_eq!(String::from_utf8_lossy(&out.stdout), want);
        assert_eq!(String::from_utf8_lossy(&out.stderr), invalid);
        assert_eq!(out.status.code(), Some(1));
    }
}

/// `-f` の行の間で使い回す変換の結果が、夏時間のある TZ の境目の前後と、時刻が重なる 1 時間でも正しい。
#[cfg(unix)]
#[test]
fn file_reuses_state_around_dst() {
    let input = b"2024-03-10 01:59:59\n\
        2024-03-10 03:00:00\n\
        2024-11-03 01:30 EDT\n\
        2024-11-03 01:30 EST\n\
        2024-11-03 01:30 EDT\n\
        2024-07-01 12:00\n\
        2024-07-01 12:00\n\
        2024-01-01 12:00\n";
    let out = date(
        &["-f", "-", "+%F %T %Z %z %s"],
        "EST5EDT,M3.2.0,M11.1.0",
        input,
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "2024-03-10 01:59:59 EST -0500 1710053999\n\
         2024-03-10 03:00:00 EDT -0400 1710054000\n\
         2024-11-03 01:30:00 EDT -0400 1730611800\n\
         2024-11-03 01:30:00 EST -0500 1730615400\n\
         2024-11-03 01:30:00 EDT -0400 1730611800\n\
         2024-07-01 12:00:00 EDT -0400 1719849600\n\
         2024-07-01 12:00:00 EDT -0400 1719849600\n\
         2024-01-01 12:00:00 EST -0500 1704128400\n"
    );
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    assert_eq!(out.status.code(), Some(0));
}

/// 標準入力を閉じるときのエラーを、GNU と同じ場合にだけ報告する。
#[test]
fn stdin_close_error() {
    let dir = fsh_testutil::fresh_dir(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("stdin_close_error"),
    );
    let cases: &[(&[&str], &str, i32, &str)] = &[(
        &["-u", "-f", "-", "+%s"],
        "@1\n",
        1,
        "date: 'standard input': Input/output error\n",
    )];
    for &(args, input, code, stderr) in cases {
        let Some(r) = fsh_testutil::run_with_stdin_close_failure(BIN, args, &dir, input) else {
            return;
        };
        assert_eq!(
            (r.code, r.stderr.as_str()),
            (Some(code), stderr),
            "{args:?}"
        );
    }
}
