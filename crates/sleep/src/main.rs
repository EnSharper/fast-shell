//! `sleep`: 指定した時間だけ待つ (GNU coreutils 互換)。
//!
//! 起動時間を短くするため、Rust の標準の起動処理 (`lang_start`) を省いて `#![no_main]` で
//! C の `main` を直接定義する (`true` と同じ。理由は README を参照)。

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

use std::io::Write;
use std::time::Duration;

use args::{ArgError, Command};
use fsh_common::{io_error_message, is_broken_pipe, locale};

const PROG: &str = "sleep";

const HELP: &str = "\
Usage: sleep NUMBER[SUFFIX]...
  or:  sleep OPTION
Pause for NUMBER seconds.  SUFFIX may be 's' for seconds (the default),
'm' for minutes, 'h' for hours or 'd' for days.  NUMBER need not be an
integer.  Given two or more arguments, pause for the amount of time
specified by the sum of their values.

      --help        display this help and exit
      --version     output version information and exit

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// 待つ時間の上限 (GNU の `TYPE_MAXIMUM (time_t)`。64 ビットの `time_t` とみなす)。
/// これ + 1 秒以上なら終わりなく待つ。
const TIME_T_MAX: i64 = i64::MAX;

/// C の `main`。標準の起動処理を経ずに呼ばれる。
#[cfg(not(test))]
#[no_mangle]
pub extern "C" fn main(
    _argc: std::ffi::c_int,
    _argv: *const *const std::ffi::c_char,
) -> std::ffi::c_int {
    run()
}

/// 他のコマンドと同じく SIGPIPE を無視し、読み手が終了したら EPIPE で静かに終了する。
fn ignore_sigpipe() {
    #[cfg(unix)]
    // SAFETY: SIGPIPE の処理を SIG_IGN (無視) にするだけで、ハンドラは登録しない。
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
}

/// コマンド本体。終了コードを返す。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn run() -> i32 {
    ignore_sigpipe();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let utf8 = locale::ctype_is_utf8();
    let text = match args::parse(std::env::args_os().skip(1), posixly_correct, utf8) {
        Ok(Command::Sleep(seconds)) => {
            sleep(seconds);
            return 0;
        }
        Ok(Command::Help) => HELP.to_owned(),
        Ok(Command::Version) => format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")),
        Err(ArgError(messages)) => {
            let (last, rest) = messages
                .split_last()
                .expect("エラーには必ずメッセージがある");
            for msg in rest {
                fsh_common::report_error(PROG, msg);
            }
            fsh_common::getopt::report_usage_error(
                PROG,
                &fsh_common::getopt::UsageError(last.clone()),
            );
            return 1;
        }
    };
    // GNU の close_stdout と同じく、書き込みに失敗したら終了コード 1
    match fsh_common::stdout_file().and_then(|mut f| f.write_all(text.as_bytes())) {
        Ok(()) => 0,
        // 読み手が先に終了した場合は静かに終了する (SIGPIPE が無視されている場合だけ起きる)
        Err(e) if is_broken_pipe(&e) => 0,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            1
        }
    }
}

/// gnulib の `xnanosleep`: `seconds` 秒待つ。`time_t` に収まらない長さなら終わりなく待つ。
///
/// シグナルで中断された場合は残りを待ち直す (`std::thread::sleep` が行う)。
fn sleep(seconds: f64) {
    match to_duration(seconds) {
        Some(d) => std::thread::sleep(d),
        None => loop {
            std::thread::sleep(Duration::MAX);
        },
    }
}

/// gnulib の `dtotimespec` (端数のナノ秒は切り上げる)。`time_t` に収まらなければ `None`。
///
/// `seconds` は 0 以上 (NaN でない) であること。
fn to_duration(seconds: f64) -> Option<Duration> {
    const HZ: i64 = 1_000_000_000;
    // 1.0 + TYPE_MAXIMUM (time_t) <= seconds なら pause() で待ち続ける
    if seconds.is_nan() || seconds >= 1.0 + TIME_T_MAX as f64 {
        return None;
    }
    // 範囲は上で確かめた。C のキャストと同じく小数部を切り捨てる
    let s = seconds as i64;
    let frac = HZ as f64 * (seconds - s as f64);
    let mut ns = frac as i64;
    if (ns as f64) < frac {
        ns += 1;
    }
    let s = s.saturating_add(ns / HZ);
    let ns = ns % HZ;
    Some(Duration::new(
        u64::try_from(s).unwrap_or(0),
        u32::try_from(ns).unwrap_or(0),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(to_duration(0.0), Some(Duration::ZERO));
        assert_eq!(to_duration(1.5), Some(Duration::new(1, 500_000_000)));
        // 端数は切り上げる
        assert_eq!(to_duration(1e-10), Some(Duration::new(0, 1)));
        assert_eq!(to_duration(0.1), Some(Duration::new(0, 100_000_000)));
        assert_eq!(to_duration(5e-324), Some(Duration::new(0, 1)));
        assert_eq!(
            to_duration(9.2e18),
            Some(Duration::new(9_200_000_000_000_000_000, 0))
        );
        assert_eq!(to_duration(9.3e18), None);
        assert_eq!(to_duration(f64::INFINITY), None);
    }
}
