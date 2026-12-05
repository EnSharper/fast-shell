//! `basenc`: データを符号化・復号する (GNU coreutils 互換)。本体は `basenc` クレートにある。

use std::process::ExitCode;

fn main() -> ExitCode {
    basenc::main(basenc::Program::Basenc)
}
