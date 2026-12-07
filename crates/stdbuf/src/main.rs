//! `stdbuf`: 標準入出力のバッファリングを変えてコマンドを実行する (GNU coreutils 互換)。
//!
//! MODE を検査して環境変数 `_STDBUF_I`・`_STDBUF_O`・`_STDBUF_E` に置き、共有ライブラリ
//! `libstdbuf` (crates/libstdbuf) を `LD_PRELOAD` (macOS は `DYLD_INSERT_LIBRARIES`) に加えてから
//! COMMAND を `execvp` で実行する。COMMAND の中で libstdbuf の初期化関数が環境変数を読み、
//! libc の `setvbuf` でバッファリングを変える。
//!
//! 起動時間を短くするため、Rust の標準の起動処理 (`lang_start`) を省いて `#![no_main]` で
//! C の `main` を直接定義する (`true`・`nohup` と同じ)。標準の起動処理は SIGPIPE を無視に変えて
//! しまい、それが `exec` したコマンドに引き継がれる点でも都合が悪い。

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
mod diag;

use args::{Command, Error, Options};
use fsh_common::{is_broken_pipe, locale};

const PROG: &str = "stdbuf";

/// stdbuf 自体のエラー (GNU の `EXIT_CANCELED`)。
const EXIT_CANCELED: i32 = 125;

const HELP: &str = "\
Usage: stdbuf OPTION... COMMAND
Run COMMAND, with modified buffering operations for its standard streams.

Mandatory arguments to long options are mandatory for short options too.
  -i, --input=MODE   adjust standard input stream buffering
  -o, --output=MODE  adjust standard output stream buffering
  -e, --error=MODE   adjust standard error stream buffering
      --help        display this help and exit
      --version     output version information and exit

If MODE is 'L' the corresponding stream will be line buffered.
This option is invalid with standard input.

If MODE is '0' the corresponding stream will be unbuffered.

Otherwise MODE is a number which may be followed by one of the following:
KB 1000, K 1024, MB 1000*1000, M 1024*1024, and so on for G,T,P,E,Z,Y,R,Q.
Binary prefixes can be used, too: KiB=K, MiB=M, and so on.
In this case the corresponding stream will be fully buffered with the buffer
size set to MODE bytes.

NOTE: If COMMAND adjusts the buffering of its standard streams ('tee' does
for example) then that will override corresponding changes by 'stdbuf'.
Also some filters (like 'dd' and 'cat' etc.) don't use streams for I/O,
and are thus unaffected by 'stdbuf' settings.

Exit status:
  125  if the stdbuf command itself fails
  126  if COMMAND is found but cannot be invoked
  127  if COMMAND cannot be found
  -    the exit status of COMMAND otherwise

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// C の `main`。標準の起動処理を経ずに呼ばれる。
#[cfg(not(test))]
#[no_mangle]
pub extern "C" fn main(
    _argc: std::ffi::c_int,
    _argv: *const *const std::ffi::c_char,
) -> std::ffi::c_int {
    let status = run();
    // GNU の close_stdout と同じく、標準エラーへの書き込みに失敗していたら stdbuf 自体のエラー
    if diag::failed() {
        EXIT_CANCELED
    } else {
        status
    }
}

/// コマンド本体。終了コードを返す (コマンドを実行できたら戻らない)。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn run() -> i32 {
    // GNU は起動時に setlocale するため、引用符はロケールで決まる
    let utf8 = locale::ctype_is_utf8();
    let opts = match args::parse(std::env::args_os().skip(1), utf8) {
        Ok(Command::Run(opts)) => opts,
        Ok(Command::Help) => return write_stdout(HELP.as_bytes()),
        Ok(Command::Version) => {
            let v = format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION"));
            return write_stdout(v.as_bytes());
        }
        Err(Error::Usage(msg)) => return diag::usage_error(PROG, &msg, EXIT_CANCELED),
        Err(Error::Fatal(msg)) => {
            diag::error(PROG, msg.as_bytes());
            return EXIT_CANCELED;
        }
    };
    // 少なくとも 1 つのコマンドが要る
    if opts.command.is_empty() {
        return diag::usage_error(PROG, "missing operand", EXIT_CANCELED);
    }
    if opts.modes.iter().all(Option::is_none) {
        return diag::usage_error(
            PROG,
            "you must specify a buffering mode option",
            EXIT_CANCELED,
        );
    }
    sys::run(&opts, utf8)
}

