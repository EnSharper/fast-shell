//! fast-shell の各コマンドで共有するユーティリティ群。

use std::io::{self, Write};

/// 標準出力用のバッファサイズ (64 KiB)。
///
/// 行単位でフラッシュされる `std::io::Stdout` は遅いため、
/// 各コマンドはこのサイズの `BufWriter` 経由で出力する。
pub const OUT_BUF_SIZE: usize = 64 * 1024;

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
}
