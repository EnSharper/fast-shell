//! `sort`: テキストファイルの行を並べ替える (GNU coreutils 互換)。

mod args;
mod bignum;
mod compare;
mod debug;
mod engine;
mod f80;
mod input;
mod key;
mod sys;
mod tempfile;
mod width;

use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::process::ExitCode;

use args::{ArgError, Command, Env, Options};
use compare::Comparator;
use engine::{MergeInput, Output, Settings};
use fsh_common::quote::{locale_quote, locale_quote_bytes, shell_quote_os, Style};
use fsh_common::{io_error_message, locale, osstr, posixver};
use input::{die, Failure};
use key::{Ignore, Key};
use md5::{Digest, Md5};
use tempfile::TempFactory;

const PROG: &str = "sort";

/// 異常終了の終了コード (GNU の `SORT_FAILURE`)。
const SORT_FAILURE: u8 = 2;

const HELP: &str = "\
Usage: sort [OPTION]... [FILE]...
  or:  sort [OPTION]... --files0-from=F
Write sorted concatenation of all FILE(s) to standard output.

With no FILE, or when FILE is -, read standard input.

Mandatory arguments to long options are mandatory for short options too.
Ordering options:

  -b, --ignore-leading-blanks  ignore leading blanks
  -d, --dictionary-order      consider only blanks and alphanumeric characters
  -f, --ignore-case           fold lower case to upper case characters
  -g, --general-numeric-sort  compare according to general numerical value
  -i, --ignore-nonprinting    consider only printable characters
  -M, --month-sort            compare (unknown) < 'JAN' < ... < 'DEC'
  -h, --human-numeric-sort    compare human readable numbers (e.g., 2K 1G)
  -n, --numeric-sort          compare according to string numerical value
  -R, --random-sort           shuffle, but group identical keys.  See shuf(1)
      --random-source=FILE    get random bytes from FILE
  -r, --reverse               reverse the result of comparisons
      --sort=WORD             sort according to WORD:
                                general-numeric -g, human-numeric -h, month -M,
                                numeric -n, random -R, version -V
  -V, --version-sort          natural sort of (version) numbers within text

Other options:

      --batch-size=NMERGE   merge at most NMERGE inputs at once;
                            for more use temp files
  -c, --check, --check=diagnose-first  check for sorted input; do not sort
  -C, --check=quiet, --check=silent  like -c, but do not report first bad line
      --compress-program=PROG  compress temporaries with PROG;
                              decompress them with PROG -d
      --debug               annotate the part of the line used to sort,
                              and warn about questionable usage to stderr
      --files0-from=F       read input from the files specified by
                            NUL-terminated names in file F;
                            If F is - then read names from standard input
  -k, --key=KEYDEF          sort via a key; KEYDEF gives location and type
  -m, --merge               merge already sorted files; do not sort
  -o, --output=FILE         write result to FILE instead of standard output
  -s, --stable              stabilize sort by disabling last-resort comparison
  -S, --buffer-size=SIZE    use SIZE for main memory buffer
  -t, --field-separator=SEP  use SEP instead of non-blank to blank transition
  -T, --temporary-directory=DIR  use DIR for temporaries, not $TMPDIR or /tmp;
                              multiple options specify multiple directories
      --parallel=N          change the number of sorts run concurrently to N
  -u, --unique              with -c, check for strict ordering;
                              without -c, output only the first of an equal run
  -z, --zero-terminated     line delimiter is NUL, not newline
      --help        display this help and exit
      --version     output version information and exit

KEYDEF is F[.C][OPTS][,F[.C][OPTS]] for start and stop position, where F is a
field number and C a character position in the field; both are origin 1, and
the stop position defaults to the line's end.  If neither -t nor -b is in
effect, characters in a field are counted from the beginning of the preceding
whitespace.  OPTS is one or more single-letter ordering options [bdfgiMhnRrV],
which override global ordering options for that key.  If no key is given, use
the entire line as the key.  Use --debug to diagnose incorrect key usage.

SIZE may be followed by the following multiplicative suffixes:
% 1% of memory, b 1, K 1024 (default), and so on for M, G, T, P, E, Z, Y, R, Q.

*** WARNING ***
The locale specified by the environment affects sort order.
Set LC_ALL=C to get the traditional sort order that uses
native byte values.

fast-shell: <https://github.com/EnSharper/fast-shell>
";

