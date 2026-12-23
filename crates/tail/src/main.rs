//! `tail`: ファイルの末尾を出力する (GNU coreutils 互換)。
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
mod follow;
#[cfg(target_os = "linux")]
mod inotify;
mod output;
mod sys;
mod tail;

use std::io::{self, IsTerminal};

use args::{Command, FollowMode, HeaderMode, Options, ParseError};
use follow::{FileSpec, Follow};
use fsh_common::{io_error_message, locale};
use output::{Fatal, Out};

pub const PROG: &str = "tail";

const HELP: &str = "\
Usage: tail [OPTION]... [FILE]...
Print the last 10 lines of each FILE to standard output.
With more than one FILE, precede each with a header giving the file name.

With no FILE, or when FILE is -, read standard input.

Mandatory arguments to long options are mandatory for short options too.
  -c, --bytes=[+]NUM       output the last NUM bytes; or use -c +NUM to
                             output starting with byte NUM of each file
  -f, --follow[={name|descriptor}]
                           output appended data as the file grows;
                             an absent option argument means 'descriptor'
  -F                       same as --follow=name --retry
  -n, --lines=[+]NUM       output the last NUM lines, instead of the last 10;
                             or use -n +NUM to skip NUM-1 lines at the start
      --max-unchanged-stats=N
                           with --follow=name, reopen a FILE which has not
                             changed size after N (default 5) iterations
                             to see if it has been unlinked or renamed
                             (this is the usual case of rotated log files);
                             with inotify, this option is rarely useful
      --pid=PID            with -f, terminate after process ID, PID dies
  -q, --quiet, --silent    never output headers giving file names
      --retry              keep trying to open a file if it is inaccessible
  -s, --sleep-interval=N   with -f, sleep for approximately N seconds
                             (default 1.0) between iterations;
                             with inotify and --pid=P, check process P at
                             least once every N seconds
  -v, --verbose            always output headers giving file names
  -z, --zero-terminated    line delimiter is NUL, not newline
      --help        display this help and exit
      --version     output version information and exit

NUM may have a multiplier suffix:
b 512, kB 1000, K 1024, MB 1000*1000, M 1024*1024,
GB 1000*1000*1000, G 1024*1024*1024, and so on for T, P, E, Z, Y, R, Q.
Binary prefixes can be used, too: KiB=K, MiB=M, and so on.

With --follow (-f), tail defaults to following the file descriptor, which
means that even if a tail'ed file is renamed, tail will continue to track
its end.  This default behavior is not desirable when you really want to
track the actual name of the file, not the file descriptor (e.g., log
rotation).  Use --follow=name in that case.  That causes tail to track the
named file in a way that accommodates renaming, removal and creation.

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// C の `main`。標準の起動処理を経ずに呼ばれる。
#[cfg(not(test))]
#[no_mangle]
pub extern "C" fn main(
    _argc: std::ffi::c_int,
    _argv: *const *const std::ffi::c_char,
) -> std::ffi::c_int {
    fsh_common::closeout::close_stdout_at_exit(PROG);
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
    let utf8 = locale::ctype_is_utf8();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let posix_ver = fsh_common::posixver::posix2_version();
    let cmd = match args::parse(
        std::env::args_os().skip(1).collect(),
        posixly_correct,
        posix_ver,
        utf8,
    ) {
        Ok(cmd) => cmd,
        Err(ParseError::Usage(e)) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
        Err(ParseError::Fatal(msg)) => {
            fsh_common::report_error(PROG, msg);
            return 1;
        }
    };
    let opts = match cmd {
        Command::Help => return write_stdout(HELP.as_bytes()),
        Command::Version => {
            return write_stdout(fsh_common::version_text(PROG).as_bytes());
        }
        Command::Run(opts) => opts,
    };
    for w in &opts.warnings {
        fsh_common::report_error(PROG, w);
    }

    let stdout = match fsh_common::stdout_file() {
        Ok(f) => f,
        Err(e) => {
            fsh_common::report_error(PROG, format!("standard output: {}", io_error_message(&e)));
            return 1;
        }
    };
    let mut out = Out::new(stdout, utf8);
    let result = run(&mut out, opts);
    // 終了前に出力を書き出す (GNU の close_stdout)
    let result = result.and_then(|code| out.flush().map(|()| code));
    match result {
        Ok(code) => i32::from(code),
        // `tail ... | head` のように読み手が先に終了した場合は静かに終了する
        Err(Fatal::BrokenPipe) => 0,
        Err(Fatal::Write(e)) => {
            fsh_common::report_error(
                PROG,
                format!("error writing 'standard output': {}", io_error_message(&e)),
            );
            1
        }
        Err(Fatal::Flush(e)) => {
            fsh_common::report_write_error(PROG, &e);
            1
        }
        Err(Fatal::Exit(code)) => match out.flush() {
            Ok(()) | Err(Fatal::BrokenPipe) => i32::from(code),
            Err(Fatal::Flush(e) | Fatal::Write(e)) => {
                fsh_common::report_write_error(PROG, &e);
                1
            }
            Err(Fatal::Exit(_)) => 1,
        },
    }
}

