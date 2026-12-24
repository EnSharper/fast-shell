//! `dd`: ファイルを変換しながらコピーする (GNU coreutils 互換)。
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
mod buf;
mod dd;
mod human;
mod sys;
mod tables;

use args::{conv, flag, ArgError, Command, Settings};
use dd::{Bufs, Dd, Exit, Which};
use fsh_common::quote::{shell_quote, Style};
use fsh_common::{io_error_message, locale, osstr};

const PROG: &str = "dd";

/// `--help` の前半 (フラグの一覧の前まで)。
const HELP_HEAD: &str = "\
Usage: dd [OPERAND]...
  or:  dd OPTION
Copy a file, converting and formatting according to the operands.

  bs=BYTES        read and write up to BYTES bytes at a time (default: 512);
                  overrides ibs and obs
  cbs=BYTES       convert BYTES bytes at a time
  conv=CONVS      convert the file as per the comma separated symbol list
  count=N         copy only N input blocks
  ibs=BYTES       read up to BYTES bytes at a time (default: 512)
  if=FILE         read from FILE instead of stdin
  iflag=FLAGS     read as per the comma separated symbol list
  obs=BYTES       write BYTES bytes at a time (default: 512)
  of=FILE         write to FILE instead of stdout
  oflag=FLAGS     write as per the comma separated symbol list
  seek=N          (or oseek=N) skip N obs-sized output blocks
  skip=N          (or iseek=N) skip N ibs-sized input blocks
  status=LEVEL    The LEVEL of information to print to stderr;
                  'none' suppresses everything but error messages,
                  'noxfer' suppresses the final transfer statistics,
                  'progress' shows periodic transfer statistics

N and BYTES may be followed by the following multiplicative suffixes:
c=1, w=2, b=512, kB=1000, K=1024, MB=1000*1000, M=1024*1024, xM=M,
GB=1000*1000*1000, G=1024*1024*1024, and so on for T, P, E, Z, Y, R, Q.
Binary prefixes can be used, too: KiB=K, MiB=M, and so on.
If N ends in 'B', it counts bytes not blocks.

Each CONV symbol may be:

  ascii     from EBCDIC to ASCII
  ebcdic    from ASCII to EBCDIC
  ibm       from ASCII to alternate EBCDIC
  block     pad newline-terminated records with spaces to cbs-size
  unblock   replace trailing spaces in cbs-size records with newline
  lcase     change upper case to lower case
  ucase     change lower case to upper case
  sparse    try to seek rather than write all-NUL output blocks
  swab      swap every pair of input bytes
  sync      pad every input block with NULs to ibs-size; when used
            with block or unblock, pad with spaces rather than NULs
  excl      fail if the output file already exists
  nocreat   do not create the output file
  notrunc   do not truncate the output file
  noerror   continue after read errors
  fdatasync  physically write output file data before finishing
  fsync     likewise, but also write metadata

Each FLAG symbol may be:

  append    append mode (makes sense only for output; conv=notrunc suggested)
";

/// フラグの説明 (GNU と同じく、この OS で使えるものだけを表示する)。
const HELP_FLAGS: &[(u32, &str)] = &[
    (flag::CIO, "  cio       use concurrent I/O for data\n"),
    (flag::DIRECT, "  direct    use direct I/O for data\n"),
    (flag::DIRECTORY, "  directory  fail unless a directory\n"),
    (flag::DSYNC, "  dsync     use synchronized I/O for data\n"),
    (flag::SYNC, "  sync      likewise, but also for metadata\n"),
    (
        flag::FULLBLOCK,
        "  fullblock  accumulate full blocks of input (iflag only)\n",
    ),
    (flag::NONBLOCK, "  nonblock  use non-blocking I/O\n"),
    (flag::NOATIME, "  noatime   do not update access time\n"),
    (
        flag::NOCACHE,
        "  nocache   Request to drop cache.  See also oflag=sync\n",
    ),
    (
        flag::NOCTTY,
        "  noctty    do not assign controlling terminal from file\n",
    ),
    (flag::NOFOLLOW, "  nofollow  do not follow symlinks\n"),
    (flag::NOLINKS, "  nolinks   fail if multiply-linked\n"),
    (flag::BINARY, "  binary    use binary I/O for data\n"),
    (flag::TEXT, "  text      use text I/O for data\n"),
];

