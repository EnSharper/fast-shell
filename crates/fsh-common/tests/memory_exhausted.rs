//! 32 ビットのターゲットで、大きすぎる確保の panic (`capacity overflow`) が、GNU の `xalloc_die` と同じ
//! `PROG: memory exhausted` と `exit_failure` での終了になることを確かめる。
#![cfg(target_pointer_width = "32")]

use std::process::Command;

const CHILD: &str = "FSH_TEST_CAPACITY_OVERFLOW";

#[test]
fn capacity_overflow_is_memory_exhausted() {
    if std::env::var_os(CHILD).is_some() {
        fsh_common::closeout::close_stdout_at_exit("prog");
        fsh_common::closeout::set_exit_failure(3);
        let len = std::hint::black_box(usize::MAX);
        let v = Vec::<u8>::with_capacity(len);
        unreachable!("{}", v.capacity());
    }
    let out = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "capacity_overflow_is_memory_exhausted",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(stderr.trim_end(), "prog: memory exhausted");
    assert_eq!(out.status.code(), Some(3));
}
