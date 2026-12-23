//! `who` / `users` / `pinky` / `uptime`: utmp を読んでログインしているユーザーを表示する
//! (GNU coreutils 互換)。
//!
//! GNU と同じく、utmp の読み込み ([`utmp`]。gnulib の `readutmp.c`) を 4 つのコマンドで共有する。
//! `users`・`pinky`・`uptime` は別のクレート (`crates/users`・`crates/pinky`・`crates/uptime`) から
//! [`run_users`]・[`run_pinky`]・[`run_uptime`] を呼ぶ。

mod pinky;
mod sys;
mod uptime;
mod users;
pub mod utmp;
mod who;

use std::ffi::OsString;
use std::io::{self, Write};

use fsh_common::getopt::UsageError;
use fsh_common::OutFile;
use fsh_common::{io_error_message, is_broken_pipe, locale};

pub use pinky::run_pinky;
pub use uptime::run_uptime;
pub use users::run_users;
pub use who::run_who;

/// ヘルプの末尾 (GNU の `emit_ancillary_info` の代わり)。
const HELP_FOOTER: &str = "\nfast-shell: <https://github.com/EnSharper/fast-shell>\n";

/// `--help` と `--version` の説明 (GNU の `HELP_OPTION_DESCRIPTION`・`VERSION_OPTION_DESCRIPTION`)。
const HELP_VERSION: &str = "      --help        display this help and exit
      --version     output version information and exit
";

/// 標準出力 (GNU の完全バッファの `stdout` と `close_stdout`)。
///
/// [`fsh_common::OUT_BUF_SIZE`] まで溜めて書き出す。EPIPE なら静かに終了コード 0 で終了する。
/// それ以外の書き込みエラーは最初のものを覚えておき、終了時 ([`Stdout::close`]) に
/// `write error` を表示する。
struct Stdout {
    prog: &'static str,
    file: io::Result<OutFile>,
    buf: Vec<u8>,
    error: Option<io::Error>,
}

impl Stdout {
    fn new(prog: &'static str) -> Self {
        Stdout {
            prog,
            file: fsh_common::stdout_file(),
            buf: Vec::with_capacity(4096),
            error: None,
        }
    }

    fn write(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
        if self.buf.len() >= fsh_common::OUT_BUF_SIZE {
            self.flush();
        }
    }

    /// 溜めている出力を書き出す。
    fn flush(&mut self) {
        if self.buf.is_empty() {
            return;
        }
        if self.error.is_none() {
            let r = match &mut self.file {
                Ok(f) => f.write_all(&self.buf),
                Err(e) => Err(io::Error::new(e.kind(), io_error_message(e))),
            };
            if let Err(e) = r {
                if is_broken_pipe(&e) {
                    fsh_common::closeout::exit(0);
                }
                self.error = Some(e);
            }
        }
        // GNU の stdio と同じく、失敗しても溜めた分は捨てる
        self.buf.clear();
    }

    /// 書き出して終了コードを返す (GNU の `close_stdout`)。
    fn close(mut self) -> i32 {
        self.flush();
        match self.error {
            Some(e) => {
                fsh_common::report_write_error(self.prog, &e);
                1
            }
            None => 0,
        }
    }
}

/// 起動時の共通の準備をして、`POSIXLY_CORRECT` の有無とプログラム名を除いた引数を返す。
fn start() -> (bool, Vec<OsString>) {
    // 他のコマンドと同じく SIGPIPE を無視し、読み手が終了したら EPIPE で静かに終了する
    fsh_common::signal::ignore_sigpipe();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    (posixly_correct, std::env::args_os().skip(1).collect())
}

/// エラーメッセージの引用符を決める (UTF-8 のロケールなら ‘…’)。
fn utf8_locale() -> bool {
    locale::ctype_is_utf8()
}

/// メモリを確保できなかったエラーを表示して終了コード 1 を返す (GNU の `xalloc_die`)。
fn no_memory(prog: &str) -> i32 {
    fsh_common::report_error(prog, "memory exhausted");
    1
}

/// 引数のエラーを表示して終了コード 1 を返す (GNU の `usage (EXIT_FAILURE)`)。
fn usage_error(prog: &str, e: &UsageError) -> i32 {
    fsh_common::getopt::report_usage_error(prog, e);
    1
}

/// `--help`・`--version` の文面を書いて終了コードを返す。
fn print_text(prog: &'static str, text: &[u8]) -> i32 {
    let mut out = Stdout::new(prog);
    out.write(text);
    out.close()
}