const HELP_TAIL: &str = concat!(
    "      --help        display this help and exit\n",
    "      --version     output version information and exit\n",
    "\n",
    "fast-shell: <https://github.com/EnSharper/fast-shell>\n",
);

fn help_text() -> String {
    let mut s = String::from(HELP_HEAD);
    for &(bit, line) in HELP_FLAGS {
        // nocache は posix_fadvise がある OS でだけ表示する (GNU と同じ)
        let shown = flag::SUPPORTED & bit != 0
            && (bit != flag::NOCACHE || cfg!(any(target_os = "linux", target_os = "android")));
        if shown {
            s.push_str(line);
        }
    }
    #[cfg(unix)]
    {
        s.push_str(&format!(
            "\nSending a {} signal to a running 'dd' process makes it\n\
             print I/O statistics to standard error and then resume copying.\n",
            sys::signals::INFO_NAME
        ));
    }
    s.push_str("\nOptions are:\n\n");
    s.push_str(HELP_TAIL);
    s
}

/// C の `main`。標準の起動処理を経ずに呼ばれる。
#[cfg(not(test))]
#[no_mangle]
pub extern "C" fn main(
    _argc: std::ffi::c_int,
    _argv: *const *const std::ffi::c_char,
) -> std::ffi::c_int {
    // 標準の起動処理が行っていた SIGPIPE の無視を自分で行う (読み手が終了したら EPIPE で静かに終了する)
    fsh_common::signal::ignore_sigpipe();
    start()
}

/// コマンドの入口。終了コードを返す。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn start() -> i32 {
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let caught = sys::signals::install(posixly_correct);
    let utf8 = locale::ctype_is_utf8();

    let parsed = args::parse(
        std::env::args_os().skip(1),
        posixly_correct,
        utf8,
        &mut |w| {
            fsh_common::report_error(PROG, w);
        },
    );
    let settings = match parsed {
        Ok(Command::Run(s)) => s,
        Ok(Command::Help) => return write_help_or_version(help_text().as_bytes()),
        Ok(Command::Version) => {
            return write_help_or_version(fsh_common::version_text(PROG).as_bytes())
        }
        Err(ArgError::Usage(msg)) => {
            fsh_common::getopt::report_usage_error(PROG, &fsh_common::getopt::UsageError(msg));
            return 1;
        }
        Err(ArgError::Fatal(msg)) => {
            fsh_common::report_error(PROG, msg);
            return 1;
        }
    };

    let mut dd = Dd::new(&settings, utf8, caught);
    let code = run(&mut dd, &settings);
    dd.exit(code)
}

/// `--help`・`--version` を表示する (GNU の `close_stdout` と同じく書き込みエラーを報告する)。
fn write_help_or_version(data: &[u8]) -> i32 {
    // 普段の処理では cleanup が標準出力を閉じて確かめるので、GNU (maybe_close_stdout) と同じく
    // このときだけ登録する
    fsh_common::closeout::close_stdout_at_exit(PROG);
    if fsh_common::write_info(PROG, data) {
        0
    } else {
        1
    }
}

