//! Windows の時刻の分解能と時計の設定。時刻の変換は [`fsh_common::datetime`] にある。

use std::io;

/// 時刻の分解能 (ナノ秒)。Windows には `clock_getres` が無いため 0 (標本から求める)。
pub fn clock_res() -> i64 {
    0
}

/// システムの時計を設定する。gnulib の `settime` と同じく、Windows では対応しない (`ENOSYS`)。
pub fn settime(_sec: i64, _nsec: i32) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Function not implemented",
    ))
}
