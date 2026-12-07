//! `date`: 日時を表示・設定する (GNU coreutils 互換)。
//!
//! 起動時間を短くするため、Rust の標準の起動処理 (`lang_start`) を省いて `#![no_main]` で
//! C の `main` を直接定義する (`true` と同じ。理由は true の README を参照)。

#![cfg_attr(not(test), no_main)]

// `#![no_main]` のとき std が引数を受け取れるのは、glibc の Linux (`.init_array`) と
// Apple (`_NSGetArgv`) と Windows (`GetCommandLineW`) だけ。それ以外の Unix (musl の Linux 等) では
// `args_os()` が黙って空になるため、ビルドを止める
#[cfg(all(
    unix,
    not(target_vendor = "apple"),
    not(all(target_os = "linux", target_env = "gnu"))
))]
compile_error!("#![no_main] で引数を受け取れるのは glibc の Linux・Apple・Windows だけ");

mod args;
mod parse_datetime;
mod posixtm;
mod strftime;
#[cfg(unix)]
#[path = "sys_unix.rs"]
mod sys;
#[cfg(windows)]
#[path = "sys_windows.rs"]
mod sys;
mod tm;

use std::ffi::OsStr;
use std::io::{BufRead, BufReader};

use args::{ArgError, Command, Options};
use fsh_common::getopt::UsageError;
use fsh_common::out::StickyOut;
use fsh_common::quote::{locale_quote_bytes, shell_quote_os, Style};
use fsh_common::{io_error_message, is_broken_pipe, locale, osstr};
use parse_datetime::{parse_datetime2, Timespec};
use tm::{localtime_rz, Tz};

const PROG: &str = "date";

const HELP: &str = "\
Usage: date [OPTION]... [+FORMAT]
  or:  date [-u|--utc|--universal] [MMDDhhmm[[CC]YY][.ss]]
Display date and time in the given FORMAT.
With -s, or with [MMDDhhmm[[CC]YY][.ss]], set the date and time.

Mandatory arguments to long options are mandatory for short options too.
  -d, --date=STRING          display time described by STRING, not 'now'
      --debug                annotate the parsed date,
                              and warn about questionable usage to stderr
  -f, --file=DATEFILE        like --date; once for each line of DATEFILE
  -I[FMT], --iso-8601[=FMT]  output date/time in ISO 8601 format.
                               FMT='date' for date only (the default),
                               'hours', 'minutes', 'seconds', or 'ns'
                               for date and time to the indicated precision.
                               Example: 2006-08-14T02:34:56-06:00
  --resolution               output the available resolution of timestamps
                               Example: 0.000000001
  -R, --rfc-email            output date and time in RFC 5322 format.
                               Example: Mon, 14 Aug 2006 02:34:56 -0600
      --rfc-3339=FMT         output date/time in RFC 3339 format.
                               FMT='date', 'seconds', or 'ns'
                               for date and time to the indicated precision.
                               Example: 2006-08-14 02:34:56-06:00
  -r, --reference=FILE       display the last modification time of FILE
  -s, --set=STRING           set time described by STRING
  -u, --utc, --universal     print or set Coordinated Universal Time (UTC)
      --help        display this help and exit
      --version     output version information and exit

All options that specify the date to display are mutually exclusive.
I.e.: --date, --file, --reference, --resolution.

FORMAT controls the output.  Interpreted sequences are:

  %%   a literal %
  %a   locale's abbreviated weekday name (e.g., Sun)
  %A   locale's full weekday name (e.g., Sunday)
  %b   locale's abbreviated month name (e.g., Jan)
  %B   locale's full month name (e.g., January)
  %c   locale's date and time (e.g., Thu Mar  3 23:05:25 2005)
  %C   century; like %Y, except omit last two digits (e.g., 20)
  %d   day of month (e.g., 01)
  %D   date; same as %m/%d/%y
  %e   day of month, space padded; same as %_d
  %F   full date; like %+4Y-%m-%d
  %g   last two digits of year of ISO week number (see %G)
  %G   year of ISO week number (see %V); normally useful only with %V
  %h   same as %b
  %H   hour (00..23)
  %I   hour (01..12)
  %j   day of year (001..366)
  %k   hour, space padded ( 0..23); same as %_H
  %l   hour, space padded ( 1..12); same as %_I
  %m   month (01..12)
  %M   minute (00..59)
  %n   a newline
  %N   nanoseconds (000000000..999999999)
  %p   locale's equivalent of either AM or PM; blank if not known
  %P   like %p, but lower case
  %q   quarter of year (1..4)
  %r   locale's 12-hour clock time (e.g., 11:11:04 PM)
  %R   24-hour hour and minute; same as %H:%M
  %s   seconds since the Epoch (1970-01-01 00:00 UTC)
  %S   second (00..60)
  %t   a tab
  %T   time; same as %H:%M:%S
  %u   day of week (1..7); 1 is Monday
  %U   week number of year, with Sunday as first day of week (00..53)
  %V   ISO week number, with Monday as first day of week (01..53)
  %w   day of week (0..6); 0 is Sunday
  %W   week number of year, with Monday as first day of week (00..53)
  %x   locale's date representation (e.g., 12/31/99)
  %X   locale's time representation (e.g., 23:13:48)
  %y   last two digits of year (00..99)
  %Y   year
  %z   +hhmm numeric time zone (e.g., -0400)
  %:z  +hh:mm numeric time zone (e.g., -04:00)
  %::z  +hh:mm:ss numeric time zone (e.g., -04:00:00)
  %:::z  numeric time zone with : to necessary precision (e.g., -04, +05:30)
  %Z   alphabetic time zone abbreviation (e.g., EDT)

