//! `mv`: ファイルを移動する・名前を変える (GNU coreutils 互換)。
//!
//! GNU の mv.c の移植。名前の変更とコピー (別のファイルシステムへの移動) は cp のライブラリ
//! ([`cp::copy::Copier`]。GNU の copy.c) の `move_mode` で行い、コピーした元の削除は rm の
//! ライブラリ ([`rm::remove_for_move`]。GNU の remove.c) で行う。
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

use std::borrow::Cow;
use std::ffi::OsStr;

use args::{Command, ParseError};
use cp::copy::{Copier, DstState, Reporter};
use cp::options::{CpOptions, Dereference, Interactive, ReflinkType, SparseType};
use cp::sys::{self, Dir};
use fsh_common::backup::{self, BackupType};
use fsh_common::filemode::s_isdir;
use fsh_common::filename::{file_name_concat_into, last_component, strip_trailing_slashes_len};
use fsh_common::getopt::{report_usage_error, UsageError};
use fsh_common::quote::{shell_quote, Style};
use fsh_common::{io_error_message, locale, osstr};

const PROG: &str = "mv";

const HELP: &str = include_str!("help.txt");

/// C の `main`。標準の起動処理を経ずに呼ばれる。
#[cfg(not(test))]
#[no_mangle]
pub extern "C" fn main(
    _argc: std::ffi::c_int,
    _argv: *const *const std::ffi::c_char,
) -> std::ffi::c_int {
    fsh_common::closeout::close_stdout_at_exit(PROG);
    run()
}

fn bytes(s: &OsStr) -> Vec<u8> {
    osstr::to_bytes(s).into_owned()
}

/// 引数のバイト列 (Unix では argv の文字列を写さずに借りる)。
type ArgBytes = Cow<'static, [u8]>;

/// オペランドのバイト列。`strip` が真なら末尾の `/` を除く (`--strip-trailing-slashes`)。
fn operand(s: &'static OsStr, strip: bool) -> ArgBytes {
    let mut b = osstr::to_bytes(s);
    if strip {
        let n = strip_trailing_slashes_len(&b);
        match &mut b {
            Cow::Borrowed(s) => *s = &s[..n],
            Cow::Owned(v) => v.truncate(n),
        }
    }
    b
}

fn write_stdout(data: &[u8]) -> i32 {
    if fsh_common::write_info(PROG, data) {
        0
    } else {
        1
    }
}

fn usage_error(msg: String) -> i32 {
    report_usage_error(PROG, &UsageError(msg));
    1
}

/// GNU の mv.c の `cp_option_init`。
fn mv_option_init() -> CpOptions {
    use std::io::IsTerminal;
    CpOptions {
        copy_as_regular: false,
        reflink_mode: ReflinkType::Auto,
        dereference: Dereference::Never,
        unlink_dest_before_opening: false,
        unlink_dest_after_failed_open: false,
        hard_link: false,
        interactive: Interactive::Unspecified,
        move_mode: true,
        install_mode: false,
        one_file_system: false,
        preserve_ownership: true,
        preserve_links: true,
        preserve_mode: true,
        preserve_timestamps: true,
        explicit_no_preserve_mode: false,
        // SELinux には対応しない (無効な環境と同じ)
        preserve_security_context: false,
        set_security_context: false,
        reduce_diagnostics: false,
        data_copy_required: true,
        require_preserve: false,
        require_preserve_context: false,
        preserve_xattr: true,
        require_preserve_xattr: false,
        recursive: true,
        sparse_mode: SparseType::Auto,
        symbolic_link: false,
        set_mode: false,
        mode: 0,
        stdin_tty: fsh_common::stdin_file().is_ok_and(|f| f.is_terminal()),
        open_dangling_dest_symlink: false,
        update: false,
        verbose: false,
        ..CpOptions::default_for(sys::privileged())
    }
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
    let mut o = match args::parse(
        fsh_common::argv::args_os().skip(1),
        posixly_correct,
        mv_option_init(),
        utf8,
    ) {
        Ok(Command::Run(o)) => *o,
        Ok(Command::Help) => return write_stdout(HELP.as_bytes()),
        Ok(Command::Version) => return write_stdout(fsh_common::version_text(PROG).as_bytes()),
        Err(ParseError::Usage(e)) => {
            report_usage_error(PROG, &e);
            return 1;
        }
        Err(ParseError::Fatal(msg)) => {
            fsh_common::report_error(PROG, msg);
            return 1;
        }
    };
    let files = std::mem::take(&mut o.files);
    let rep = Reporter::new(PROG, utf8, o.x.verbose);
    let mut mv = Mover {
        cp: Copier::new(o.x.clone(), rep),
        utf8,
    };
    let ok = match mv.main(files, &o) {
        Ok(ok) => ok,
        Err(code) => {
            // GNU の atexit (close_stdin) と close_stdout
            mv.close_stdin();
            mv.cp.rep.finish();
            return code;
        }
    };
    let stdin_ok = mv.close_stdin();
    let written = mv.cp.rep.finish();
    if ok && written && stdin_ok {
        0
    } else {
        1
    }
}