/// 標準出力に `data` を書く。GNU の close_stdout と同じく、失敗したら stdbuf 自体のエラー。
fn write_stdout(data: &[u8]) -> i32 {
    // コマンドを実行しないので、他のコマンドと同じく SIGPIPE を無視して EPIPE で静かに終了する
    fsh_common::signal::ignore_sigpipe();
    match fsh_common::write_stdout(data) {
        Ok(()) => 0,
        Err(e) if is_broken_pipe(&e) => 0,
        Err(e) => {
            diag::error_with(PROG, b"write error", &e);
            EXIT_CANCELED
        }
    }
}

/// gnulib の `last_component`: 先頭の `/` を飛ばし、最後の要素の先頭の位置を返す。
#[cfg(unix)]
fn last_component(file: &[u8]) -> usize {
    let mut base = file.iter().take_while(|&&b| b == b'/').count();
    let mut after_slash = false;
    for (i, &b) in file.iter().enumerate().skip(base) {
        if b == b'/' {
            after_slash = true;
        } else if after_slash {
            base = i;
            after_slash = false;
        }
    }
    base
}

/// gnulib の `dir_name` (`mdir_name`): `file` のディレクトリ部分。
///
/// 最後の要素とその前の `/` の並びを除く (先頭の `/` は 1 つ残す)。何も残らなければ `.`。
#[cfg(unix)]
fn dir_name(file: &[u8]) -> Vec<u8> {
    let prefix = usize::from(file.first() == Some(&b'/'));
    let mut len = last_component(file);
    while prefix < len && file[len - 1] == b'/' {
        len -= 1;
    }
    if len == 0 {
        b".".to_vec()
    } else {
        file[..len].to_vec()
    }
}

#[cfg(unix)]
mod sys {
    //! Unix: 環境変数を設定し、`execvp` でコマンドに置き換わる。

    use std::ffi::{c_char, CString, OsStr, OsString};
    use std::io;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    use fsh_common::quote::locale_quote_bytes;

    use crate::{diag, dir_name, Options, EXIT_CANCELED, PROG};

    /// コマンドが見つかったが実行できない (`EXIT_CANNOT_INVOKE`)。
    const EXIT_CANNOT_INVOKE: i32 = 126;
    /// コマンドが見つからない (`EXIT_ENOENT`)。
    const EXIT_ENOENT: i32 = 127;

    /// 共有ライブラリのファイル名 (GNU は `libstdbuf.so` に固定している。macOS の Cargo は
    /// `.dylib` で作る)。
    #[cfg(not(target_vendor = "apple"))]
    const LIB_NAME: &[u8] = b"libstdbuf.so";
    #[cfg(target_vendor = "apple")]
    const LIB_NAME: &[u8] = b"libstdbuf.dylib";

    /// 共有ライブラリを読み込ませる環境変数。
    #[cfg(not(target_vendor = "apple"))]
    const PRELOAD_ENV: &str = "LD_PRELOAD";
    #[cfg(target_vendor = "apple")]
    const PRELOAD_ENV: &str = "DYLD_INSERT_LIBRARIES";

    /// `PRELOAD_ENV` の値の区切り文字 (glibc の ld.so は空白と `:`、dyld は `:` で区切る)。
    #[cfg(not(target_vendor = "apple"))]
    const PRELOAD_SEPARATORS: &[u8] = b" :";
    #[cfg(target_vendor = "apple")]
    const PRELOAD_SEPARATORS: &[u8] = b":";
    /// ライブラリのパスが区切り文字を含むときのエラーの理由。
    #[cfg(not(target_vendor = "apple"))]
    const SEPARATOR_REASON: &str = "the path contains a space or ':'";
    #[cfg(target_vendor = "apple")]
    const SEPARATOR_REASON: &str = "the path contains ':'";

    /// MODE を渡す環境変数の名前 (fd の順)。
    const MODE_ENV: [&str; 3] = ["_STDBUF_I", "_STDBUF_O", "_STDBUF_E"];

