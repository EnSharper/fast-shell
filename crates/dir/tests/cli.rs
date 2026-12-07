//! `dir` バイナリの結合テスト (期待値は GNU coreutils 9.4 の `dir`、`LC_ALL=C`)。

use std::process::Command;

#[test]
fn columns_and_escape() {
    let dir = std::env::temp_dir().join(format!("fsh-dir-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // 終わったら消す
    struct Cleanup<'a>(&'a std::path::Path);
    impl Drop for Cleanup<'_> {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0);
        }
    }
    let _cleanup = Cleanup(&dir);
    for f in ["a", "sp ace", "c"] {
        std::fs::write(dir.join(f), "").unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_dir"))
        .current_dir(&dir)
        .env("LC_ALL", "C")
        .env_remove("COLUMNS")
        .env_remove("QUOTING_STYLE")
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "a  c  sp\\ ace\n");
    assert!(out.status.success());
    let out = Command::new(env!("CARGO_BIN_EXE_dir"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(String::from_utf8(out.stdout)
        .unwrap()
        .starts_with("dir (fast-shell) "));
}