fn main() -> ExitCode {
    sys::limit_malloc_arenas();
    let utf8 = locale::ctype_is_utf8();
    let loc = sys::locale_info();
    let env = Env {
        posixly_correct: std::env::var_os("POSIXLY_CORRECT").is_some(),
        posix2_version: posixver::posix2_version(),
        utf8,
        open_max: sys::open_max(),
        physmem_total: sys::physmem_total(),
    };
    let opts = match args::parse(std::env::args_os().skip(1), env) {
        Ok(Command::Run(o)) => o,
        Ok(Command::Help) => return write_stdout(HELP.as_bytes()),
        Ok(Command::Version) => {
            return write_stdout(
                format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).as_bytes(),
            )
        }
        Err(ArgError::Usage(e)) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return ExitCode::from(SORT_FAILURE);
        }
        Err(ArgError::ArgMatch(e)) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return ExitCode::FAILURE;
        }
        Err(ArgError::Fatal(msg)) => {
            fsh_common::report_error_bytes(PROG, &msg);
            return ExitCode::from(SORT_FAILURE);
        }
    };
    match run(*opts, utf8, &loc) {
        Ok(code) => code,
        Err(Failure::Fatal(msg)) => {
            fsh_common::report_error_bytes(PROG, &msg);
            ExitCode::from(SORT_FAILURE)
        }
        Err(Failure::BrokenPipe) => ExitCode::SUCCESS,
    }
}

fn write_stdout(data: &[u8]) -> ExitCode {
    let mut out = io::stdout().lock();
    match out.write_all(data).and_then(|()| out.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if fsh_common::is_broken_pipe(&e) => ExitCode::SUCCESS,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            ExitCode::FAILURE
        }
    }
}

/// `--files0-from` のファイルからファイル名を読む。
fn read_files0(name: &OsStr, files: &[OsString], utf8: bool) -> Result<Vec<OsString>, Failure> {
    if let Some(first) = files.first() {
        fsh_common::report_error(
            PROG,
            format!(
                "extra operand {}",
                shell_quote_os(first, Style::Always, utf8)
            ),
        );
        let _ = writeln!(
            io::stderr(),
            "file operands cannot be combined with --files0-from\n\
             Try '{PROG} --help' for more information."
        );
        return Err(Failure::Fatal(Vec::new()));
    }
    let mut inp = input::open(name, utf8)?;
    let mut data = Vec::new();
    if inp.read_to_end(&mut data).is_err() {
        return Err(Failure::fatal(format!(
            "cannot read file names from {}",
            shell_quote_os(name, Style::Always, utf8)
        )));
    }
    let mut toks: Vec<&[u8]> = data.split(|&c| c == 0).collect();
    if data.last() == Some(&0) || data.is_empty() {
        toks.pop();
    }
    if toks.is_empty() {
        return Err(Failure::fatal(format!(
            "no input from {}",
            shell_quote_os(name, Style::Always, utf8)
        )));
    }
    for (i, t) in toks.iter().enumerate() {
        if *t == b"-" {
            return Err(Failure::fatal(format!(
                "when reading file names from stdin, no file name of {} allowed",
                shell_quote_os(OsStr::new("-"), Style::Always, utf8)
            )));
        }
        if t.is_empty() {
            return Err(Failure::fatal(format!(
                "{}:{}: invalid zero-length file name",
                shell_quote_os(name, Style::IfNeeded, utf8),
                i + 1
            )));
        }
    }
    Ok(toks.into_iter().map(osstr::from_bytes).collect())
}

/// `-R` の MD5 の初期状態 (GNU の `random_md5_state_init`)。
fn random_state(source: Option<&OsStr>, utf8: bool) -> Result<Md5, Failure> {
    let mut buf = [0u8; 16];
    match source {
        Some(name) => {
            let mut f = match File::open(name) {
                Ok(f) => f,
                Err(e) => return Err(die("open failed", Some(name), &e, utf8)),
            };
            let mut got = 0;
            while got < buf.len() {
                match f.read(&mut buf[got..]) {
                    Ok(0) => {
                        return Err(Failure::fatal(format!(
                            "{}: end of file",
                            locale_quote_bytes(&osstr::to_bytes(name), utf8)
                        )))
                    }
                    Ok(n) => got += n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => {
                        return Err(Failure::fatal(format!(
                            "{}: read error: {}",
                            locale_quote_bytes(&osstr::to_bytes(name), utf8),
                            io_error_message(&e)
                        )))
                    }
                }
            }
        }
        None => {
            use std::hash::{BuildHasher, Hasher};
            for chunk in buf.chunks_mut(8) {
                let mut h = std::collections::hash_map::RandomState::new().build_hasher();
                h.write_u128(
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |d| d.as_nanos()),
                );
                h.write_u32(std::process::id());
                chunk.copy_from_slice(&h.finish().to_le_bytes());
            }
        }
    }
    let mut md5 = Md5::new();
    md5.update(buf);
    Ok(md5)
}

