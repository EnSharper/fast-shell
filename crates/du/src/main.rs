//! `du`: ファイルとディレクトリの使用量を集計する (GNU coreutils 互換)。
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
mod du;
mod exclude;
mod mounts;

use std::ffi::OsString;
use std::fs::File;
use std::io::{BufRead, BufReader};

use args::{Command, Env, Options};
use fsh_common::environ::getenv;
use fsh_common::fts::Follow;
use fsh_common::quote::{shell_quote, Style};
use fsh_common::{io_error_message, locale, osstr};

const PROG: &str = "du";

const HELP: &str = "\
Usage: du [OPTION]... [FILE]...
  or:  du [OPTION]... --files0-from=F
Summarize device usage of the set of FILEs, recursively for directories.

Mandatory arguments to long options are mandatory for short options too.
  -0, --null            end each output line with NUL, not newline
  -a, --all             write counts for all files, not just directories
      --apparent-size   print apparent sizes rather than device usage; although
                          the apparent size is usually smaller, it may be
                          larger due to holes in ('sparse') files, internal
                          fragmentation, indirect blocks, and the like
  -B, --block-size=SIZE  scale sizes by SIZE before printing them; e.g.,
                           '-BM' prints sizes in units of 1,048,576 bytes;
                           see SIZE format below
  -b, --bytes           equivalent to '--apparent-size --block-size=1'
  -c, --total           produce a grand total
  -D, --dereference-args  dereference only symlinks that are listed on the
                          command line
  -d, --max-depth=N     print the total for a directory (or file, with --all)
                          only if it is N or fewer levels below the command
                          line argument;  --max-depth=0 is the same as
                          --summarize
      --files0-from=F   summarize device usage of the
                          NUL-terminated file names specified in file F;
                          if F is -, then read names from standard input
  -H                    equivalent to --dereference-args (-D)
  -h, --human-readable  print sizes in human readable format (e.g., 1K 234M 2G)
      --inodes          list inode usage information instead of block usage
  -k                    like --block-size=1K
  -L, --dereference     dereference all symbolic links
  -l, --count-links     count sizes many times if hard linked
  -m                    like --block-size=1M
  -P, --no-dereference  don't follow any symbolic links (this is the default)
  -S, --separate-dirs   for directories do not include size of subdirectories
      --si              like -h, but use powers of 1000 not 1024
  -s, --summarize       display only a total for each argument
  -t, --threshold=SIZE  exclude entries smaller than SIZE if positive,
                          or entries greater than SIZE if negative
      --time            show time of the last modification of any file in the
                          directory, or any of its subdirectories
      --time=WORD       show time as WORD instead of modification time:
                          atime, access, use, ctime or status
      --time-style=STYLE  show times using STYLE, which can be:
                            full-iso, long-iso, iso, or +FORMAT;
                            FORMAT is interpreted like in 'date'
  -X, --exclude-from=FILE  exclude files that match any pattern in FILE
      --exclude=PATTERN    exclude files that match PATTERN
  -x, --one-file-system    skip directories on different file systems
      --help        display this help and exit
      --version     output version information and exit

Display values are in units of the first available SIZE from --block-size,
and the DU_BLOCK_SIZE, BLOCK_SIZE and BLOCKSIZE environment variables.
Otherwise, units default to 1024 bytes (or 512 if POSIXLY_CORRECT is set).

The SIZE argument is an integer and optional unit (example: 10K is 10*1024).
Units are K,M,G,T,P,E,Z,Y,R,Q (powers of 1024) or KB,MB,... (powers of 1000).
Binary prefixes can be used, too: KiB=K, MiB=M, and so on.

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// `--help`・`--version` を標準出力に書く (失敗したら GNU と同じく原因付きの `write error`)。
fn write_out(data: &[u8]) -> i32 {
    if fsh_common::write_info(PROG, data) {
        0
    } else {
        1
    }
}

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
    let env = Env {
        posixly_correct: std::env::var_os("POSIXLY_CORRECT").is_some(),
        utf8,
        getenv: &getenv,
    };
    let parsed = args::parse(std::env::args_os().skip(1), &env);
    for m in &parsed.messages {
        match m.strip_prefix(b"\0") {
            // `du: ` を付けない行
            Some(line) => {
                let mut line = line.to_vec();
                line.push(b'\n');
                fsh_common::closeout::write_stderr(&line);
            }
            None => fsh_common::report_error_bytes(PROG, m),
        }
    }
    let o = match parsed.command {
        Command::Run(o) => o,
        Command::Help => return write_out(HELP.as_bytes()),
        Command::Version => {
            let v = fsh_common::version_text(PROG);
            return write_out(v.as_bytes());
        }
        Command::Usage => {
            fsh_common::report_try_help(PROG);
            return 1;
        }
        Command::Fatal => return 1,
    };
    run(o, utf8)
}