By default, date pads numeric fields with zeroes.
The following optional flags may follow '%':

  -  (hyphen) do not pad the field
  _  (underscore) pad with spaces
  0  (zero) pad with zeros
  +  pad with zeros, and put '+' before future years with >4 digits
  ^  use upper case if possible
  #  use opposite case if possible

After any flags comes an optional field width, as a decimal number;
then an optional modifier, which is either
E to use the locale's alternate representations if available, or
O to use the locale's alternate numeric symbols if available.

Examples:
Convert seconds since the Epoch (1970-01-01 UTC) to a date
  $ date --date='@2147483647'

Show the time on the west coast of the US (use tzselect(1) to find TZ)
  $ TZ='America/Los_Angeles' date

Show the local time for 9AM next Friday on the west coast of the US
  $ date --date='TZ=\"America/Los_Angeles\" 09:00 next Fri'

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// 既定の書式 (C ロケールの `_DATE_FMT`)。
const DEFAULT_FORMAT: &[u8] = b"%a %b %e %H:%M:%S %Z %Y";

/// C の `main`。標準の起動処理を経ずに呼ばれる。
#[cfg(not(test))]
#[no_mangle]
pub extern "C" fn main(
    _argc: std::ffi::c_int,
    _argv: *const *const std::ffi::c_char,
) -> std::ffi::c_int {
    run()
}

/// 今の時刻 (`gettime`)。
pub fn gettime() -> Timespec {
    use std::time::{SystemTime, UNIX_EPOCH};
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => Timespec {
            sec: d.as_secs() as i64,
            nsec: d.subsec_nanos() as i32,
        },
        // エポックより前
        Err(e) => negative(e.duration()),
    }
}

/// エポックより `d` だけ前の時刻。
fn negative(d: std::time::Duration) -> Timespec {
    let mut sec = -(d.as_secs() as i64);
    let mut nsec = d.subsec_nanos() as i32;
    if nsec != 0 {
        sec -= 1;
        nsec = 1_000_000_000 - nsec;
    }
    Timespec { sec, nsec }
}

/// 時刻の分解能 (ナノ秒。gnulib の `gettime_res`)。
fn gettime_res() -> i64 {
    fn gcd(mut a: i64, mut b: i64) -> i64 {
        while b != 0 {
            let r = a % b;
            a = b;
            b = r;
        }
        a
    }
    let hz = 1_000_000_000;
    let res = sys::clock_res();
    let mut r = if res <= 0 { hz } else { res };
    let mut earlier = Timespec { sec: 0, nsec: -1 };
    let nsamples = 32;
    let mut i = 0;
    while 1 < r && i < nsamples {
        let now = loop {
            let now = gettime();
            if now != earlier {
                break now;
            }
            i = nsamples;
        };
        earlier = now;
        if 0 < now.nsec {
            r = gcd(r, i64::from(now.nsec));
        }
        i += 1;
    }
    r
}

/// `res_width`: 分解能 `res` (ナノ秒) を失わずに表す小数部の桁数。
fn res_width(res: i64) -> u8 {
    let mut i = 9;
    let mut r: i64 = 1;
    loop {
        r *= 10;
        if r > res {
            break;
        }
        i -= 1;
    }
    i
}

