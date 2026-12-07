//! `vdir` バイナリの結合テスト (期待値は GNU coreutils 9.4 の `vdir`、`LC_ALL=C`)。

use std::process::Command;

#[test]
fn long_and_escape() {
    let dir = std::env::temp_dir().join(format!("fsh-vdir-{}", std::process::id()));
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
    std::fs::write(dir.join("sp ace"), "abc").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_vdir"))
        .args(["-gG", "--time-style=+T", "sp ace"])
        .current_dir(&dir)
        .env("LC_ALL", "C")
        .env_remove("QUOTING_STYLE")
        .output()
        .unwrap();
    let s = String::from_utf8(out.stdout).unwrap();
    assert!(s.ends_with(" 1 3 T sp\\ ace\n"), "{s}");
    assert!(out.status.success());
    let out = Command::new(env!("CARGO_BIN_EXE_vdir"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(String::from_utf8(out.stdout)
        .unwrap()
        .starts_with("Usage: vdir [OPTION]... [FILE]...\n"));
}