/// 入出力を開いてコピーし、終了コードを返す (GNU の `main` の後半)。
fn run(dd: &mut Dd, s: &Settings) -> i32 {
    let utf8 = dd.utf8;
    let die = |msg: String, e: &std::io::Error| {
        fsh_common::report_error(PROG, format!("{msg}: {}", io_error_message(e)));
        1
    };

    // 入力
    match &s.input_file {
        None => {
            let name = b"standard input".to_vec();
            // GNU と同じく、fd 0 をそのまま使って dd.rs の cleanup で閉じる
            let file = match fsh_common::stdin_file() {
                Ok(f) => f.into_file(),
                Err(e) => return die("setting flags for 'standard input'".into(), &e),
            };
            if let Err(e) = sys::set_fd_flags(&file, 0, s.input_flags, s.input_flags != 0) {
                let q = shell_quote(&name, Style::Always, utf8);
                return die(format!("setting flags for {q}"), &e);
            }
            dd.set_input(file, name, true);
        }
        Some(path) => {
            let name = osstr::to_bytes(path).into_owned();
            let file = loop {
                dd.process_signals();
                match sys::open_input(path, s.input_flags) {
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    r => break r,
                }
            };
            match file {
                Ok(f) => dd.set_input(f, name, false),
                Err(e) => {
                    let q = shell_quote(&name, Style::Always, utf8);
                    return die(format!("failed to open {q}"), &e);
                }
            }
        }
    }

    // 出力
    match &s.output_file {
        None => {
            let name = b"standard output".to_vec();
            // 標準入力と同じく、fd 1 をそのまま使う
            let file = match fsh_common::stdout_file() {
                Ok(f) => f.into_file(),
                Err(e) => return die("setting flags for 'standard output'".into(), &e),
            };
            if let Err(e) = sys::set_fd_flags(&file, 1, s.output_flags, s.output_flags != 0) {
                let q = shell_quote(&name, Style::Always, utf8);
                return die(format!("setting flags for {q}"), &e);
            }
            dd.set_output(file, name, true);
        }
        Some(path) => {
            let name = osstr::to_bytes(path).into_owned();
            let notrunc = s.conversions & conv::NOTRUNC != 0;
            let size = s
                .seek_records
                .checked_mul(s.output_blocksize as i64)
                .and_then(|v| v.checked_add(s.seek_bytes));
            let Some(size) = size.or(if notrunc { Some(0) } else { None }) else {
                fsh_common::report_error(
                    PROG,
                    format!(
                        "offset too large: cannot truncate to a length of seek={} ({}-byte) blocks",
                        s.seek_records, s.output_blocksize
                    ),
                );
                return 1;
            };
            let create = s.conversions & conv::NOCREAT == 0;
            let excl = s.conversions & conv::EXCL != 0;
            let truncate = !(s.seek_records != 0 || notrunc);
            let open = |dd: &mut Dd, read: bool| loop {
                dd.process_signals();
                match sys::open_output(path, s.output_flags, read, create, excl, truncate) {
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    r => break r,
                }
            };
            // seek= では読み込みが要る場合があるので、まず読み書き両用で開く
            let file = match (s.seek_records != 0).then(|| open(dd, true)) {
                Some(Ok(f)) => Ok(f),
                _ => open(dd, false),
            };
            match file {
                Ok(f) => dd.set_output(f, name, false),
                Err(e) => {
                    let q = shell_quote(&name, Style::Always, utf8);
                    return die(format!("failed to open {q}"), &e);
                }
            }
            if s.seek_records != 0 && !notrunc {
                // GNU は失敗を表示するが、終了コードは後で dd_copy の結果で上書きする
                let _ = dd.truncate_output(size);
            }
        }
    }

    dd.start_clock();
    let mut bufs = Bufs::default();
    let result = dd.dd_copy(&mut bufs);
    let copy_status = match result {
        Ok(code) => code,
        Err(Exit::BrokenPipe) => {
            // 保留中の SIGINT があれば、GNU と同じく統計を出してシグナルで終了する
            dd.process_signals();
            return 0;
        }
        Err(Exit::Die(code)) => return code,
        Err(Exit::Quit(code)) => {
            return match dd.finish_up() {
                Ok(()) => code,
                Err(c) => c,
            }
        }
    };
    let mut exit_status = copy_status;

    let sync_status = dd.synchronize_output();
    if sync_status != 0 {
        exit_status = sync_status;
    }

    if dd.max_records == 0 && dd.max_bytes == 0 {
        // キャッシュを終わりまで破棄する特別な場合
        for (which, enabled) in [(Which::Input, dd.i_nocache), (Which::Output, dd.o_nocache)] {
            if enabled {
                if let Err(e) = dd.invalidate_cache(which, 0) {
                    let msg = format!("failed to discard cache for: {}", dd.quotef(which));
                    dd.diagnose(Some(&e), &msg);
                    exit_status = 1;
                }
            }
        }
    } else {
        for (which, enabled) in [
            (Which::Input, dd.i_nocache || dd.i_nocache_eof),
            (Which::Output, dd.o_nocache || dd.o_nocache_eof),
        ] {
            if enabled {
                let _ = dd.invalidate_cache(which, 0);
            }
        }
    }

    match dd.finish_up() {
        Ok(()) => exit_status,
        Err(c) => c,
    }
}
