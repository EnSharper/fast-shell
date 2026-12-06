//! `sha256sum`: SHA-256 のダイジェストを計算・検証する (GNU coreutils 互換)。
//!
//! 処理は `cksum` のライブラリと共有する (GNU の `digest.c` に当たる)。

use std::process::ExitCode;

fn main() -> ExitCode {
    cksum::main(cksum::Mode::Sha256sum)
}
