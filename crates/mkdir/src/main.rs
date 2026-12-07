//! `mkdir`: ディレクトリを作る (GNU coreutils 互換)。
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
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

use std::io;

use args::{Command, Options};
use fsh_common::filemode::{S_IRWXUGO, S_IWUSR, S_IXUSR};
use fsh_common::modechange::ModeChange;
use fsh_common::out::Out;
use fsh_common::quote::{locale_quote_bytes, shell_quote, Style};
use fsh_common::{io_error_message, is_broken_pipe, locale, osstr, perm};

const PROG: &str = "mkdir";

const HELP: &str = "\
Usage: mkdir [OPTION]... DIRECTORY...
Create the DIRECTORY(ies), if they do not already exist.

Mandatory arguments to long options are mandatory for short options too.
  -m, --mode=MODE   set file mode (as in chmod), not a=rwx - umask
  -p, --parents     no error if existing, make parent directories as needed,
                    with their file modes unaffected by any -m option.
  -v, --verbose     print a message for each created directory
  -Z                   set SELinux security context of each created directory
                         to the default type
      --context[=CTX]  like -Z, or if CTX is specified then set the SELinux
                         or SMACK security context to CTX
      --help        display this help and exit
      --version     output version information and exit

fast-shell: <https://github.com/EnSharper/fast-shell>
";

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
    // 他のコマンドと同じく SIGPIPE を無視し、読み手が終了したら EPIPE で静かに終了する
    fsh_common::signal::ignore_sigpipe();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let parsed = args::parse(std::env::args_os().skip(1), posixly_correct, |w| {
        fsh_common::report_error(PROG, w)
    });
    let opts = match parsed {
        Ok(Command::Run(opts)) => opts,
        Ok(Command::Help) => return write_stdout(HELP.as_bytes()),
        Ok(Command::Version) => {
            return write_stdout(
                format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).as_bytes(),
            )
        }
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
    };
    let utf8 = locale::ctype_is_utf8();
    let Some(settings) = Settings::new(&opts, utf8) else {
        return 1;
    };
    // 標準出力は -v のときだけ使う (GNU も -v が無ければ何も書かず、閉じた標準出力でも成功する)。
    // 標準出力を複製できなくても (EMFILE 等) 作成は続け、終了時に書き込みエラーとして報告する
    let (out, write_error) = match opts.verbose.then(fsh_common::stdout_file) {
        None => (None, None),
        Some(Ok(file)) => (Some(Out::new(PROG, file)), None),
        Some(Err(e)) => (None, Some(e)),
    };
    let mut report = Report {
        out,
        write_error,
        utf8,
        child_write_failed: false,
    };
    #[cfg(unix)]
    let status = unix::process_files(&opts.dirs, &settings, &mut report);
    #[cfg(windows)]
    let status = windows::process_files(&opts.dirs, &settings, &mut report);
    let written = report.finish();
    if status == 0 && written {
        0
    } else {
        1
    }
}

/// 作成のモードと umask (GNU の `struct mkdir_options`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// `-p`: 途中のディレクトリも作る (GNU の `make_ancestor_function` が非 NULL)。
    pub parents: bool,
    /// 途中のディレクトリを作るときの umask。
    pub umask_ancestor: u32,
    /// 最後のディレクトリを作るときの umask (プロセスの umask はこの値にしておく)。
    pub umask_self: u32,
    /// 最後のディレクトリのモード。
    pub mode: u32,
    /// `-m` の変更が影響するビット (gnulib の `mode_adjust` の `pmode_bits`)。
    pub mode_bits: u32,
}

impl Settings {
    /// GNU の `main` と同じく umask を読み、`-m` を解釈して、プロセスの umask を `umask_self` に
    /// する (`-p` も `-m` も無ければ umask に触れない)。`-m` が不正なら
    /// `invalid mode 'MODE'` を表示して `None`。
    fn new(opts: &Options, utf8: bool) -> Option<Settings> {
        let mut s = Settings {
            parents: opts.parents,
            umask_ancestor: 0,
            umask_self: 0,
            mode: S_IRWXUGO,
            mode_bits: 0,
        };
        if !opts.parents && opts.mode.is_none() {
            return Some(s);
        }
        let umask_value = perm::set_umask(0);
        s.umask_ancestor = umask_value & !(S_IWUSR | S_IXUSR);
        if let Some(mode) = &opts.mode {
            let bytes = osstr::to_bytes(mode);
            let Some(change) = ModeChange::compile(&bytes) else {
                fsh_common::report_error(
                    PROG,
                    format!("invalid mode {}", locale_quote_bytes(&bytes, utf8)),
                );
                return None;
            };
            (s.mode, s.mode_bits) = change.adjust_with_bits(S_IRWXUGO, true, umask_value);
            s.umask_self = umask_value & !s.mode;
        } else {
            s.umask_self = umask_value;
        }
        perm::set_umask(s.umask_self);
        Some(s)
    }
}

