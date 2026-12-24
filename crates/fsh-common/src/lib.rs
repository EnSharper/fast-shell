//! fast-shell の各コマンドで共有するユーティリティ群。

use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::io::{self, Write};

pub mod argmatch;
pub mod argv;
pub mod backup;
pub(crate) mod bignum;
pub mod bytes;
pub mod closeout;
#[cfg(unix)]
pub mod cpath;
pub mod ctype;
pub mod datetime;
pub mod environ;
#[cfg(unix)]
pub mod errno;
pub mod exec;
pub mod execdiag;
pub mod f80;
pub mod fastcopy;
pub mod fileid;
pub mod filemode;
pub mod filename;
pub mod filevercmp;
pub mod filter;
pub mod fnmatch;
pub mod fts;
pub mod getopt;
pub mod human;
pub mod ids;
pub mod locale;
pub mod mapread;
pub mod mbchar;
pub mod md5;
pub mod modechange;
pub mod mountlist;
pub mod nproc;
pub mod osstr;
pub mod out;
pub mod outfile;
pub mod perm;
pub mod pipegrow;
pub mod posixver;
pub mod process;
pub mod quote;
pub mod quotearg;
pub mod regex;
pub mod rename;
pub mod safeio;
#[cfg(unix)]
pub mod savecwd;
pub mod scan;
#[cfg(unix)]
pub mod selinux;
pub mod sha2;
pub mod signal;
#[cfg(unix)]
pub mod stat;
pub mod stdfds;
pub mod strftime;
pub mod sum;
pub mod tabstops;
pub mod tempname;
#[cfg(unix)]
pub mod time64;
pub mod width;
#[cfg(windows)]
pub mod winhost;
pub mod xstrtod;
pub mod xstrtol;
pub mod yesno;

pub use outfile::OutFile;

/// 標準出力用のバッファサイズ (64 KiB)。
///
/// 行単位でフラッシュされる `std::io::Stdout` は遅いため、
/// 各コマンドはこのサイズの `BufWriter` 経由で出力する。
pub const OUT_BUF_SIZE: usize = 64 * 1024;

/// 入力の読み込みに使うバッファサイズ (256 KiB)。
///
/// システムコール回数を減らしつつ、L2 キャッシュに収まる程度の大きさにしている。
pub const IN_BUF_SIZE: usize = 256 * 1024;

/// プログラム名とメッセージを `prog: msg` 形式で標準エラーに出力する。
///
/// 書き込みに失敗したら記録し、終了コードに反映する ([`closeout`])。
pub fn report_error(prog: &str, msg: impl std::fmt::Display) {
    report_error_bytes(prog, msg.to_string().as_bytes());
}

/// [`report_error`] のバイト列版。`msg` を変換せずにそのまま出力する。
///
/// GNU の `error (0, 0, "%s", s)` のように、非 UTF-8 のバイト (ファイル名や
/// オプションの値など) をそのまま標準エラーに出したい場合に使う。
/// `prog: msg` と改行は 1 回の書き込みでまとめて出力する。書き込みに失敗したら記録し、
/// 終了コードに反映する ([`closeout`])。
///
/// Windows のコンソールは非 UTF-8 のバイト列を書けないため、Unix 以外では
/// 不正な部分を U+FFFD に置き換えて出力する。
///
/// ```no_run
/// // GNU が値を引用せずに `%s` で出す箇所の例 (引用が必要なら `fsh_common::quote` で
/// // 引用したバイト列を渡す)
/// let mut msg = b"value: ".to_vec();
/// msg.extend_from_slice(b"\xff.txt");
/// fsh_common::report_error_bytes("prog", &msg);
/// ```
pub fn report_error_bytes(prog: &str, msg: &[u8]) {
    closeout::write_stderr(&error_line(prog, msg));
}

/// [`report_error`] の `OsStr` 版。Unix ではバイト列をそのまま出力する
/// ([`report_error_bytes`] と同じ)。
pub fn report_error_os(prog: &str, msg: &OsStr) {
    report_error_bytes(prog, &osstr::to_bytes(msg));
}

/// `prog: msg` と改行。
fn error_line(prog: &str, msg: &[u8]) -> Vec<u8> {
    let mut line = Vec::with_capacity(prog.len() + 2 + msg.len() + 1);
    line.extend_from_slice(prog.as_bytes());
    line.extend_from_slice(b": ");
    line.extend_from_slice(msg);
    line.push(b'\n');
    line
}