fn write_stdout(data: &[u8]) -> i32 {
    if fsh_common::write_info(PROG, data) {
        0
    } else {
        1
    }
}

/// コマンド本体。終了コードを返す。
fn run(out: &mut Out, opts: Options) -> Result<u8, Fatal> {
    let mut n_units = opts.n_units;
    let files = if opts.files.is_empty() {
        vec![std::ffi::OsString::from("-")]
    } else {
        opts.files
    };
    let found_hyphen = files.iter().any(|f| f == "-");
    // 名前で追従するには名前が必要
    if found_hyphen && opts.follow_mode == FollowMode::Name {
        out.error("cannot follow '-' by name")?;
        return Ok(1);
    }
    // 標準入力を追従しても、ブロッキングで読むとき以外は fstat で変化を検出できない
    if opts.forever && found_hyphen {
        let blocking_stdin = opts.pid == 0
            && opts.follow_mode == FollowMode::Descriptor
            && files.len() == 1
            && fsh_common::stdin_file()
                .and_then(|f| sys::fstat(&f))
                .is_ok_and(|st| !st.is_regular());
        #[expect(
            clippy::disallowed_methods,
            reason = "端末かどうかを調べるだけで読み書きしない (GNU の isatty (STDIN_FILENO))"
        )]
        let stdin_is_tty = io::stdin().is_terminal();
        if !blocking_stdin && stdin_is_tty {
            out.error("warning: following standard input indefinitely is ineffective")?;
        }
    }
    // 何も出力しない場合は何も読まない
    if n_units == 0 && !opts.forever && !opts.from_start {
        return Ok(0);
    }
    // +NUM は NUM 番目から出力するので NUM - 1 個を読み飛ばす (+0 は +1 と同じ)
    if opts.from_start && n_units > 0 {
        n_units -= 1;
    }

    let params = tail::Params {
        count_lines: opts.count_lines,
        from_start: opts.from_start,
        line_end: opts.line_end,
        presume_input_pipe: opts.presume_input_pipe,
    };
    let mut fl = Follow {
        forever: opts.forever,
        mode: opts.follow_mode,
        reopen: opts.reopen_inaccessible_files,
        max_unchanged_stats: opts.max_unchanged_stats,
        pid: opts.pid,
        sleep_interval: opts.sleep_interval,
        print_headers: opts.header_mode == HeaderMode::Always
            || (opts.header_mode == HeaderMode::MultipleFiles && files.len() > 1),
        disable_inotify: opts.disable_inotify,
        monitor_output: false,
    };

    let mut specs: Vec<FileSpec> = files.into_iter().map(FileSpec::new).collect();
    let mut ok = true;
    for f in &mut specs {
        ok &= follow::tail_file(out, f, n_units, &params, &fl)?;
    }

    if fl.forever && follow::ignore_fifo_and_pipe(&mut specs) > 0 {
        // 出力先がパイプなら、読み手の終了を監視する
        let st = match sys::fstat(out.file()) {
            Ok(st) => st,
            Err(e) => {
                out.error(format!("standard output: {}", io_error_message(&e)))?;
                return Ok(1);
            }
        };
        fl.monitor_output = cfg!(unix) && st.kind == sys::Kind::Fifo;

        #[cfg(target_os = "linux")]
        {
            if !fl.disable_inotify && inotify::must_poll(&specs, ok, &fl) {
                fl.disable_inotify = true;
            }
            if !fl.disable_inotify {
                let errno = match inotify::Inotify::init() {
                    Ok(ino) => {
                        // tail_file の出力をここで書き出す (inotify では書いた後にだけ書き出す)
                        out.flush()?;
                        match inotify::tail_forever_inotify(out, &ino, &mut specs, &fl) {
                            Ok(()) => None,
                            Err(Fatal::Exit(code)) => return Ok(code),
                            Err(e) => return Err(e),
                        }
                    }
                    Err(e) => Some(e),
                };
                let msg = "inotify cannot be used, reverting to polling";
                match errno {
                    Some(e) => out.error(format!("{msg}: {}", io_error_message(&e)))?,
                    None => out.error(msg)?,
                }
            }
        }
        fl.disable_inotify = true;
        follow::tail_forever(out, &mut specs, &fl)?;
    }
    Ok(if ok { 0 } else { 1 })
}
