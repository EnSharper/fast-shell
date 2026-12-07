//! `vdir`: ディレクトリの内容を一覧表示する (GNU coreutils 互換。処理は `ls` のライブラリと共有する)。

use std::process::ExitCode;

fn main() -> ExitCode {
    ls::main(ls::Mode::Vdir)
}