    pub fn run(opts: &Options, utf8: bool) -> i32 {
        for (name, mode) in MODE_ENV.iter().zip(opts.modes) {
            if let Some(mode) = mode {
                std::env::set_var(name, mode.env_value());
            }
        }

        let Some(lib) = find_library() else {
            let msg = format!("failed to find {}", locale_quote_bytes(LIB_NAME, utf8));
            diag::error(PROG, msg.as_bytes());
            return EXIT_CANCELED;
        };
        // 相対パスのままだと、COMMAND やその子孫が cd した先で別のファイルを読み込み得るので
        // 絶対パスにする (GNU はしない)
        let lib = absolute(lib);
        // ld.so はこれらの文字で値を区切るので、含んでいるとライブラリを読み込めないうえ、
        // 区切られた断片を別のライブラリとして開いてしまう (GNU は検査しない)
        if lib.iter().any(|b| PRELOAD_SEPARATORS.contains(b)) {
            let msg = format!(
                "cannot preload {}: {}",
                locale_quote_bytes(&lib, utf8),
                SEPARATOR_REASON
            );
            diag::error(PROG, msg.as_bytes());
            return EXIT_CANCELED;
        }
        // 既に設定されていれば、その後ろに加える (GNU と同じく空の値でも `:` で区切る)
        let preload = match std::env::var_os(PRELOAD_ENV) {
            Some(old) => {
                let mut v = old.into_vec();
                v.push(b':');
                v.extend_from_slice(&lib);
                v
            }
            None => lib,
        };
        std::env::set_var(PRELOAD_ENV, OsString::from_vec(preload));
        #[cfg(target_vendor = "apple")]
        std::env::set_var("DYLD_FORCE_FLAT_NAMESPACE", "y");

        let err = exec(&opts.command);
        let status = if err.kind() == io::ErrorKind::NotFound {
            EXIT_ENOENT
        } else {
            EXIT_CANNOT_INVOKE
        };
        let msg = format!(
            "failed to run command {}",
            locale_quote_bytes(opts.command[0].as_bytes(), utf8)
        );
        diag::error_with(PROG, msg.as_bytes(), &err);
        status
    }

    /// 共有ライブラリのパスを探す。見つからなければ `None`。
    ///
    /// GNU と同じく、まず stdbuf のあるディレクトリ (`argv[0]` に `/` があればそのディレクトリ、
    /// 無ければ実行ファイルの実体のディレクトリ) を探す。GNU はその次にインストール先
    /// (`PKGLIBEXECDIR`) を探す。これに当たるものとして、実行ファイルの実体のディレクトリと、
    /// その `../libexec/fast-shell` を探す。
    fn find_library() -> Option<Vec<u8>> {
        // GNU と同じく `"%s/%s"` で繋ぎ、stat できるかで判断する
        let lib_in = |dir: &[u8]| {
            let mut path = dir.to_vec();
            path.push(b'/');
            path.extend_from_slice(LIB_NAME);
            std::fs::metadata(OsStr::from_bytes(&path))
                .is_ok()
                .then_some(path)
        };
        let argv0 = std::env::args_os().next().unwrap_or_default();
        let argv0 = argv0.as_bytes();
        // GNU の set_program_path: `argv[0]` に `/` があればそのディレクトリ
        // (この場合は実行ファイルの実体を調べずに済ませる)
        let argv0_dir = argv0.contains(&b'/').then(|| dir_name(argv0));
        if let Some(found) = argv0_dir.as_deref().and_then(lib_in) {
            return Some(found);
        }
        let exe = std::env::current_exe();
        // macOS の current_exe はシンボリックリンクを辿らないことがあるので、実体のパスにする
        // (シンボリックリンクで bin/ に置いたインストールでも libexec を見つけるため)
        #[cfg(target_vendor = "apple")]
        let exe = exe.and_then(std::fs::canonicalize);
        let exe_dir = exe.ok().map(|p| dir_name(p.as_os_str().as_bytes()));
        match exe_dir {
            Some(exe_dir) => {
                if argv0_dir.as_ref() != Some(&exe_dir) {
                    if let Some(found) = lib_in(&exe_dir) {
                        return Some(found);
                    }
                }
                let mut libexec = exe_dir;
                libexec.extend_from_slice(b"/../libexec/fast-shell");
                lib_in(&libexec)
            }
            // 実行ファイルの実体が分からなければ、GNU と同じく PATH から探す
            None if argv0_dir.is_none() => search_path(argv0).as_deref().and_then(lib_in),
            None => None,
        }
    }

