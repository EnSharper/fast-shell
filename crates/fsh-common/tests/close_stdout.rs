//! すべてのコマンドが、終了時の標準出力の確認 (`closeout::close_stdout_at_exit`。GNU の
//! `atexit (close_stdout)`) を登録していることを、ソースを調べて確かめる。

use std::fs;
use std::path::Path;

/// `main` の最初で登録しないコマンド (登録する条件は各ソースのコメントを参照)。
const LATER: [&str; 3] = ["dd", "false", "true"];

#[test]
fn every_command_registers_close_stdout() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut checked = 0;
    for krate in fs::read_dir(crates).unwrap() {
        let krate = krate.unwrap();
        let src = krate.path().join("src");
        let mut files = vec![src.join("main.rs")];
        if let Ok(bins) = fs::read_dir(src.join("bin")) {
            files.extend(bins.map(|e| e.unwrap().path()));
        }
        for file in files {
            let Ok(text) = fs::read_to_string(&file) else {
                continue;
            };
            let Some((_, main)) = text.split_once("extern \"C\" fn main(") else {
                panic!("{}: C の main が見つからない", file.display());
            };
            checked += 1;
            const CALL: &str = "fsh_common::closeout::close_stdout_at_exit(";
            if LATER.contains(&krate.file_name().to_str().unwrap()) {
                assert!(text.contains(CALL), "{}", file.display());
                continue;
            }
            let body = main.split_once("{\n").unwrap().1.trim_start();
            assert!(
                body.starts_with(CALL),
                "{}: main の最初で close_stdout_at_exit を呼んでいない",
                file.display()
            );
        }
    }
    assert!(checked >= 108, "{checked}");
}