/// `Try 'prog --help' for more information.` を標準エラーに出力する (GNU の `usage` の
/// `emit_try_help`)。書き込みに失敗したら記録する ([`closeout`])。
pub fn report_try_help(prog: &str) {
    closeout::write_stderr(format!("Try '{prog} --help' for more information.\n").as_bytes());
}

/// GNU の `close_stdout` が、書き込みに失敗した後の終了時に表示する `write error` を表示する。
///
/// GNU は終了時の `fclose (stdout)` が成功すれば原因を付けず (`errno` を 0 にする)、失敗すれば
/// その `errno` を付ける。`fclose` が失敗するのは起動時に標準出力が閉じていた場合 (`EBADF`) なので、
/// [`stdfds::was_closed`] で判断して `write error: Bad file descriptor` にする。
pub fn report_close_stdout_write_error(prog: &str) {
    match stdfds::closed_error(1) {
        Some(e) => report_write_error(prog, &e),
        None => {
            closeout::stdout_failure_reported();
            report_error(prog, "write error");
        }
    }
}

/// fast-shell の版 (各コマンドのクレートはワークスペースの版を継承しているので、どのコマンドでも同じ)。
///
/// 各クレートは `version.workspace = true` を必須とし、個別に版を変えない (変えても `--version` に
/// 反映されず、テストでも検出できない)。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// `--version` の出力 (`prog (fast-shell) 版` と改行)。
pub fn version_text(prog: &str) -> String {
    format!("{prog} (fast-shell) {VERSION}\n")
}

/// 標準出力への書き込みの失敗 `err` を `prog: write error: 理由` と表示する (GNU の `close_stdout` の
/// `error (0, errno, "%s", _("write error"))`)。EPIPE も区別せずに表示する。
///
/// 書き込みに失敗したら記録し、終了コードに反映する ([`closeout`])。
pub fn report_write_error(prog: &str, err: &io::Error) {
    closeout::stdout_failure_reported();
    report_error(prog, format_args!("write error: {}", io_error_message(err)));
}

/// 標準出力への書き込みの失敗 `err` を報告し、**報告した (失敗として終了すべき) なら真**を返す。
///
/// [`write_info`] とは真偽の意味が逆なので注意する。
///
/// EPIPE (`cmd | head` のように読み手が先に終了した) なら何も表示せずに偽を返す。それ以外は
/// [`report_write_error`] で表示して真を返す。終了コードは呼び出し側で決める (コマンドの
/// `exit_failure` は 1 とは限らない)。
///
/// EPIPE は SIGPIPE を無視しているときだけ起きる。既定のままなら、書き込んだ時点でシグナルで
/// 終了する。
///
/// ```no_run
/// # fn f(e: std::io::Error) -> std::process::ExitCode {
/// if fsh_common::report_write_failure("cat", &e) {
///     std::process::ExitCode::FAILURE
/// } else {
///     std::process::ExitCode::SUCCESS
/// }
/// # }
/// ```
#[must_use]
pub fn report_write_failure(prog: &str, err: &io::Error) -> bool {
    if is_broken_pipe(err) {
        return false;
    }
    report_write_error(prog, err);
    true
}

/// 標準出力に `data` を書き、**成功として扱えるなら真**を返す。
///
/// [`report_write_failure`] とは真偽の意味が逆なので注意する。
///
/// 出力全体を組み立て終えてから、1 回の `write_all` で書く ([`write_stdout`]。`BufWriter` を通さない)。
/// `--help`・`--version` のほか、basename・echo・uname などの本来の出力にも使う。
///
/// 書けたか、EPIPE で書けなかった (静かに扱う) なら真。それ以外の失敗は [`report_write_error`] で
/// 表示して偽を返す。終了コードは呼び出し側で決める ([`report_write_failure`] と同じ)。
///
/// EPIPE は SIGPIPE を無視しているときだけ起きる。既定のままなら、書き込んだ時点でシグナルで
/// 終了する。
#[must_use]
pub fn write_info(prog: &str, data: &[u8]) -> bool {
    match write_stdout(data) {
        Ok(()) => true,
        Err(e) => !report_write_failure(prog, &e),
    }
}

/// 書き込みエラーが EPIPE (パイプの読み手が終了) かどうか。
///
/// `cmd | head` のような使い方で EPIPE はエラー扱いせず静かに終了する。
pub fn is_broken_pipe(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::BrokenPipe
}

