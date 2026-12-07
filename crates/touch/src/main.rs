//! `touch`: ファイルのアクセス時刻・更新時刻を変える (GNU coreutils 互換)。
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
#[cfg_attr(unix, path = "sys_unix.rs")]
#[cfg_attr(windows, path = "sys_windows.rs")]
mod fsys;

use std::ffi::OsStr;

use args::{ArgError, Command, Options, CH_ATIME, CH_MTIME};
use fsh_common::datetime::parse_datetime::parse_datetime;
use fsh_common::datetime::posixtm::{posixtime, PDS_PRE_2000, PDS_TRAILING_YEAR};
use fsh_common::datetime::{gettime, tm, Timespec};
use fsh_common::quote::{shell_quote_os, Style};
use fsh_common::{io_error_message, is_broken_pipe, locale, osstr};

const PROG: &str = "touch";

const HELP: &str = "\
Usage: touch [OPTION]... FILE...
Update the access and modification times of each FILE to the current time.

A FILE argument that does not exist is created empty, unless -c or -h
is supplied.

A FILE argument string of - is handled specially and causes touch to
change the times of the file associated with standard output.

Mandatory arguments to long options are mandatory for short options too.
  -a                     change only the access time
  -c, --no-create        do not create any files
  -d, --date=STRING      parse STRING and use it instead of current time
  -f                     (ignored)
  -h, --no-dereference   affect each symbolic link instead of any referenced
                         file (useful only on systems that can change the
                         timestamps of a symlink)
  -m                     change only the modification time
  -r, --reference=FILE   use this file's times instead of current time
  -t STAMP               use [[CC]YY]MMDDhhmm[.ss] instead of current time
      --time=WORD        change the specified time:
                           WORD is access, atime, or use: equivalent to -a
                           WORD is modify or mtime: equivalent to -m
      --help        display this help and exit
      --version     output version information and exit

Note that the -d and -t options accept different time-date formats.

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// 設定する時刻の 1 つ (`struct timespec` と `UTIME_NOW`・`UTIME_OMIT`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Time {
    /// 今の時刻 (`UTIME_NOW`)。
    Now,
    /// 変えない (`UTIME_OMIT`)。
    Omit,
    /// その時刻にする。
    At(Timespec),
}

/// C の `main`。標準の起動処理を経ずに呼ばれる。
#[cfg(not(test))]
#[no_mangle]
pub extern "C" fn main(
    _argc: std::ffi::c_int,
    _argv: *const *const std::ffi::c_char,
) -> std::ffi::c_int {
    run()
}

/// コマンド本体。終了コードを返す。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn run() -> i32 {
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let utf8 = locale::ctype_is_utf8();
    let text = match args::parse(std::env::args_os().skip(1), posixly_correct, utf8) {
        Ok(Command::Run(opts)) => return touch_all(opts, posixly_correct, utf8),
        Ok(Command::Help) => HELP.to_owned(),
        Ok(Command::Version) => format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")),
        Err(e) => return report_arg_error(e),
    };
    fsh_common::signal::ignore_sigpipe();
    // GNU の close_stdout と同じく、書き込みに失敗したら終了コード 1
    match fsh_common::write_stdout(text.as_bytes()) {
        Ok(()) => 0,
        Err(e) if is_broken_pipe(&e) => 0,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            1
        }
    }
}

/// 引数のエラーを報告し、終了コード 1 を返す。
fn report_arg_error(e: ArgError) -> i32 {
    match e {
        ArgError::Usage(msg) => {
            fsh_common::getopt::report_usage_error(PROG, &fsh_common::getopt::UsageError(msg));
        }
        ArgError::Fatal(msg) => fsh_common::report_error(PROG, msg),
    }
    1
}

/// エラーメッセージ用にファイル名を引用する (gnulib の `quoteaf`)。
fn quote(name: &OsStr, utf8: bool) -> String {
    shell_quote_os(name, Style::Always, utf8)
}