/// 処理する名前の列 (gnulib の `argv_iter`)。
enum Names {
    Argv(std::vec::IntoIter<OsString>),
    Stream {
        reader: BufReader<File>,
        /// 読んだ名前の数 (`argv_iter_n_args`)。
        n: usize,
        done: bool,
    },
}

/// 次の名前。読み込みに失敗したら `Err`。
fn next_name(names: &mut Names) -> Option<std::io::Result<Vec<u8>>> {
    match names {
        Names::Argv(it) => it.next().map(|s| Ok(osstr::to_bytes(&s).into_owned())),
        Names::Stream { reader, n, done } => {
            if *done {
                return None;
            }
            let mut buf = Vec::new();
            match reader.read_until(0, &mut buf) {
                Ok(0) => {
                    *done = true;
                    None
                }
                Ok(_) => {
                    if buf.last() == Some(&0) {
                        buf.pop();
                    }
                    *n += 1;
                    Some(Ok(buf))
                }
                Err(e) => {
                    *done = true;
                    Some(Err(e))
                }
            }
        }
    }
}

fn run(mut o: Box<Options>, utf8: bool) -> i32 {
    let mut ok = true;
    let files0_from = o.files0_from.take();
    let files = std::mem::take(&mut o.files);
    let (mut names, hash_all) = match &files0_from {
        Some(f) => {
            let file = if f == "-" {
                fsh_common::stdin_file()
            } else {
                File::open(f)
            };
            match file {
                Ok(file) => (
                    Names::Stream {
                        reader: BufReader::with_capacity(fsh_common::IN_BUF_SIZE, file),
                        n: 0,
                        done: false,
                    },
                    true,
                ),
                Err(e) => {
                    fsh_common::report_error(
                        PROG,
                        format!(
                            "cannot open {} for reading: {}",
                            shell_quote(&osstr::to_bytes(f), Style::Always, utf8),
                            io_error_message(&e)
                        ),
                    );
                    return 1;
                }
            }
        }
        None => {
            // 引数が複数あるか、すべてのリンクを辿るなら、リンクが 1 つのファイルも複数回現れうる
            let hash_all = files.len() > 1 || o.follow == Follow::Logical;
            let files = if files.is_empty() {
                vec![OsString::from(".")]
            } else {
                files
            };
            (Names::Argv(files.into_iter()), hash_all)
        }
    };
    let from_stdin = files0_from.as_deref().is_some_and(|f| f == "-");
    let files0_shown = files0_from
        .as_deref()
        .map(|f| shell_quote(&osstr::to_bytes(f), Style::IfNeeded, utf8));

    let mut du = du::Du::new(o, utf8, hash_all);
    while let Some(name) = next_name(&mut names) {
        let name = match name {
            Ok(n) => n,
            Err(e) => {
                du.error(format!(
                    "{}: read error: {}",
                    files0_shown.as_deref().unwrap_or(""),
                    io_error_message(&e)
                ));
                ok = false;
                break;
            }
        };
        let mut skip = false;
        if from_stdin && name == b"-" {
            du.error(format!(
                "when reading file names from stdin, no file name of {} allowed",
                shell_quote(&name, Style::Always, utf8)
            ));
            skip = true;
        }
        if name.is_empty() {
            match (&files0_shown, &names) {
                (Some(shown), Names::Stream { n, .. }) => {
                    du.error(format!("{shown}:{n}: invalid zero-length file name"));
                }
                _ => du.error("invalid zero-length file name"),
            }
            skip = true;
        }
        if skip {
            ok = false;
        } else {
            ok &= du.du_file(&osstr::from_bytes(&name));
        }
    }

    if du.has_total() {
        du.print_size_total();
    }
    if !du.finish() {
        fsh_common::report_close_stdout_write_error(PROG);
        return 1;
    }
    if ok {
        0
    } else {
        1
    }
}