    /// `/` で始まらなければ、作業ディレクトリを前に付けて絶対パスにする
    /// (作業ディレクトリが分からなければそのまま)。
    fn absolute(path: Vec<u8>) -> Vec<u8> {
        if path.starts_with(b"/") {
            return path;
        }
        let Ok(cwd) = std::env::current_dir() else {
            return path;
        };
        let mut abs = cwd.into_os_string().into_vec();
        if !abs.ends_with(b"/") {
            abs.push(b'/');
        }
        abs.extend_from_slice(path.strip_prefix(b"./").unwrap_or(&path));
        abs
    }

    /// `PATH` から実行できる `argv0` を探し、そのディレクトリを返す (GNU の `set_program_path` で
    /// `/proc/self/exe` を読めなかった場合)。
    fn search_path(argv0: &[u8]) -> Option<Vec<u8>> {
        let path = std::env::var_os("PATH")?;
        path.as_bytes()
            .split(|&b| b == b':')
            .filter(|dir| !dir.is_empty())
            .find_map(|dir| {
                let mut candidate = dir.to_vec();
                if !dir.ends_with(b"/") {
                    candidate.push(b'/');
                }
                candidate.extend_from_slice(argv0);
                let c = CString::new(candidate.as_slice()).ok()?;
                // SAFETY: NUL 終端の文字列を渡して、実行できるかを調べるだけ。
                let executable = unsafe { libc::access(c.as_ptr(), libc::X_OK) } == 0;
                executable.then(|| dir_name(&candidate))
            })
    }

    /// `execvp` でコマンドに置き換わる。戻るのは失敗したときだけ。
    fn exec(command: &[OsString]) -> io::Error {
        let args = match command
            .iter()
            .map(|a| CString::new(a.as_bytes()))
            .collect::<Result<Vec<_>, _>>()
        {
            Ok(args) => args,
            Err(_) => return io::Error::from_raw_os_error(libc::EINVAL),
        };
        let mut argv: Vec<*const c_char> = args.iter().map(|a| a.as_ptr()).collect();
        argv.push(std::ptr::null());
        // 起動時に閉じていた標準入出力は、GNU と同じく閉じたままコマンドに渡す
        // SAFETY: stdbuf は fd 0〜2 を所有する値を作らず (メッセージは複製した fd に書く)、
        // この直後に exec する。
        unsafe { fsh_common::stdfds::reclose() };
        // SAFETY: argv は NUL 終端の文字列へのポインタの、ヌルポインタで終わる配列で、
        // 呼び出しの間は `args` が保持する。
        unsafe { libc::execvp(argv[0], argv.as_ptr()) };
        io::Error::last_os_error()
    }
}

#[cfg(windows)]
mod sys {
    //! Windows: 実行中のプログラムに共有ライブラリを読み込ませる仕組み (`LD_PRELOAD`) が無いため、
    //! 対応しない (GNU も対応していない)。引数の検査は Unix と同じく行い、その後でエラーにする。

    use crate::{diag, Options, EXIT_CANCELED, PROG};

    pub fn run(_opts: &Options, _utf8: bool) -> i32 {
        diag::error(
            PROG,
            b"changing the buffering of standard streams is not supported on this platform",
        );
        EXIT_CANCELED
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn dir_name_like_gnulib() {
        let f = |s: &str| String::from_utf8(dir_name(s.as_bytes())).unwrap();
        assert_eq!(f("/usr/bin/stdbuf"), "/usr/bin");
        assert_eq!(f("./stdbuf"), ".");
        assert_eq!(f("stdbuf"), ".");
        assert_eq!(f("/stdbuf"), "/");
        assert_eq!(f("//stdbuf"), "/");
        assert_eq!(f("a//b"), "a");
        assert_eq!(f("a/b/"), "a");
        assert_eq!(f("a/b//c//"), "a/b");
        assert_eq!(f("/"), "/");
        assert_eq!(f(""), ".");
    }
}