/// GNU の `date_relative`: `-d` の文字列を `now` を基準に解釈する。
fn date_relative(flex_date: &[u8], now: Timespec, utf8: bool) -> Result<Timespec, ArgError> {
    parse_datetime(flex_date, Some(now))
        .ok_or_else(|| ArgError::Fatal(args::invalid_date(flex_date, utf8)))
}

/// 設定する時刻 (`None` は両方を今の時刻にする。GNU の `amtime_now`)。
type Times = Option<[Time; 2]>;

/// 時刻の指定 (`-t`・`-r`・`-d`・古い形式) から設定する時刻を決め、各ファイルに適用する。
fn touch_all(mut opts: Options, posixly_correct: bool, utf8: bool) -> i32 {
    let times = match resolve_times(&mut opts, posixly_correct, utf8) {
        Ok(t) => t,
        Err(e) => return report_arg_error(e),
    };
    if opts.files.is_empty() {
        return report_arg_error(ArgError::Usage("missing file operand".to_owned()));
    }
    // 起動時に閉じていた fd 0〜2 を閉じ直し、GNU と同じ fd の状態でファイルを処理する
    // (/dev/null で埋めたままだと、`/dev/stdin` などが /dev/null に解決されてその時刻を変えてしまう)。
    // 閉じ直した fd を open が返しても、fsys::open は fd 0 に付け替えて元の番号を閉じるので
    // 標準出力・標準エラーにファイルが残ることは無い。
    #[cfg(unix)]
    // SAFETY: ここまでに fd 0〜2 を所有する値 (`stdout_file` 等の `File`) を作っていない。
    // この後は fd 0 を fsys::open・close が直接扱い、fd 1・2 は `-` の futimens と標準エラーへの
    // 書き込みだけに使う (閉じていれば GNU と同じく EBADF になる)。
    unsafe {
        fsh_common::stdfds::reclose();
    }
    let mut ok = true;
    for file in &opts.files {
        ok &= touch(file, &opts, times, utf8);
    }
    i32::from(!ok)
}