/// 標準入力を `File` として取得する (ファイル記述子/ハンドルを複製する)。
///
/// `std::io::Stdin` を経由せずに読むことで内部バッファのコピーを避け、
/// `metadata` (通常ファイルかどうか・サイズ) や `seek` も使えるようにする。
/// 複製した記述子はファイル位置を元と共有する。
#[expect(
    clippy::disallowed_methods,
    reason = "標準入力の記述子を借りて複製するだけで、`std::io` 経由では読み書きしない"
)]
pub fn stdin_file() -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::fd::AsFd;
        Ok(File::from(io::stdin().as_fd().try_clone_to_owned()?))
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle;
        Ok(File::from(io::stdin().as_handle().try_clone_to_owned()?))
    }
}

/// 標準出力を取得する (Unix では fd 1 をそのまま使い、Windows ではハンドルを複製する。[`OutFile`])。
///
/// `std::io::Stdout` を経由せずに書くことで、行バッファリングや
/// (Windows のコンソールでの) UTF-8 の検証を避け、任意のバイト列をそのまま書き込める。
///
/// # Errors
///
/// Windows でハンドルを複製できない場合。Unix では失敗しない。
pub fn stdout_file() -> io::Result<OutFile> {
    OutFile::stdout()
}

/// `data` を標準出力に書く (`--help`・`--version` の出力など、1 回で書き終える出力用)。
///
/// `std::io::Stdout` は書き込みの `EBADF` (Windows は `ERROR_INVALID_HANDLE`) を握りつぶして
/// 成功扱いにするため、`cmd --help >&-` が黙って成功してしまう。[`stdout_file`] に直接
/// 書き、GNU と同じく書き込みエラーを返す ([`stdfds`] を参照)。
///
/// # Errors
///
/// 標準出力の取得か書き込みに失敗した場合 (EPIPE を含む。扱いは呼び出し側で決める)。
pub fn write_stdout(data: &[u8]) -> io::Result<()> {
    stdout_file()?.write_all(data)
}

/// ファイルを閉じ、`close` のエラーを返す (`File` の drop は `close` のエラーを捨てるため)。
///
/// NFS やクォータのあるファイルシステムでは、`write` が成功しても、`close` で初めて書き込みの失敗
/// (`EIO`・`ENOSPC`・`EDQUOT`) が返ることがある。書き込んだファイルは、drop せずにこれで閉じて
/// エラーを報告する (GNU の `fclose`・`close` の確認に当たる)。
///
/// Windows ではハンドルを閉じるときのエラーを報告しない (常に `Ok`)。
///
/// # Errors
///
/// `close` が失敗した場合。
pub fn close_file(file: File) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::fd::IntoRawFd;
        // SAFETY: `into_raw_fd` で所有権を受け取った記述子を一度だけ閉じる。
        if unsafe { libc::close(file.into_raw_fd()) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
    #[cfg(not(unix))]
    {
        drop(file);
        Ok(())
    }
}

/// ファイルを開いたまま、`close` で返るはずの書き込みのエラーを確かめる。
///
/// 記述子を複製して、複製のほうを閉じる (`close` は記述子ごとに書き出しの確認を行うので、元の記述子を
/// 閉じるのと同じエラーが返る)。記述子が足りずに複製できなければ `fdatasync` で確かめる。
/// Windows では何もしない。
///
/// # Errors
///
/// 書き込みの失敗が分かった場合。
pub fn check_written(file: &File) -> io::Result<()> {
    if cfg!(windows) {
        return Ok(());
    }
    match file.try_clone() {
        Ok(dup) => close_file(dup),
        Err(_) => file.sync_data(),
    }
}

