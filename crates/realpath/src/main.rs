//! `realpath`: 解決したファイル名の絶対パスを出力する (GNU coreutils 互換)。
//!
//! パスの正規化はライブラリ ([`realpath::canon`]) にあり、readlink と共有する。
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

use std::ffi::OsStr;
use std::io;

use args::{Command, Options};
use fsh_common::out::StickyOut;
use fsh_common::quote::{shell_quote, shell_quote_os, Style};
use fsh_common::{io_error_message, is_broken_pipe, locale, osstr};
use realpath::canon::{self, Canonicalizer, Mode, SysFs};
use realpath::relpath::{path_prefix, relpath};

const PROG: &str = "realpath";

const HELP: &str = "\
Usage: realpath [OPTION]... FILE...
Print the resolved absolute file name;
all but the last component must exist

  -e, --canonicalize-existing  all components of the path must exist
  -m, --canonicalize-missing   no path components need exist or be a directory
  -L, --logical                resolve '..' components before symlinks
  -P, --physical               resolve symlinks as encountered (default)
  -q, --quiet                  suppress most error messages
      --relative-to=DIR        print the resolved path relative to DIR
      --relative-base=DIR      print absolute paths unless paths below DIR
  -s, --strip, --no-symlinks   don't expand symlinks
  -z, --zero                   end each output line with NUL, not newline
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
        Ok(Command::Help) => return write_all(HELP.as_bytes()),
        Ok(Command::Version) => {
            return write_all(
                format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).as_bytes(),
            )
        }
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
    };
    let utf8 = locale::ctype_is_utf8();
    let mut realpath = match Realpath::new(&opts, utf8) {
        Ok(r) => r,
        Err(msg) => {
            fsh_common::report_error(PROG, msg);
            return 1;
        }
    };
    let mut out = match fsh_common::stdout_file() {
        Ok(file) => StickyOut::new(PROG, file),
        Err(e) => {
            fsh_common::report_error(PROG, format!("standard output: {}", io_error_message(&e)));
            return 1;
        }
    };
    let ok = realpath.process_all(&opts, &mut out);
    // GNU の close_stdout と同じく、書き込みに失敗したら終了コード 1
    match out.finish() {
        Ok(()) => i32::from(!ok),
        // 読み手が先に終了した場合は静かに終了する (SIGPIPE が無視されている場合だけ起きる)
        Err(e) if is_broken_pipe(&e) => 0,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            1
        }
    }
}

/// `--help`・`--version` の出力。
fn write_all(data: &[u8]) -> i32 {
    match fsh_common::write_stdout(data) {
        Ok(()) => 0,
        Err(e) if is_broken_pipe(&e) => 0,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            1
        }
    }
}

/// 正規化と出力の状態。
struct Realpath {
    canon: Canonicalizer<SysFs>,
    mode: Mode,
    nolinks: bool,
    logical: bool,
    /// 正規化した `--relative-to` (`--relative-base` の外にあれば `None`)。
    relative_to: Option<Vec<u8>>,
    /// 正規化した `--relative-base` (`relative_to` と同じ場合も入れる)。
    relative_base: Option<Vec<u8>>,
    utf8: bool,
    /// `-L` の 1 回目の (字面の) 正規化の結果を入れるバッファ。
    scratch: Vec<u8>,
}

impl Realpath {
    /// `--relative-to`・`--relative-base` を正規化する。失敗したら GNU と同じエラーメッセージを返す。
    fn new(opts: &Options, utf8: bool) -> Result<Self, String> {
        let mut r = Realpath {
            canon: Canonicalizer::new(SysFs::new()),
            mode: opts.mode,
            nolinks: opts.nolinks,
            logical: opts.logical,
            relative_to: None,
            relative_base: None,
            utf8,
            scratch: Vec::new(),
        };
        if let Some(to) = &opts.relative_to {
            r.relative_to = Some(r.canonicalize_dir(to)?);
        }
        if opts.base_is_to {
            r.relative_base.clone_from(&r.relative_to);
        } else if let Some(base) = &opts.relative_base {
            let base = r.canonicalize_dir(base)?;
            // --relative-to が --relative-base の下に無ければ、どちらも使わない (絶対パスを出力する)
            match r.relative_to.take() {
                Some(to) if path_prefix(&base, &to) => {
                    r.relative_to = Some(to);
                    r.relative_base = Some(base);
                }
                to => r.relative_base = to,
            }
        }
        Ok(r)
    }