/// GNU の `main` の時刻を決める部分。古い形式の時刻を使ったら `opts.files` から取り除く。
fn resolve_times(opts: &mut Options, posixly_correct: bool, utf8: bool) -> Result<Times, ArgError> {
    let mut newtime = [Time::Now; 2];
    let mut date_set = false;
    if let Some(sec) = opts.stamp {
        newtime = [Time::At(Timespec { sec, nsec: 0 }); 2];
        date_set = true;
    }
    let flex_date = opts.flex_date.as_deref().map(osstr::to_bytes);
    if let Some(reference) = &opts.reference {
        let [atime, mtime] =
            fsys::reference_times(reference, opts.no_dereference).map_err(|e| {
                ArgError::Fatal(format!(
                    "failed to get attributes of {}: {}",
                    quote(reference, utf8),
                    io_error_message(&e)
                ))
            })?;
        let (mut atime, mut mtime) = (atime, mtime);
        date_set = true;
        if let Some(flex) = &flex_date {
            if opts.change_times & CH_ATIME != 0 {
                atime = date_relative(flex, atime, utf8)?;
            }
            if opts.change_times & CH_MTIME != 0 {
                mtime = date_relative(flex, mtime, utf8)?;
            }
        }
        newtime = [Time::At(atime), Time::At(mtime)];
    } else if let Some(flex) = &flex_date {
        let now = gettime();
        let t = date_relative(flex, now, utf8)?;
        newtime = [Time::At(t); 2];
        date_set = true;
        // -a も -m も無ければ、"-d now" は指定が無いのと同じに扱う (権限が足りなくても成功しやすい)
        if opts.change_times == CH_ATIME | CH_MTIME && t == now {
            // 偶然今の時刻になったのではなく、本当に "now" だったかを確かめる
            let notnow = Timespec {
                sec: now.sec ^ 1,
                nsec: now.nsec,
            };
            if date_relative(flex, notnow, utf8)? == notnow {
                date_set = false;
            }
        }
    }

    // 古い形式 'MMDDhhmm[YY]' は、オペランドが 2 つ以上あるときだけ有効
    if !date_set && opts.files.len() >= 2 && fsh_common::posixver::posix2_version() < 200112 {
        let first = osstr::to_bytes(&opts.files[0]).into_owned();
        if let Some(sec) = posixtime(&first, PDS_TRAILING_YEAR | PDS_PRE_2000, gettime().sec) {
            newtime = [Time::At(Timespec { sec, nsec: 0 }); 2];
            date_set = true;
            if !posixly_correct {
                // GNU の localtime (TZ 環境変数のタイムゾーン)
                let tz = tm::Tz::new(tm::getenv_tz().as_deref());
                if let Some(tm) = tm::localtime_rz(Some(&tz), sec) {
                    let (y, mo, d) = (i64::from(tm.year) + 1900, tm.mon + 1, tm.mday);
                    let (h, mi, s) = (tm.hour, tm.min, tm.sec);
                    let mut msg = b"warning: 'touch ".to_vec();
                    msg.extend_from_slice(&first);
                    msg.extend_from_slice(
                        format!(
                            "' is obsolete; use 'touch -t {y:04}{mo:02}{d:02}{h:02}{mi:02}.{s:02}'"
                        )
                        .as_bytes(),
                    );
                    fsh_common::report_error_bytes(PROG, &msg);
                }
            }
            opts.files.remove(0);
        }
    }

    if !date_set {
        if opts.change_times == CH_ATIME | CH_MTIME {
            return Ok(None);
        }
        newtime = [Time::Now; 2];
    }
    // 片方だけを変える
    if opts.change_times == CH_MTIME {
        newtime[0] = Time::Omit;
    } else if opts.change_times == CH_ATIME {
        newtime[1] = Time::Omit;
    }
    Ok(Some(newtime))
}

/// GNU の `touch`: 1 つのファイルの時刻を変える。成功したら真。
fn touch(file: &OsStr, opts: &Options, times: Times, utf8: bool) -> bool {
    let is_stdout = file == "-";
    let mut open_error = None;
    let result = if is_stdout {
        fsys::set_times_stdout(times)
    } else {
        let opened = if opts.no_create || opts.no_dereference {
            None
        } else {
            // ファイルを開く (無ければ作る)
            match fsys::open(file) {
                Ok(f) => Some(f),
                Err(e) => {
                    open_error = Some(e);
                    None
                }
            }
        };
        match opened {
            Some(f) => {
                let r = fsys::set_times_opened(&f, times);
                if let Err(e) = fsys::close(f) {
                    fsh_common::report_error(
                        PROG,
                        format!(
                            "failed to close {}: {}",
                            quote(file, utf8),
                            io_error_message(&e)
                        ),
                    );
                    return false;
                }
                r
            }
            None => fsys::set_times_path(file, times, opts.no_dereference),
        }
    };
    let Err(utime_error) = result else {
        return true;
    };
    // "touch -c - >&-" はエラーにしない
    if is_stdout && opts.no_create && fsys::is_ebadf(&utime_error) {
        return true;
    }
    match open_error {
        // ディレクトリを開けなかったことは報告しない ('touch /' など)
        Some(e) if !fsys::open_error_is_dir(&e, file) => {
            fsh_common::report_error(
                PROG,
                format!(
                    "cannot touch {}: {}",
                    quote(file, utf8),
                    io_error_message(&e)
                ),
            );
        }
        _ => {
            if opts.no_create && fsys::is_enoent(&utime_error) {
                return true;
            }
            fsh_common::report_error(
                PROG,
                format!(
                    "setting times of {}: {}",
                    quote(file, utf8),
                    io_error_message(&utime_error)
                ),
            );
        }
    }
    false
}