/// 移動の状態。
struct Mover {
    cp: Copier,
    utf8: bool,
}

/// rm の表示を cp の表示と同じバッファに書く (`copied 'A' -> 'B'` と `removed 'A'` の順序を保つ)。
struct RmSink<'a> {
    rep: &'a mut Reporter,
    verbose: bool,
}

impl rm::Sink for RmSink<'_> {
    fn verbose(&self) -> bool {
        self.verbose
    }

    fn print(&mut self, data: &[u8]) {
        self.rep.print(data);
    }

    fn error(&mut self, msg: &dyn std::fmt::Display) {
        self.rep.error(msg);
    }
}

impl Mover {
    /// GNU の `close_stdin` (問い合わせで読んだ標準入力を閉じる)。成功なら真。
    fn close_stdin(&mut self) -> bool {
        let stdin_error = self.cp.input.close();
        if let Some(msg) = &stdin_error {
            self.cp.rep.error(msg);
        }
        stdin_error.is_none()
    }

    fn q(&self, s: &[u8]) -> String {
        self.cp.rep.q(s)
    }

    /// 終了コード 1 で終わるエラー (GNU の `error (EXIT_FAILURE, ...)`)。
    fn fatal(&mut self, msg: impl std::fmt::Display) -> i32 {
        self.cp.rep.error(msg);
        1
    }