    /// GNU の `realpath_canon`: `-L` なら、字面で正規化した結果からもう一度シンボリックリンクを解決する。
    fn canonicalize(&mut self, name: &OsStr) -> io::Result<Vec<u8>> {
        let mut can = Vec::new();
        self.canonicalize_into(name, &mut can)?;
        Ok(can)
    }

    /// [`Realpath::canonicalize`] の結果を `can` に入れる (バッファを使い回す)。
    fn canonicalize_into(&mut self, name: &OsStr, can: &mut Vec<u8>) -> io::Result<()> {
        let name = osstr::to_bytes(name);
        if self.logical {
            let mut lexical = std::mem::take(&mut self.scratch);
            let r = self
                .canon
                .canonicalize_into(&name, self.mode, self.nolinks, &mut lexical)
                .and_then(|()| {
                    self.canon
                        .canonicalize_into(&lexical, self.mode, false, can)
                });
            self.scratch = lexical;
            r
        } else {
            self.canon
                .canonicalize_into(&name, self.mode, self.nolinks, can)
        }
    }

    /// `--relative-to`・`--relative-base` の値を正規化する。`-e` ならディレクトリでなければエラー。
    fn canonicalize_dir(&mut self, dir: &OsStr) -> Result<Vec<u8>, String> {
        let utf8 = self.utf8;
        let quoted = || shell_quote_os(dir, Style::IfNeeded, utf8);
        let can = self
            .canonicalize(dir)
            .map_err(|e| format!("{}: {}", quoted(), io_error_message(&e)))?;
        if self.mode == Mode::Existing {
            match std::fs::metadata(osstr::from_bytes(&can)) {
                Ok(m) if m.is_dir() => {}
                Ok(_) => {
                    return Err(format!(
                        "{}: {}",
                        quoted(),
                        io_error_message(&canon::not_a_directory())
                    ))
                }
                Err(e) => {
                    return Err(format!(
                        "cannot stat {}: {}",
                        shell_quote(&can, Style::Always, utf8),
                        io_error_message(&e)
                    ))
                }
            }
        }
        Ok(can)
    }

    /// すべてのファイルを処理する。すべて成功したら `true`。
    fn process_all(&mut self, opts: &Options, out: &mut StickyOut) -> bool {
        let mut ok = true;
        let mut line = Vec::new();
        let mut can = Vec::new();
        for name in &opts.files {
            match self.canonicalize_into(name, &mut can) {
                Ok(()) => {
                    line.clear();
                    self.format(&can, &mut line);
                    canon::to_native(&mut line);
                    line.push(opts.line_end);
                    out.write(&line);
                }
                Err(e) => {
                    ok = false;
                    if opts.verbose {
                        out.report_error(format_args!(
                            "{}: {}",
                            shell_quote_os(name, Style::IfNeeded, self.utf8),
                            io_error_message(&e)
                        ));
                    }
                }
            }
        }
        ok
    }

    /// 正規化した名前を (必要なら相対パスにして) `line` に追加する (GNU の `process_path`)。
    fn format(&self, can: &[u8], line: &mut Vec<u8>) {
        if let Some(to) = &self.relative_to {
            let below_base = self
                .relative_base
                .as_deref()
                .is_none_or(|base| path_prefix(base, can));
            if below_base && relpath(can, to, line) {
                return;
            }
        }
        line.extend_from_slice(can);
    }
}
