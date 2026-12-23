//! `uptime`: 現在時刻・起動してからの時間・ユーザー数・ロードアベレージを表示する
//! (GNU coreutils 9.4 の `uptime.c`)。

use std::ffi::{OsStr, OsString};
use std::io;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::io_error_message;
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;

use crate::sys::{self, LocalTime};
use crate::utmp;
use crate::Stdout;

const PROG: &str = "uptime";

/// ヘルプの説明の後半。Linux では D 状態のプロセスについての注記が付く (GNU の `#ifdef __linux__`)。
#[cfg(target_os = "linux")]
const HELP_LOAD_NOTE: &str = "  Processes in
an uninterruptible sleep state also contribute to the load average.
";
/// ヘルプの説明の後半 (Linux 以外)。
#[cfg(not(target_os = "linux"))]
const HELP_LOAD_NOTE: &str = "\n";

fn help() -> String {
    format!(
        "\
Usage: uptime [OPTION]... [FILE]
Print the current time, the length of time the system has been up,
the number of users on the system, and the average number of jobs
in the run queue over the last 1, 5 and 15 minutes.{}\
If FILE is not specified, use {}.  {} as FILE is common.

{}{}",
        HELP_LOAD_NOTE,
        utmp::UTMP_FILE,
        utmp::WTMP_FILE,
        crate::HELP_VERSION,
        crate::HELP_FOOTER
    )
}

#[derive(Debug, PartialEq, Eq)]
enum Command {
    /// 読むファイル (`None` は既定のファイル)。
    Run(Option<OsString>),
    Help,
    Version,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Help,
    Version,
}

const LONG_OPTS: [LongOpt<Opt>; 2] = [
    LongOpt {
        name: "help",
        has_arg: HasArg::No,
        id: Opt::Help,
    },
    LongOpt {
        name: "version",
        has_arg: HasArg::No,
        id: Opt::Version,
    },
];

/// 引数を解析する (GNU の `parse_gnu_standard_options_only`)。
///
/// `getopt_long` を 1 回だけ呼ぶので、最初に現れたオプションで結果が決まる。
fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let shorts: &[ShortOpt<Opt>] = &[];
    let mut operands = Vec::new();
    for arg in Parser::new(args, shorts, &LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(s) => operands.push(s),
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    match operands.len() {
        0 => Ok(Command::Run(None)),
        1 => Ok(Command::Run(operands.pop())),
        _ => Err(UsageError(format!(
            "extra operand {}",
            locale_quote_bytes(&osstr::to_bytes(&operands[1]), utf8)
        ))),
    }
}

/// 表示する内容 (時刻に依存する部分を外から与えてテストできるようにする)。
struct Report<'a> {
    /// 現在時刻の地方時 (分解できなければ `None`)。
    now_tm: Option<LocalTime>,
    /// 現在時刻 (UNIX 時刻の秒)。
    now: i64,
    /// 起動時刻 (分からなければ 0。GNU と同じく 0 は「分からない」として扱う)。
    boot_time: i64,
    /// 利用者の記録の数。
    users: usize,
    /// ロードアベレージ (`getloadavg` が `-1` なら `None`)。
    loads: Option<&'a [f64]>,
    /// `LC_NUMERIC` の小数点。
    decimal_point: &'a [u8],
}