/// 入力のファイル `name` (`-` は標準入力) を開く。
///
/// 開けたら `Ok(Some(file))`。Windows ではディレクトリを開くとアクセス拒否になる
/// (末尾に区切りの付いた `dir\` では `ERROR_PATH_NOT_FOUND` になる) ため、Unix (開けるが
/// 読むと `EISDIR`) と同じく読み込みエラーにできるよう、`name` がディレクトリなら
/// `Ok(None)` を返す (読む側は [`is_a_directory`] のエラーとして扱う)。Unix では `None` を
/// 返さない (ディレクトリも開ける)。
///
/// # Errors
///
/// 開けなかった場合 (存在しない・権限が無い等) に、`File::open` (`-` では標準入力の
/// 複製) のエラーを返す。Windows でディレクトリを開けなかった場合はエラーにせず
/// `Ok(None)` を返す。
pub fn open_input(name: &OsStr) -> io::Result<Option<File>> {
    let opened = if name == "-" {
        stdin_file()
    } else {
        File::open(name)
    };
    match opened {
        Ok(file) => Ok(Some(file)),
        Err(e)
            if cfg!(windows)
                && matches!(
                    e.kind(),
                    io::ErrorKind::PermissionDenied | io::ErrorKind::NotFound
                )
                && std::fs::metadata(name).is_ok_and(|m| m.is_dir()) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

/// ディレクトリを読んだときのエラー (Unix の `EISDIR` と同じ `Is a directory` のメッセージ)。
///
/// [`open_input`] が `None` を返した入力を読むときに使う。
pub fn is_a_directory() -> io::Error {
    io::Error::new(io::ErrorKind::IsADirectory, "Is a directory")
}

/// ファイルの内容を溜めるメモリを確保できないエラー (`ENOMEM` と同じ `Cannot allocate memory` の
/// メッセージ)。
pub fn out_of_memory() -> io::Error {
    io::Error::new(io::ErrorKind::OutOfMemory, "Cannot allocate memory")
}

/// 開いているファイルのメタデータを取得し、通常ファイルなら `Some` を返す。
///
/// 通常ファイル以外 (パイプ・端末・ディレクトリ等) なら `Ok(None)`。
/// Windows では `Metadata::is_file` がパイプでも真になる (サイズもパイプ内の
/// データ量になる) ため、`GetFileType` でディスク上のファイルかどうかも確認する。
pub fn regular_file_metadata(file: &File) -> io::Result<Option<Metadata>> {
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Ok(None);
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{GetFileType, FILE_TYPE_DISK};
        // SAFETY: `file` が有効なハンドルを所有しており、呼び出し中は閉じられない。
        let file_type = unsafe { GetFileType(file.as_raw_handle()) };
        if file_type != FILE_TYPE_DISK {
            return Ok(None);
        }
    }
    Ok(Some(meta))
}

/// `lseek (fd, 0, SEEK_END)`: 末尾へ移し、その位置 (C の `off_t` と同じく符号付き) を返す。
///
/// `lseek` は負の位置を返さない (失敗は -1 で、std がエラーにしている) ので、`i64` に収まる。
/// Windows ではパイプなどでも失敗しないことがある (Unix の `ESPIPE` にしたい
/// 呼び出し側は先に種類を確かめる)。
pub fn seek_end(file: &File) -> io::Result<i64> {
    use std::io::Seek;
    let mut f = file;
    f.seek(io::SeekFrom::End(0)).map(|n| n as i64)
}

/// I/O エラーを GNU coreutils と同じ形式のメッセージ (`strerror` の文字列) にする。
///
/// Rust の `io::Error` の `Display` は OS エラーに ` (os error N)` を付けるため、それを取り除く。
pub fn io_error_message(err: &io::Error) -> String {
    let msg = err.to_string();
    if let Some(code) = err.raw_os_error() {
        let suffix = format!(" (os error {code})");
        if let Some(stripped) = msg.strip_suffix(&suffix) {
            return stripped.to_owned();
        }
    }
    msg
}

// glibc の Linux では、std が使う巻き戻しの関数 (`_Unwind_*`。panic=abort でもバックトレースの
// 表示などで参照が残る) を `libgcc_s.so.1` ではなく `libgcc_eh.a` から静的にリンクする。
//
// `libgcc_s.so.1` は読み込まれるとコンストラクタ (`__cpu_indicator_init`) で `cpuid` を 12 回
// 実行する。VM では `cpuid` が毎回 VM exit になり 1 回 5〜10 µs かかるため、全コマンドの起動が
// 0.1 ms ほど遅くなっていた (GNU は `libc.so.6` しか読み込まない)。`libgcc_eh.a` の巻き戻しは
// コンストラクタを持たない。
//
// 効く理由と前提:
// - fsh-common のネイティブライブラリは、std の `-lgcc_s` より前にリンカーへ渡る (rustc は依存する
//   側のクレートのライブラリを先に並べる)。`_Unwind_*` はここで `libgcc_eh.a` から解決される。
// - rustc は `--as-needed` を付けるので、使われなくなった `libgcc_s.so.1` は NEEDED に入らない。
// - 将来の rustc でこの順序などが変わっても、`libgcc_s.so.1` が NEEDED に戻るだけで動作は壊れない
//   (CI で NEEDED に `libgcc_s` が無いことを確かめている。.github/scripts/check-linux-binaries.sh)。
// - `-bundle` なので rlib に取り込まず、最後のリンクで `-lgcc_eh` として渡す (gcc のドライバが
//   `libgcc_eh.a` の場所を探す)。
// - 全コマンドが fsh-common に (直接または間接に) 依存するので、全コマンドに効く。LD_PRELOAD で
//   他のプロセスに読み込まれる libstdbuf は fsh-common に依存しないため、別の巻き戻しの実装を
//   持ち込まない。
// - `libgcc_eh.a` の中身はリンクに使う GCC の版で変わる。GCC 12 以降の `libgcc_eh.a` は
//   `_dl_find_object` (glibc 2.35) を参照するため、実行ファイルが glibc 2.35 を要求するようになり、
//   docs/install.md の対応環境 (glibc 2.34 以降) を外れる。配布物 (release.yml) と CI は GCC 11
//   (`dl_iterate_phdr` を使う) でリンクし、要求する glibc の版を検査している
//   (.github/scripts/check-linux-binaries.sh)。既定の GCC 13 などで手元でビルドしたものは、
//   ビルドした環境の glibc (2.35 以降) でしか動かない。
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[link(name = "gcc_eh", kind = "static", modifiers = "-bundle")]
extern "C" {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broken_pipe_detected() {
        let e = io::Error::from(io::ErrorKind::BrokenPipe);
        assert!(is_broken_pipe(&e));
        let e = io::Error::from(io::ErrorKind::NotFound);
        assert!(!is_broken_pipe(&e));
    }

    #[test]
    fn version_text_format() {
        assert_eq!(
            version_text("cat"),
            format!("cat (fast-shell) {}\n", env!("CARGO_PKG_VERSION"))
        );
        assert_eq!(version_text("["), format!("[ (fast-shell) {VERSION}\n"));
    }

    #[test]
    fn broken_pipe_is_not_reported() {
        // EPIPE は何も表示せず (標準エラーに書かず) に偽
        let e = io::Error::from(io::ErrorKind::BrokenPipe);
        assert!(!report_write_failure("prog", &e));
    }

    /// 閉じた記述子の `close` のエラー (`EBADF`) を捨てずに返す。
    #[cfg(unix)]
    #[test]
    fn close_file_reports_errors() {
        use std::os::fd::{AsRawFd, FromRawFd};
        let f = File::open("/dev/null").unwrap();
        check_written(&f).unwrap();
        close_file(f).unwrap();
        // 他のテストが開く記述子と重ならない、開いていない番号
        let f = File::open("/dev/null").unwrap();
        let fd = f.as_raw_fd() + 100_000;
        // SAFETY: 開いていない番号なので、閉じても他の記述子に影響しない (EBADF になるだけ)。
        let bad = unsafe { File::from_raw_fd(fd) };
        let e = close_file(bad).unwrap_err();
        assert_eq!(e.raw_os_error(), Some(libc::EBADF));
    }

    #[test]
    fn error_line_keeps_raw_bytes() {
        // Windows での U+FFFD への置き換えは closeout::write_stderr で行う
        assert_eq!(error_line("prog", b"value: \xff"), b"prog: value: \xff\n");
        assert_eq!(
            error_line("tr", "ファイル".as_bytes()),
            "tr: ファイル\n".as_bytes()
        );
        assert_eq!(error_line("cat", b""), b"cat: \n");
    }

    #[test]
    fn io_error_message_strips_os_error_suffix() {
        let e = io::Error::from_raw_os_error(2);
        let msg = io_error_message(&e);
        assert!(!msg.contains("os error"), "{msg}");
        assert!(!msg.is_empty());
        #[cfg(unix)]
        assert_eq!(msg, "No such file or directory");
    }

    #[test]
    fn open_input_opens_files_and_directories() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        // Unix ではディレクトリも開ける (読むと EISDIR)。Windows では None になる。
        // 末尾に区切りの付いた形 (`temp_dir` が返す形) も同じ
        let mut with_sep = dir.as_os_str().to_owned();
        with_sep.push(std::path::MAIN_SEPARATOR_STR);
        for name in [dir.as_os_str(), &with_sep] {
            let opened = open_input(name).unwrap();
            assert_eq!(opened.is_none(), cfg!(windows), "{name:?}");
        }
        let file = open_input(dir.join("Cargo.toml").as_os_str()).unwrap();
        assert!(file.is_some());
        let missing = dir.join(format!("fsh-common-missing-{}", std::process::id()));
        let e = open_input(missing.as_os_str()).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
        let e = is_a_directory();
        assert_eq!(e.kind(), io::ErrorKind::IsADirectory);
        assert_eq!(io_error_message(&e), "Is a directory");
        assert_eq!(e.to_string(), "Is a directory");
    }

    #[test]
    fn io_error_message_keeps_custom_message() {
        let e = io::Error::other("custom failure");
        assert_eq!(io_error_message(&e), "custom failure");
    }
}