/// `--version` の文面。
fn version_text(prog: &str) -> String {
    fsh_common::version_text(prog)
}

/// ログイン時刻の書式 (`time_format`・`time_format_width`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TimeFormat {
    /// `%Y-%m-%d %H:%M` (C・POSIX 以外のロケール) か `%b %e %H:%M` か。
    iso: bool,
}

impl TimeFormat {
    fn from_locale() -> Self {
        let iso = sys::hard_time_locale();
        sys::tzset();
        TimeFormat { iso }
    }

    /// 書式の出力の幅。
    fn width(self) -> usize {
        if self.iso {
            16
        } else {
            12
        }
    }

    /// 時刻 `sec` を書式に従って文字列にする (GNU の `time_string`)。地方時に変換できなければ
    /// 10 進数の秒 (`timetostr`)。
    fn format(self, sec: i64) -> Vec<u8> {
        match sys::localtime(sec) {
            Some(tm) => format_tm(&tm, self.iso).into_bytes(),
            None => sec.to_string().into_bytes(),
        }
    }
}

/// 分解した時刻を `%Y-%m-%d %H:%M` か (C ロケールの) `%b %e %H:%M` で書く。
fn format_tm(tm: &sys::LocalTime, iso: bool) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    if iso {
        format!(
            "{}-{:02}-{:02} {:02}:{:02}",
            tm.year,
            tm.mon + 1,
            tm.mday,
            tm.hour,
            tm.min
        )
    } else {
        let mon = usize::try_from(tm.mon)
            .ok()
            .and_then(|m| MONTHS.get(m))
            .copied()
            .unwrap_or("?");
        format!("{mon} {:>2} {:02}:{:02}", tm.mday, tm.hour, tm.min)
    }
}

/// `data` を左寄せで幅 `width` まで空白で埋めて `buf` に足す (`printf ("%-*s")`。幅はバイト数)。
fn pad_right(buf: &mut Vec<u8>, data: &[u8], width: usize) {
    buf.extend_from_slice(data);
    buf.resize(buf.len() + width.saturating_sub(data.len()), b' ');
}

/// `data` を右寄せで幅 `width` まで空白で埋めて `buf` に足す (`printf ("%*s")`)。
fn pad_left(buf: &mut Vec<u8>, data: &[u8], width: usize) {
    buf.resize(buf.len() + width.saturating_sub(data.len()), b' ');
    buf.extend_from_slice(data);
}

/// 端末の行 `ut_line` のうちデバイスの名前 (空白を含めば、最初の空白の後ろ)。
fn device_name(line: &[u8]) -> &[u8] {
    match line.iter().position(|&b| b == b' ') {
        Some(i) => &line[i + 1..],
        None => line,
    }
}

/// `ut_host` をホスト名と X のディスプレイ (最初の `:` の後ろ) に分ける。
fn split_display(host: &[u8]) -> (&[u8], Option<&[u8]>) {
    match host.iter().position(|&b| b == b':') {
        Some(i) => (&host[..i], Some(&host[i + 1..])),
        None => (host, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_formats() {
        let tm = sys::LocalTime {
            year: 2024,
            mon: 1,
            mday: 9,
            hour: 7,
            min: 5,
            sec: 0,
        };
        assert_eq!(format_tm(&tm, true), "2024-02-09 07:05");
        assert_eq!(format_tm(&tm, false), "Feb  9 07:05");
        let tm = sys::LocalTime { mday: 19, ..tm };
        assert_eq!(format_tm(&tm, false), "Feb 19 07:05");
    }

    #[test]
    fn padding() {
        let mut b = Vec::new();
        pad_right(&mut b, b"ab", 4);
        pad_left(&mut b, b"1", 3);
        pad_right(&mut b, b"long", 2);
        assert_eq!(b, b"ab    1long");
    }

    #[test]
    fn line_and_host() {
        assert_eq!(device_name(b"pts/0"), b"pts/0");
        assert_eq!(device_name(b"foo /dev/x y"), b"/dev/x y");
        assert_eq!(split_display(b"h:0.0"), (&b"h"[..], Some(&b"0.0"[..])));
        assert_eq!(split_display(b":0"), (&b""[..], Some(&b"0"[..])));
        assert_eq!(split_display(b"h"), (&b"h"[..], None));
    }
}