/// `adjust_resolution`: 書式の `%-N` を分解能に合わせた `%9N` などにする。
fn adjust_resolution(format: &[u8]) -> Option<Vec<u8>> {
    let mut copy: Option<Vec<u8>> = None;
    let mut f = 0;
    let at = |k: usize| format.get(k).copied().unwrap_or(0);
    while f < format.len() {
        if format[f] == b'%' {
            if at(f + 1) == b'-' && at(f + 2) == b'N' {
                let c = copy.get_or_insert_with(|| format.to_vec());
                c[f + 1] = b'0' + res_width(gettime_res());
                f += 2;
            } else if at(f + 1) == b'%' {
                f += 1;
            }
        }
        f += 1;
    }
    copy
}

/// コマンド本体。終了コードを返す。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn run() -> i32 {
    fsh_common::signal::ignore_sigpipe();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let utf8 = locale::ctype_is_utf8();
    let out = match args::parse(std::env::args_os().skip(1), posixly_correct, utf8) {
        Ok(Command::Help) => HELP.as_bytes().to_vec(),
        Ok(Command::Version) => {
            format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).into_bytes()
        }
        Ok(Command::Run(opts)) => return run_date(opts, utf8),
        Err(ArgError::Usage(e)) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
        Err(ArgError::Fatal(msg)) => {
            fsh_common::report_error(PROG, msg);
            return 1;
        }
    };
    match fsh_common::write_stdout(&out) {
        Ok(()) => 0,
        Err(e) if is_broken_pipe(&e) => 0,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            1
        }
    }
}

/// 致命的なエラー (メッセージを表示して終了コード 1 で終了する)。
struct Fatal(String);

/// 実行の状態。
struct App {
    out: StickyOut,
    utf8: bool,
    debug: bool,
    /// 最初の書き込みエラー。GNU と同じく、その後も解釈とエラーメッセージの表示は続ける
    /// (書式化は省く)。
    write_err: Option<std::io::Error>,
    /// 最後にエラーメッセージの前で書き出した後に、書くはずの出力があったか。GNU では書き込みに
    /// 失敗した後もその出力はバッファに残り、終了時の `fclose` で再び失敗するため、
    /// `write error` に理由が付く (無ければ `close_stream` が errno を 0 にして理由を付けない)。
    dirty: bool,
}

impl strftime::Sink for StickyOut {
    fn put(&mut self, s: &[u8]) {
        self.write(s);
    }
    fn fill(&mut self, b: u8, n: usize) {
        if b == b' ' {
            self.spaces(n as u64);
        } else {
            let chunk = [b; 512];
            let mut n = n;
            while n > 0 {
                let k = n.min(chunk.len());
                self.write(&chunk[..k]);
                n -= k;
            }
        }
    }
}

impl App {
    /// `error (0, 0, ...)`: 溜めた出力を書き出してからエラーメッセージを表示する。
    fn error(&mut self, msg: impl std::fmt::Display) {
        if self.write_err.is_none() {
            self.out.flush();
            self.take_write_error();
            // GNU はメッセージの前の fflush で SIGPIPE を受けて終わるので、メッセージは出さない
            if self.broken_pipe() {
                return;
            }
        }
        self.dirty = false;
        fsh_common::report_error(PROG, msg);
    }

    /// 書き込みに失敗していれば、そのエラーを覚える。
    fn take_write_error(&mut self) {
        if self.write_err.is_none() && self.out.failed() {
            self.write_err = self.out.finish().err();
        }
    }

    /// 読み手が終了した (EPIPE) か。それ以上の処理をやめる。
    fn broken_pipe(&self) -> bool {
        self.write_err.as_ref().is_some_and(is_broken_pipe)
    }

    /// `quote`。
    fn quote(&self, s: &[u8]) -> String {
        locale_quote_bytes(s, self.utf8)
    }

    /// `show_date`: `when` を `format` で書式化して改行を付けて書く。
    fn show_date(&mut self, format: &[u8], when: Timespec, tz: &Tz) -> bool {
        if self.debug {
            self.error(format!("output format: {}", self.quote(format)));
        }
        match localtime_rz(Some(tz), when.sec) {
            Some(tm) => {
                let time = strftime::Time {
                    tm: &tm,
                    ns: when.nsec,
                    tz: Some(tz),
                };
                self.dirty = true;
                if self.write_err.is_none() {
                    strftime::fprintftime(&mut self.out, format, &time);
                    self.out.push(b'\n');
                    self.take_write_error();
                }
                true
            }
            None => {
                self.error(format!(
                    "time {} is out of range",
                    self.quote(when.sec.to_string().as_bytes())
                ));
                false
            }
        }
    }