/// 並べ替えの指定の組み合わせを確かめる (GNU の `check_ordering_compatibility`)。
fn check_ordering_compatibility(keys: &[Key]) -> Result<(), Failure> {
    for key in keys {
        let n = u8::from(key.numeric)
            + u8::from(key.general_numeric)
            + u8::from(key.human_numeric)
            + u8::from(key.month)
            + u8::from(key.version || key.random || key.ignore != Ignore::None);
        if n > 1 {
            let k = Key {
                skipsblanks: false,
                skipeblanks: false,
                reverse: false,
                ..*key
            };
            return Err(Failure::fatal(format!(
                "options '-{}' are incompatible",
                k.to_opts()
            )));
        }
    }
    Ok(())
}

/// 入力が読めるか確かめる (GNU の `check_inputs`)。
fn check_inputs(files: &[OsString], utf8: bool) -> Result<(), Failure> {
    for f in files {
        if f == "-" {
            continue;
        }
        if let Err(e) = readable(f) {
            return Err(die("cannot read", Some(f), &e, utf8));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn readable(name: &OsStr) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(name.as_bytes())
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: c は NUL 終端の文字列。
    if unsafe { libc::access(c.as_ptr(), libc::R_OK) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(unix))]
fn readable(name: &OsStr) -> io::Result<()> {
    match std::fs::metadata(name) {
        Ok(m) if m.is_dir() => Ok(()),
        _ => File::open(name).map(drop),
    }
}

/// 標準出力を `File` として取得する。Unix では記述子を複製しない (記述子の上限が低いときに
/// 一時ファイルや入力に使える記述子を減らさないため。GNU も複製しない)。
fn stdout_without_dup() -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::fd::FromRawFd;
        // SAFETY: 記述子 1 は起動時から開いている (閉じていれば Rust の起動処理が /dev/null を
        // 開く)。この File は出力が終わるまで使い、閉じるのは処理の最後で、その後に標準出力へ
        // 書くことは無い。
        Ok(unsafe { File::from_raw_fd(1) })
    }
    #[cfg(not(unix))]
    {
        fsh_common::stdout_file()
    }
}

/// 標準出力のファイルの識別子 (`-m` の入力が出力先と同じかの判定に使う)。
fn stdout_id() -> Option<sys::FileId> {
    #[cfg(unix)]
    {
        use std::os::fd::FromRawFd;
        // SAFETY: 記述子 1 は起動時から開いている (閉じていれば Rust の起動処理が /dev/null を
        // 開く)。ManuallyDrop で包むので、この File を捨てても記述子は閉じない。
        let f = std::mem::ManuallyDrop::new(unsafe { File::from_raw_fd(1) });
        sys::file_id(&f)
    }
    #[cfg(not(unix))]
    {
        fsh_common::stdout_file()
            .ok()
            .and_then(|f| sys::file_id(&f))
    }
}

/// 出力ファイルを (切り詰めずに) 開く (GNU の `check_output`)。
fn check_output(outfile: Option<&OsStr>, utf8: bool) -> Result<Output, Failure> {
    match outfile {
        Some(name) => match OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(name)
        {
            Ok(f) => Ok(Output::new(f, Some(name.to_owned()))),
            Err(e) => Err(die("open failed", Some(name), &e, utf8)),
        },
        None => {
            let f = stdout_without_dup().map_err(|e| die("open failed", None, &e, utf8))?;
            Ok(Output::new(f, None))
        }
    }
}

/// `-m` の入力 `name` が出力先と同じファイルか (GNU の `avoid_trashing_input` の判定)。
/// `out_id` は出力先のファイルの識別子。
fn same_as_output(name: &OsStr, outfile: Option<&OsStr>, out_id: Option<sys::FileId>) -> bool {
    if outfile.is_some_and(|o| o == name) && name != "-" {
        return true;
    }
    out_id.is_some_and(|out| sys::file_id_of(name) == Some(out))
}

