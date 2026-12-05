//! fast-shell の各コマンドで共有するユーティリティ群。

use std::fs::{File, Metadata};
use std::io::{self, Write};

pub mod argmatch;
pub mod bytes;
pub mod fastcopy;
pub mod getopt;
pub mod locale;
pub mod osstr;
pub mod posixver;
pub mod quote;
pub mod xstrtod;
pub mod xstrtol;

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
pub fn report_error(prog: &str, msg: impl std::fmt::Display) {
    let _ = writeln!(io::stderr().lock(), "{prog}: {msg}");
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

/// 標準出力を `File` として取得する (ファイル記述子/ハンドルを複製する)。
///
/// `std::io::Stdout` を経由せずに書くことで、行バッファリングや
/// (Windows のコンソールでの) UTF-8 の検証を避け、任意のバイト列をそのまま書き込める。
pub fn stdout_file() -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::fd::AsFd;
        Ok(File::from(io::stdout().as_fd().try_clone_to_owned()?))
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle;
        Ok(File::from(io::stdout().as_handle().try_clone_to_owned()?))
    }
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
    fn io_error_message_strips_os_error_suffix() {
        let e = io::Error::from_raw_os_error(2);
        let msg = io_error_message(&e);
        assert!(!msg.contains("os error"), "{msg}");
        assert!(!msg.is_empty());
        #[cfg(unix)]
        assert_eq!(msg, "No such file or directory");
    }

    #[test]
    fn io_error_message_keeps_custom_message() {
        let e = io::Error::other("custom failure");
        assert_eq!(io_error_message(&e), "custom failure");
    }
}
