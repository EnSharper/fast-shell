//! `cksum`: ファイルのチェックサム・ダイジェストを計算・検証する (GNU coreutils 互換)。

use std::process::ExitCode;

fn main() -> ExitCode {
    cksum::main(cksum::Mode::Cksum)
}