    /// `batch_convert`: ファイルの各行を `-d` と同じく解釈して書く。
    fn batch_convert(
        &mut self,
        input: &OsStr,
        format: &[u8],
        tz: &Tz,
        tzstring: Option<&[u8]>,
    ) -> Result<bool, Fatal> {
        let (name, file) = if input == "-" {
            let file = fsh_common::stdin_file()
                .map_err(|e| Fatal(format!("standard input: {}", io_error_message(&e))))?;
            (OsStr::new("standard input"), file)
        } else {
            let file = std::fs::File::open(input).map_err(|e| {
                Fatal(format!(
                    "{}: {}",
                    shell_quote_os(input, Style::IfNeeded, self.utf8),
                    io_error_message(&e)
                ))
            })?;
            (input, file)
        };
        let mut reader = BufReader::with_capacity(fsh_common::IN_BUF_SIZE, file);
        let mut line = Vec::new();
        let mut ok = true;
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    return Err(Fatal(format!(
                        "{}: read error: {}",
                        shell_quote_os(name, Style::IfNeeded, self.utf8),
                        io_error_message(&e)
                    )));
                }
            }
            match parse_datetime2(&line, None, self.debug, tz, tzstring) {
                Some(when) => ok &= self.show_date(format, when, tz),
                None => {
                    let mut l: &[u8] = &line;
                    if l.last() == Some(&b'\n') {
                        l = &l[..l.len() - 1];
                    }
                    // GNU は C の文字列として最初の NUL までを表示する
                    if let Some(n) = l.iter().position(|&b| b == 0) {
                        l = &l[..n];
                    }
                    let msg = format!("invalid date {}", self.quote(l));
                    self.error(msg);
                    ok = false;
                }
            }
            if self.broken_pipe() {
                break;
            }
        }
        Ok(ok)
    }
}

/// オプションの組み合わせの誤り (`Try 'date --help'` を続ける)。
fn usage(msg: impl Into<String>) -> i32 {
    fsh_common::getopt::report_usage_error(PROG, &UsageError(msg.into()));
    1
}

/// オプションを検査して実行する。
fn run_date(opts: Options, utf8: bool) -> i32 {
    let option_specified_date = usize::from(opts.datestr.is_some())
        + usize::from(opts.batch_file.is_some())
        + usize::from(opts.reference.is_some())
        + usize::from(opts.get_resolution);
    if option_specified_date > 1 {
        return usage("the options to specify dates for printing are mutually exclusive");
    }
    let mut set_date = opts.set_datestr.is_some();
    if set_date && option_specified_date != 0 {
        return usage("the options to print and set the time may not be used together");
    }
    if opts.discarded_datestr && opts.debug {
        fsh_common::report_error(PROG, "only using last of multiple -d options");
    }
    if opts.discarded_set_datestr && opts.debug {
        fsh_common::report_error(PROG, "only using last of multiple -s options");
    }

    let mut format = opts.format.clone();
    let mut operand: Option<&OsStr> = None;
    if let Some(first) = opts.operands.first() {
        if let Some(second) = opts.operands.get(1) {
            return usage(format!(
                "extra operand {}",
                locale_quote_bytes(&osstr::to_bytes(second), utf8)
            ));
        }
        let bytes = osstr::to_bytes(first);
        if bytes.first() == Some(&b'+') {
            if format.is_some() {
                fsh_common::report_error(PROG, "multiple output formats specified");
                return 1;
            }
            format = Some(bytes[1..].to_vec());
        } else if set_date || option_specified_date != 0 {
            return usage(format!(
                "the argument {} lacks a leading '+';\n\
                 when using an option to specify date(s), any non-option\n\
                 argument must be a format string beginning with '+'",
                locale_quote_bytes(&bytes, utf8)
            ));
        } else {
            operand = Some(first);
        }
    }
    let format = format.unwrap_or_else(|| {
        if opts.get_resolution {
            b"%s.%N".to_vec()
        } else {
            DEFAULT_FORMAT.to_vec()
        }
    });
    let format = adjust_resolution(&format).unwrap_or(format);

    if opts.utc {
        // POSIX では `date -u` は TZ=UTC0 と同じ
        tm::setenv_tz(Some(b"UTC0"));
    }
    let tzstring = tm::getenv_tz();
    #[cfg(windows)]
    if tzstring.as_deref() == Some(b"") {
        // 空の TZ を UCRT の環境でも UTC にそろえる
        tm::setenv_tz(Some(b""));
    }
    let tz = Tz::new(tzstring.as_deref());

    let file = match fsh_common::stdout_file() {
        Ok(f) => f,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            return 1;
        }
    };
    let mut app = App {
        out: StickyOut::new(PROG, file),
        utf8,
        debug: opts.debug,
        write_err: None,
        dirty: false,
    };

    let result = match &opts.batch_file {
        Some(batch) => app.batch_convert(batch, &format, &tz, tzstring.as_deref()),
        None => single(
            &mut app,
            &opts,
            operand,
            &mut set_date,
            &format,
            &tz,
            tzstring.as_deref(),
        ),
    };
    let ok = match result {
        Ok(ok) => ok,
        Err(Fatal(msg)) => {
            app.error(msg);
            false
        }
    };
    let err = match app.write_err.take() {
        Some(e) => Some((e, app.dirty)),
        None => app.out.finish().err().map(|e| (e, true)),
    };
    match err {
        None => i32::from(!ok),
        Some((e, _)) if is_broken_pipe(&e) => i32::from(!ok),
        Some((e, true)) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            1
        }
        Some((_, false)) => {
            fsh_common::report_close_stdout_write_error(PROG);
            1
        }
    }
}