fn run(o: Options, utf8: bool, loc: &sys::LocaleInfo) -> Result<ExitCode, Failure> {
    let Options {
        mut keys,
        gkey,
        tab,
        checkonly,
        merge,
        unique,
        stable,
        debug,
        outfile,
        random_source,
        compress_program,
        files0_from,
        mut files,
        mut sort_size,
        mut temp_dirs,
        nthreads,
        nmerge,
        eol,
    } = o;

    if let Some(name) = &files0_from {
        files = match read_files0(name, &files, utf8) {
            Err(Failure::Fatal(m)) if m.is_empty() => return Ok(ExitCode::from(SORT_FAILURE)),
            r => r?,
        };
    }

    // 全体の指定をキーに引き継ぐ
    let mut need_random = false;
    for key in &mut keys {
        if key.is_default_compare() && !key.reverse {
            key.ignore = gkey.ignore;
            key.translate = gkey.translate;
            key.skipsblanks = gkey.skipsblanks;
            key.skipeblanks = gkey.skipeblanks;
            key.month = gkey.month;
            key.numeric = gkey.numeric;
            key.general_numeric = gkey.general_numeric;
            key.human_numeric = gkey.human_numeric;
            key.version = gkey.version;
            key.random = gkey.random;
            key.reverse = gkey.reverse;
        }
        need_random |= key.random;
    }
    let mut gkey_only = false;
    if keys.is_empty() && !gkey.is_default_compare() {
        gkey_only = true;
        keys.push(gkey);
        need_random |= gkey.random;
    }

    check_ordering_compatibility(&keys)?;

    let hard_collate = loc.collate != "C" && loc.collate != "POSIX";
    if debug {
        if checkonly.is_some() || outfile.is_some() {
            let c = checkonly.map_or('o', char::from);
            return Err(Failure::fatal(format!(
                "options '-{c} --debug' are incompatible"
            )));
        }
        if !loc.ok {
            fsh_common::report_error(PROG, "failed to set locale");
        }
        if hard_collate {
            fsh_common::report_error(
                PROG,
                format!(
                    "text ordering performed using {} sorting rules",
                    locale_quote(&loc.collate, utf8)
                ),
            );
        } else {
            fsh_common::report_error(PROG, "text ordering performed using simple byte comparison");
        }
        debug::key_warnings(&keys, &gkey, gkey_only, tab, stable, unique, utf8);
    }

    let random = if need_random {
        Some(random_state(random_source.as_deref(), utf8)?)
    } else {
        None
    };

    if temp_dirs.is_empty() {
        temp_dirs.push(match std::env::var_os("TMPDIR") {
            Some(d) => d,
            None if cfg!(windows) => std::env::temp_dir().into_os_string(),
            None => OsString::from("/tmp"),
        });
    }
    if files.is_empty() {
        files.push(OsString::from("-"));
    }
    if sort_size > 0 {
        sort_size = sort_size.max(args::min_sort_size(nmerge));
    }

    let cmp = Comparator {
        keys,
        tab,
        reverse: gkey.reverse,
        stable,
        unique,
        hard_collate,
        random_state: random,
    };
    let temps = TempFactory::new(temp_dirs, compress_program, utf8, sys::max_open_temps());
    let threads = if nthreads == 0 {
        sys::num_processors().min(8)
    } else {
        nthreads
    };
    let budget = if sort_size > 0 {
        sort_size
    } else {
        sys::default_sort_size(args::min_sort_size(nmerge))
    };
    let set = Settings {
        cmp: &cmp,
        eol,
        debug,
        utf8,
        nthreads: usize::try_from(threads)
            .unwrap_or(usize::MAX)
            .clamp(1, 1024),
        nmerge: nmerge as usize,
        budget: usize::try_from(budget).unwrap_or(usize::MAX),
        temps: &temps,
        // GNU の merge_node は 64 ビットで 128 バイト。スレッドあたり 2 個を確保する
        threads_oom: threads as f64 * 256.0 > sys::physmem_total(),
    };

    if let Some(c) = checkonly {
        if files.len() > 1 {
            return Err(Failure::fatal(format!(
                "extra operand {} not allowed with -{}",
                shell_quote_os(&files[1], Style::Always, utf8),
                char::from(c)
            )));
        }
        if outfile.is_some() {
            return Err(Failure::fatal(format!(
                "options '-{}o' are incompatible",
                char::from(c)
            )));
        }
        let ordered = set.check(&files[0], c == b'c')?;
        return Ok(if ordered {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        });
    }

    check_inputs(&files, utf8)?;
    let mut output = check_output(outfile.as_deref(), utf8)?;

    if merge {
        let mut inputs: Vec<MergeInput> = files.into_iter().map(MergeInput::File).collect();
        let out_id = match outfile.as_deref() {
            Some(name) => sys::file_id_of(name),
            None => stdout_id(),
        };
        engine::avoid_trashing_input(&set, &mut inputs, |name| {
            same_as_output(name, outfile.as_deref(), out_id)
        })?;
        set.merge(inputs, &mut output)?;
    } else {
        set.sort(&files, &mut output)?;
    }
    output.finish(utf8)?;
    Ok(ExitCode::SUCCESS)
}