/// `-v` の出力とエラーメッセージの表示。
pub struct Report {
    /// `-v` のときの標準出力。
    out: Option<Out>,
    /// 終了時の書き出しより前に起きた最初の書き込みエラー (GNU の `ferror (stdout)` に当たる)。
    write_error: Option<io::Error>,
    /// 引用で UTF-8 の文字をそのまま出すか。
    utf8: bool,
    /// 子プロセス (作業ディレクトリを保存できない場合) が書き込みに失敗したか。
    child_write_failed: bool,
}

impl Report {
    /// `-v` の `mkdir: created directory 'DIR'` を表示する (GNU の `announce_mkdir`)。
    pub fn announce(&mut self, dir: &[u8]) {
        let Some(out) = &mut self.out else {
            return;
        };
        let mut line = Vec::with_capacity(PROG.len() + 24 + dir.len());
        line.extend_from_slice(PROG.as_bytes());
        line.extend_from_slice(b": created directory ");
        line.extend_from_slice(shell_quote(dir, Style::Always, self.utf8).as_bytes());
        line.push(b'\n');
        // バッファが一杯になったときの書き出しの失敗も、GNU の stdio と同じく覚えておいて続ける
        if let Err(e) = out.write(&line) {
            self.write_error.get_or_insert(e);
        }
    }

    /// GNU の `quote` (エラーメッセージのファイル名の引用)。
    pub fn quote(&self, dir: &[u8]) -> String {
        locale_quote_bytes(dir, self.utf8)
    }

    /// エラーメッセージを `mkdir: what 'DIR': 理由` の形で表示する (GNU の `error` と同じく、
    /// 先に `-v` の出力を書き出す)。
    pub fn error(&mut self, what: &str, dir: &[u8], err: &io::Error) {
        let msg = format!("{what} {}: {}", self.quote(dir), io_error_message(err));
        self.flush();
        fsh_common::report_error(PROG, msg);
    }

    /// 溜めている `-v` の出力を書き出す (失敗は覚えておいて続ける)。
    pub fn flush(&mut self) {
        if let Some(out) = &mut self.out {
            if let Err(e) = out.flush() {
                self.write_error.get_or_insert(e);
            }
        }
    }

    /// 子プロセスの終了前に、溜めている `-v` の出力を書き出す。書き込みに失敗したか
    /// (EPIPE を除く) を返す。メッセージは表示しない (親が最後に一度だけ表示する)。
    #[cfg(unix)]
    pub fn finish_child(&mut self) -> bool {
        let last = match &mut self.out {
            Some(out) => out.flush(),
            None => Ok(()),
        };
        match (last, self.write_error.take()) {
            (Ok(()), None) => false,
            (Err(e), _) | (Ok(()), Some(e)) => !is_broken_pipe(&e),
        }
    }

    /// 子プロセスが書き込みに失敗したことを記録する (終了時に `write error` を表示する)。
    #[cfg(unix)]
    pub fn record_child_write_failure(&mut self) {
        self.child_write_failed = true;
    }

    /// 溜めている `-v` の出力を書き出す。書き込みに失敗していれば GNU の `close_stdout` と同じく
    /// `write error` を表示して偽を返す (EPIPE なら静かに真を返す)。
    ///
    /// GNU の `close_stream` は、終了時の `fclose` (最後の書き出し) が失敗すればその原因を付け、
    /// 途中の書き出しだけが失敗していれば原因を付けない (閉じた標準出力なら EBADF を付ける)。
    pub fn finish(&mut self) -> bool {
        let last = match &mut self.out {
            Some(out) => out.flush(),
            None => Ok(()),
        };
        match (last, self.write_error.take()) {
            (Ok(()), None) if !self.child_write_failed => true,
            (Ok(()), None) => {
                fsh_common::report_close_stdout_write_error(PROG);
                false
            }
            (Err(e), _) => write_failure(&e) == 0,
            (Ok(()), Some(e)) if is_broken_pipe(&e) => true,
            // 標準出力を複製できなかった (fast-shell だけで起きる。原因を付ける)
            (Ok(()), Some(e)) if self.out.is_none() => write_failure(&e) == 0,
            (Ok(()), Some(_)) => {
                fsh_common::report_close_stdout_write_error(PROG);
                false
            }
        }
    }
}

fn write_stdout(data: &[u8]) -> i32 {
    match fsh_common::write_stdout(data) {
        Ok(()) => 0,
        Err(e) => write_failure(&e),
    }
}

/// 書き込みエラーの終了処理 (GNU の `close_stdout`)。終了コードを返す。
fn write_failure(e: &io::Error) -> i32 {
    // 読み手が先に終了した場合は静かに終了する (SIGPIPE が無視されている場合だけ起きる)
    if is_broken_pipe(e) {
        return 0;
    }
    fsh_common::report_error(PROG, format!("write error: {}", io_error_message(e)));
    1
}