/// `-f` 以外: 1 つの時刻を求めて (必要なら時計を設定して) 書く。
fn single(
    app: &mut App,
    opts: &Options,
    operand: Option<&OsStr>,
    set_date: &mut bool,
    format: &[u8],
    tz: &Tz,
    tzstring: Option<&[u8]>,
) -> Result<bool, Fatal> {
    let utf8 = app.utf8;
    let option_specified_date =
        opts.datestr.is_some() || opts.reference.is_some() || opts.get_resolution;
    let mut ok = true;
    let mut datestr: Vec<u8> = Vec::new();
    let when: Option<Timespec>;
    if !option_specified_date && !*set_date {
        match operand {
            Some(op) => {
                // POSIX の形式 (MMDDhhmm[[CC]YY][.ss]) で時計を設定する
                *set_date = true;
                datestr = osstr::to_bytes(op).into_owned();
                when = posixtm::posixtime(&datestr, gettime().sec)
                    .map(|sec| Timespec { sec, nsec: 0 });
            }
            None => when = Some(gettime()),
        }
    } else if let Some(reference) = &opts.reference {
        let meta = std::fs::metadata(reference).map_err(|e| {
            Fatal(format!(
                "{}: {}",
                shell_quote_os(reference, Style::IfNeeded, utf8),
                io_error_message(&e)
            ))
        })?;
        when = Some(mtime(&meta));
    } else if opts.get_resolution {
        let res = gettime_res();
        when = Some(Timespec {
            sec: res / 1_000_000_000,
            nsec: (res % 1_000_000_000) as i32,
        });
    } else {
        let s = opts
            .set_datestr
            .as_ref()
            .or(opts.datestr.as_ref())
            .map(|s| osstr::to_bytes(s).into_owned())
            .unwrap_or_default();
        when = parse_datetime2(&s, None, opts.debug, tz, tzstring);
        datestr = s;
    }
    let Some(when) = when else {
        let mut d: &[u8] = &datestr;
        if let Some(n) = d.iter().position(|&b| b == 0) {
            d = &d[..n];
        }
        return Err(Fatal(format!("invalid date {}", app.quote(d))));
    };
    if *set_date {
        // 設定に失敗しても、その時刻を表示する
        if let Err(e) = sys::settime(when.sec, when.nsec) {
            app.error(format!("cannot set date: {}", io_error_message(&e)));
            ok = false;
        }
    }
    ok &= app.show_date(format, when, tz);
    Ok(ok)
}

/// ファイルの更新時刻。
fn mtime(meta: &std::fs::Metadata) -> Timespec {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Timespec {
            sec: meta.mtime(),
            nsec: meta.mtime_nsec() as i32,
        }
    }
    #[cfg(not(unix))]
    {
        use std::time::UNIX_EPOCH;
        match meta.modified().map(|t| t.duration_since(UNIX_EPOCH)) {
            Ok(Ok(d)) => Timespec {
                sec: d.as_secs() as i64,
                nsec: d.subsec_nanos() as i32,
            },
            // 1970 年より前は負の時刻にする
            Ok(Err(e)) => negative(e.duration()),
            Err(_) => Timespec::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolution_width() {
        assert_eq!(res_width(1), 9);
        assert_eq!(res_width(1000), 6);
        assert_eq!(res_width(1_000_000_000), 0);
        assert_eq!(res_width(100), 7);
    }
}