    /// GNU の mv.c の `main` のオペランドの処理。処理を始める前に終わる場合は終了コードを返す。
    fn main(&mut self, mut files: Vec<&'static OsStr>, o: &args::Options) -> Result<bool, i32> {
        let mut n_files = files.len();
        let mut target_directory = o.target_directory.map(osstr::to_bytes);
        if n_files <= usize::from(target_directory.is_none()) {
            let msg = if n_files == 0 {
                "missing file operand".to_owned()
            } else {
                format!(
                    "missing destination file operand after {}",
                    self.q(&osstr::to_bytes(files[0]))
                )
            };
            return Err(usage_error(msg));
        }

        let mut target_dir = Dir::cwd();
        if o.no_target_directory {
            if target_directory.is_some() {
                return Err(self.fatal(
                    "cannot combine --target-directory (-t) and --no-target-directory (-T)",
                ));
            }
            if 2 < n_files {
                return Err(usage_error(format!(
                    "extra operand {}",
                    self.q(&osstr::to_bytes(files[2]))
                )));
            }
        } else if let Some(t) = &target_directory {
            match Dir::target_directory_operand(t) {
                Ok(d) => target_dir = d,
                Err(e) => {
                    let msg = format!("target directory {}: {}", self.q(t), io_error_message(&e));
                    return Err(self.fatal(msg));
                }
            }
        } else {
            let lastfile = osstr::to_bytes(files[n_files - 1]);
            // 2 個なら、まず名前の変更を試す (作る先が既にあれば失敗する)
            if n_files == 2 {
                let cwd = Dir::cwd();
                self.cp.x.rename_errno = Some(
                    match sys::renameat_noreplace(&cwd, &osstr::to_bytes(files[0]), &cwd, &lastfile)
                    {
                        Ok(()) => 0,
                        Err(e) => sys::errno(&e),
                    },
                );
            }
            if self.cp.x.rename_errno != Some(0) {
                match Dir::target_directory_operand(&lastfile) {
                    Ok(d) => {
                        self.cp.x.rename_errno = None;
                        target_dir = d;
                        target_directory = Some(lastfile);
                        n_files -= 1;
                    }
                    Err(e) => {
                        // 最後のオペランドをディレクトリとして開けない。3 個以上なら、または
                        // ディレクトリなのに開けなかった (O_PATH の無い環境の EACCES) ならエラー
                        let err = sys::errno(&e);
                        if 2 < n_files
                            || (sys::OPEN_DIR_MAY_EACCES
                                && err == sys::EACCES
                                && sys::stat(&lastfile, true).is_ok_and(|s| s_isdir(s.mode)))
                        {
                            let msg =
                                format!("target {}: {}", self.q(&lastfile), io_error_message(&e));
                            return Err(self.fatal(msg));
                        }
                    }
                }
            }
        }
        files.truncate(n_files);

        // rename の末尾の `/` の扱いの違いへの対処 (名前の変更を試した後で除く。GNU と同じ)。
        // オペランドは使うときにバイト列にし、そこで除く
        let strip = o.remove_trailing_slashes;

        let x = &mut self.cp.x;
        if x.interactive == Interactive::AlwaysNo {
            x.update = false;
        }
        if o.make_backups && x.interactive == Interactive::AlwaysNo {
            return Err(usage_error(
                "options --backup and --no-clobber are mutually exclusive".to_owned(),
            ));
        }
        x.backup_type = if o.make_backups {
            let version = o.version_control.map(bytes);
            let env = std::env::var_os("VERSION_CONTROL").map(|v| bytes(&v));
            match backup::xget_version("backup type", version.as_deref(), env.as_deref(), self.utf8)
            {
                Ok(t) => t,
                Err(e) => {
                    report_usage_error(PROG, &e);
                    return Err(1);
                }
            }
        } else {
            BackupType::None
        };
        let suffix = o.backup_suffix.map(bytes);
        let env = std::env::var_os("SIMPLE_BACKUP_SUFFIX").map(|v| bytes(&v));
        x.backup_suffix = backup::simple_backup_suffix(suffix.as_deref(), env.as_deref());

        let mut ok = true;
        if let Some(target_directory) = target_directory {
            // 2 個以上を移動するときだけ、作った先の表を使う
            if 2 <= n_files {
                self.cp.dest_info_init();
            }
            let mut dest = Vec::new();
            for (i, &source) in files.iter().enumerate() {
                self.cp.x.last_file = i + 1 == n_files;
                let source = operand(source, strip);
                let base = last_component(&source);
                let rel = file_name_concat_into(&target_directory, base, &mut dest);
                dest.truncate(rel + strip_trailing_slashes_len(&dest[rel..]));
                ok &= self.do_move(&source, &dest, &target_dir, rel);
            }
        } else {
            self.cp.x.last_file = true;
            let (source, dest) = (operand(files[0], strip), operand(files[1], strip));
            ok = self.do_move(&source, &dest, &Dir::cwd(), 0);
        }
        Ok(ok)
    }

    /// GNU の `do_move`: `source` を `dest` (`dir` からの `dest[rel_off..]`) へ移動する。
    /// 別のファイルシステムへの移動ではコピーしてから元を削除する。
    fn do_move(&mut self, source: &[u8], dest: &[u8], dir: &Dir, rel_off: usize) -> bool {
        let r = self.cp.copy(source, dest, dir, rel_off, DstState::Unknown);
        if !r.ok {
            return false;
        }
        if r.copy_into_self {
            // 自分自身の中へは移動しない (エラーは表示済み)
            return false;
        }
        if r.rename_succeeded {
            // 名前の変更で済んだか、移動しないことにした
            return true;
        }
        // コピーしたので元を削除する (GNU の rm_option_init の設定で remove.c の rm)
        let verbose = self.cp.x.verbose;
        let utf8 = self.utf8;
        let mut sink = RmSink {
            rep: &mut self.cp.rep,
            verbose,
        };
        match rm::remove_for_move(PROG, &[osstr::from_bytes(source)], utf8, &mut sink) {
            Ok(ok) => ok,
            Err(e) => {
                // GNU は `failed to get attributes of '/'` で終了する
                let msg = format!(
                    "failed to get attributes of {}: {}",
                    shell_quote(b"/", Style::Always, utf8),
                    io_error_message(&e)
                );
                self.cp.rep.error(msg);
                // GNU の atexit (close_stdin) と close_stdout
                self.close_stdin();
                self.cp.rep.finish();
                fsh_common::closeout::exit(1);
            }
        }
    }
}