impl Report<'_> {
    /// 1 行を組み立てる (GNU の `print_uptime` の出力)。何かを表示できなければ `false` も返す。
    fn render(&self) -> (Vec<u8>, bool) {
        let mut ok = true;
        let mut s = String::with_capacity(80);
        match &self.now_tm {
            Some(tm) => s.push_str(&format!(" {:02}:{:02}:{:02}  ", tm.hour, tm.min, tm.sec)),
            None => {
                s.push_str(" ??:????  ");
                ok = false;
            }
        }
        match self.uptime() {
            Some(up) => {
                let days = up / 86400;
                let hours = up % 86400 / 3600;
                let mins = up % 86400 % 3600 / 60;
                if days > 0 {
                    // ngettext (翻訳なし) は 1 だけを単数にする
                    let unit = if days == 1 { "day" } else { "days" };
                    s.push_str(&format!("up {days} {unit} {hours:2}:{mins:02},  "));
                } else {
                    s.push_str(&format!("up  {hours:2}:{mins:02},  "));
                }
            }
            None => {
                s.push_str("up ???? days ??:??,  ");
                ok = false;
            }
        }
        let unit = if self.users == 1 { "user" } else { "users" };
        s.push_str(&format!("{} {unit}", self.users));
        let mut out = s.into_bytes();
        match self.loads {
            None => out.push(b'\n'),
            Some(loads) => {
                for (i, avg) in loads.iter().take(3).enumerate() {
                    out.extend_from_slice(if i == 0 { b",  load average: " } else { b", " });
                    self.push_fixed2(&mut out, *avg);
                }
                // getloadavg が 0 を返したら改行も出さない (GNU と同じ)
                if !loads.is_empty() {
                    out.push(b'\n');
                }
            }
        }
        (out, ok)
    }

    /// 起動してからの秒数。分からない・負・桁あふれなら `None`。
    fn uptime(&self) -> Option<i64> {
        if self.boot_time == 0 {
            return None;
        }
        self.now.checked_sub(self.boot_time).filter(|&up| up >= 0)
    }

    /// `printf ("%.2f")` と同じく小数点以下 2 桁で書く (偶数への丸め。小数点はロケールに従う)。
    fn push_fixed2(&self, out: &mut Vec<u8>, v: f64) {
        let s = format!("{v:.2}");
        match s.find('.') {
            Some(i) if self.decimal_point != b"." => {
                out.extend_from_slice(&s.as_bytes()[..i]);
                out.extend_from_slice(self.decimal_point);
                out.extend_from_slice(&s.as_bytes()[i + 1..]);
            }
            _ => out.extend_from_slice(s.as_bytes()),
        }
    }
}

/// uptime の本体 (GNU の `uptime`・`print_uptime`)。終了コードを返す。
fn uptime(file: Option<&OsStr>, locale_errno: i32) -> i32 {
    let (name, options) = match file {
        None => (OsStr::new(utmp::UTMP_FILE), utmp::CHECK_PIDS),
        Some(f) => (f, 0),
    };
    let mut buf = Vec::new();
    let Ok((entries, read_errno)) = utmp::read_utmp_errno(name, &mut buf, options) else {
        return crate::no_memory(PROG);
    };
    let users = entries.iter().filter(|u| u.is_user_process()).count();
    // GNU と同じく、最後の起動時刻の記録を使う
    #[cfg_attr(not(windows), expect(unused_mut, reason = "Windows でだけ補う"))]
    let mut boot_time = entries
        .iter()
        .rev()
        .find(|u| u.ut_type == utmp::BOOT_TIME)
        .map_or(0, |u| u.sec);
    let now = sys::now();
    // Windows には utmp が無いので、既定のファイルなら起動してからの時間で補う
    // (gnulib は C:\pagefile.sys の更新時刻を使う)
    #[cfg(windows)]
    if boot_time == 0 && file.is_none() {
        boot_time = sys::boot_time_from_tick_count(now).unwrap_or(0);
    }

    let mut status = 0;
    if boot_time == 0 {
        // glibc の getutxent はエラーにしないが errno は残る。読み込みでエラーが無ければ
        // setlocale の後の errno のまま
        let errno = read_errno.unwrap_or(locale_errno);
        if errno == 0 {
            fsh_common::report_error(PROG, "couldn't get boot time");
        } else {
            let e = io::Error::from_raw_os_error(errno);
            fsh_common::report_error(
                PROG,
                format!("couldn't get boot time: {}", io_error_message(&e)),
            );
        }
        status = 1;
    }

    let loads = sys::loadavg();
    let decimal_point = sys::decimal_point();
    let report = Report {
        now_tm: sys::local_now(now),
        now,
        boot_time,
        users,
        loads: loads.as_deref(),
        decimal_point: &decimal_point,
    };
    let (line, ok) = report.render();
    if !ok {
        status = 1;
    }
    let mut out = Stdout::new(PROG);
    out.write(&line);
    out.close().max(status)
}

