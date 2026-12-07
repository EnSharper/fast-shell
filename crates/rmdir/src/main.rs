//! `rmdir`: 空のディレクトリを削除する (GNU coreutils 互換)。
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
mod path;
mod sys;

use std::ffi::OsStr;
use std::io;

use args::{Command, Options};
use fsh_common::out::StickyOut;
use fsh_common::quote::{shell_quote, Style};
use fsh_common::{io_error_message, is_broken_pipe, locale, osstr};

const PROG: &str = "rmdir";

const HELP: &str = "\
Usage: rmdir [OPTION]... DIRECTORY...
Remove the DIRECTORY(ies), if they are empty.

      --ignore-fail-on-non-empty
                    ignore each failure to remove a non-empty directory
  -p, --parents     remove DIRECTORY and its ancestors;
                    e.g., 'rmdir -p a/b' is similar to 'rmdir a/b a'

  -v, --verbose     output a diagnostic for every directory processed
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
    let opts = match args::parse(std::env::args_os().skip(1), posixly_correct) {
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
    // 標準出力は -v のときだけ使う (GNU も -v が無ければ何も書かず、閉じた標準出力でも成功する)
    let out = if opts.verbose {
        match fsh_common::stdout_file() {
            Ok(file) => Some(StickyOut::new(PROG, file)),
            Err(e) => {
                fsh_common::report_error(
                    PROG,
                    format!("standard output: {}", io_error_message(&e)),
                );
                return 1;
            }
        }
    } else {
        None
    };
    let mut rmdir = Rmdir {
        opts: &opts,
        out,
        pending: false,
        utf8: locale::ctype_is_utf8(),
    };
    let mut ok = true;
    for dir in &opts.dirs {
        ok &= rmdir.remove_operand(dir);
    }
    let written = rmdir.finish();
    if ok && written {
        0
    } else {
        1
    }
}

/// オペランドを順に削除する処理の状態。
struct Rmdir<'a> {
    opts: &'a Options,
    /// `-v` のときの標準出力。
    out: Option<StickyOut>,
    /// 最後にエラーメッセージを表示して書き出した後に、`-v` の出力を溜めたか。
    pending: bool,
    /// エラーメッセージ・`-v` の表示の引用で UTF-8 の文字をそのまま出すか。
    utf8: bool,
}

impl Rmdir<'_> {
    /// オペランド `dir` を削除する (`-p` なら親も)。成功 (無視できる失敗を含む) なら真。
    fn remove_operand(&mut self, dir: &OsStr) -> bool {
        let bytes = osstr::to_bytes(dir);
        self.verbose(&bytes);
        let err = match sys::remove_dir(dir) {
            Ok(()) => {
                return !self.opts.parents || self.remove_parents(&bytes);
            }
            Err(e) => e,
        };
        if self.ignorable_failure(&err, dir) {
            return true;
        }
        // Linux の rmdir(2) は `symlink/` のシンボリックリンクを辿らず ENOTDIR で失敗する。
        // GNU と同じく、その場合は理由を分かりやすいメッセージにする
        let msg = if self.symlink_with_trailing_slash(&err, dir, &bytes) {
            format!(
                "failed to remove {}: Symbolic link not followed",
                self.quote(&bytes)
            )
        } else {
            format!(
                "failed to remove {}: {}",
                self.quote(&bytes),
                io_error_message(&err)
            )
        };
        self.report_error(msg);
        false
    }

    /// GNU の `remove_parents`。`dir` の親を末尾から順に削除し、最初の失敗で止める。
    fn remove_parents(&mut self, dir: &[u8]) -> bool {
        let mut end = path::strip_trailing_slashes(dir).len();
        while let Some(parent_end) = path::parent_end(&dir[..end]) {
            end = parent_end;
            let parent = &dir[..end];
            self.verbose(parent);
            let parent_os = osstr::from_bytes(parent);
            let Err(err) = sys::remove_dir(&parent_os) else {
                continue;
            };
            // --ignore-fail-on-non-empty なら黙って止める
            if self.ignorable_failure(&err, &parent_os) {
                return true;
            }
            // 経路の途中がシンボリックリンクなら ENOTDIR になりうるため、"directory" を付けない
            let what = if sys::is_not_dir(&err) {
                "failed to remove"
            } else {
                "failed to remove directory"
            };
            let msg = format!("{what} {}: {}", self.quote(parent), io_error_message(&err));
            self.report_error(msg);
            return false;
        }
        true
    }

    /// GNU の `ignorable_failure`。
    fn ignorable_failure(&self, err: &io::Error, dir: &OsStr) -> bool {
        self.opts.ignore_non_empty
            && (sys::is_non_empty_error(err)
                || (sys::may_be_non_empty(err) && sys::is_non_empty_dir(dir)))
    }

    /// `rmdir` が ENOTDIR で失敗した `dir` が、末尾に `/` を付けたディレクトリへの
    /// シンボリックリンク (や辿れないシンボリックリンク) か。
    fn symlink_with_trailing_slash(&self, err: &io::Error, dir: &OsStr, bytes: &[u8]) -> bool {
        if !sys::is_not_dir(err) || bytes.last() != Some(&b'/') {
            return false;
        }
        // 辿った先がディレクトリか、ENOTDIR 以外の理由で辿れない場合だけ
        let follows = match std::fs::metadata(dir) {
            Ok(meta) => meta.is_dir(),
            Err(e) => !sys::is_not_dir(&e),
        };
        if !follows {
            return false;
        }
        let stripped = osstr::from_bytes(path::strip_trailing_slashes(bytes));
        std::fs::symlink_metadata(stripped).is_ok_and(|m| m.file_type().is_symlink())
    }

    /// `-v` の `rmdir: removing directory, 'DIR'` を表示する。
    fn verbose(&mut self, dir: &[u8]) {
        if let Some(out) = &mut self.out {
            let quoted = shell_quote(dir, Style::Always, self.utf8);
            out.write(PROG.as_bytes());
            out.write(b": removing directory, ");
            out.write(quoted.as_bytes());
            out.write(b"\n");
            self.pending = true;
        }
    }

    /// GNU の `quoteaf`。
    fn quote(&self, dir: &[u8]) -> String {
        shell_quote(dir, Style::Always, self.utf8)
    }

    /// エラーメッセージを表示する (GNU の `error` と同じく、先に `-v` の出力を書き出す)。
    fn report_error(&mut self, msg: String) {
        match &mut self.out {
            Some(out) => {
                out.report_error(msg);
                self.pending = false;
            }
            None => fsh_common::report_error(PROG, msg),
        }
    }

    /// 溜めている `-v` の出力を書き出す。書き込みに失敗していれば GNU の `close_stdout` と同じく
    /// `write error` を表示して偽を返す (EPIPE なら静かに真を返す)。
    fn finish(&mut self) -> bool {
        let Some(out) = &mut self.out else {
            return true;
        };
        let failed_before = out.failed();
        match out.finish() {
            Ok(()) => true,
            Err(e) if is_broken_pipe(&e) => true,
            // 書き込みの失敗が途中 (エラーメッセージの前の書き出し) だけで、終了時に書き出すものが
            // 無ければ、GNU は原因を付けない (`fclose` は成功するため。閉じた標準出力なら EBADF)
            Err(_) if failed_before && !self.pending => {
                fsh_common::report_close_stdout_write_error(PROG);
                false
            }
            Err(e) => write_failure(&e) == 0,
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