/// uptime のコマンド本体。終了コードを返す。
pub fn run_uptime() -> i32 {
    let (posixly_correct, args) = crate::start();
    // GNU と同じく最初に setlocale を呼ぶ (その後の errno を起動時刻のエラーの表示に使う)
    let locale_errno = sys::setlocale_errno();
    sys::tzset();
    match parse(args, posixly_correct, crate::utf8_locale()) {
        Ok(Command::Help) => crate::print_text(PROG, help().as_bytes()),
        Ok(Command::Version) => crate::print_text(PROG, crate::version_text(PROG).as_bytes()),
        Ok(Command::Run(file)) => uptime(file.as_deref(), locale_errno),
        Err(e) => crate::usage_error(PROG, &e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str], posixly_correct: bool) -> Result<Command, UsageError> {
        parse(args.iter().map(OsString::from), posixly_correct, false)
    }

    #[test]
    fn operands() {
        assert_eq!(run(&[], false), Ok(Command::Run(None)));
        assert_eq!(run(&["f"], false), Ok(Command::Run(Some("f".into()))));
        assert_eq!(run(&["--", "-"], false), Ok(Command::Run(Some("-".into()))));
        assert_eq!(
            run(&["a", "b", "c"], false),
            Err(UsageError("extra operand 'b'".into()))
        );
        assert_eq!(run(&["a", "--help"], false), Ok(Command::Help));
        assert_eq!(
            run(&["a", "--help"], true),
            Err(UsageError("extra operand '--help'".into()))
        );
    }

    fn tm(hour: i32, min: i32, sec: i32) -> Option<LocalTime> {
        Some(LocalTime {
            year: 2023,
            mon: 10,
            mday: 14,
            hour,
            min,
            sec,
        })
    }

    fn render(report: &Report<'_>) -> (String, bool) {
        let (line, ok) = report.render();
        (String::from_utf8(line).unwrap(), ok)
    }

    #[test]
    fn formats() {
        let loads = [0.125, 1.0, 12.345];
        let mut r = Report {
            now_tm: tm(9, 5, 7),
            now: 1_000_000,
            boot_time: 1_000_000 - 59,
            users: 0,
            loads: Some(&loads),
            decimal_point: b".",
        };
        assert_eq!(
            render(&r),
            (
                " 09:05:07  up   0:00,  0 users,  load average: 0.12, 1.00, 12.35\n".into(),
                true
            )
        );
        r.boot_time = 1_000_000 - 86_400 - 3 * 3600 - 7 * 60;
        r.users = 1;
        r.decimal_point = b",";
        assert_eq!(
            render(&r).0,
            " 09:05:07  up 1 day  3:07,  1 user,  load average: 0,12, 1,00, 12,35\n"
        );
        r.boot_time = 1_000_000 - 3 * 86_400 - 23 * 3600;
        r.users = 2;
        r.loads = Some(&loads[..1]);
        assert_eq!(
            render(&r).0,
            " 09:05:07  up 3 days 23:00,  2 users,  load average: 0,12\n"
        );
        r.loads = Some(&[]);
        assert_eq!(render(&r).0, " 09:05:07  up 3 days 23:00,  2 users");
        r.loads = None;
        r.boot_time = 0;
        r.now_tm = None;
        assert_eq!(
            render(&r),
            (" ??:????  up ???? days ??:??,  2 users\n".into(), false)
        );
        // 起動時刻が未来
        r.boot_time = r.now + 1;
        assert_eq!(render(&r).0, " ??:????  up ???? days ??:??,  2 users\n");
        r.boot_time = i64::MIN;
        assert_eq!(render(&r).0, " ??:????  up ???? days ??:??,  2 users\n");
    }
}
