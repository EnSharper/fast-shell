//! 既定の容量のパイプを、大きな転送が続くときに 1 度だけ広げる (Linux だけ)。
//!
//! パイプの既定の容量は 64 KiB で、1 回の転送がこれを使い切ると、転送のたびに読み手と書き手の
//! 切り替えが起きる。容量を広げると切り替えが減り、読み手と書き手が並行して進む時間が増える。
//!
//! - 出力: [`crate::OutFile`] の `write` が [`PipeGrow::before_write`] を呼ぶので、64 KiB を超える単位で
//!   書くコマンドは何もしなくてよい。
//! - 入力: `File` を [`InputPipe`] で包んで読む (対象のコマンドはルートの README を参照)。
//!   包めない場合 (`safe_read` で読む場合など) は、読むたびに [`PipeGrow::after_read`] を直接呼ぶ。
//!   [`crate::mapread::for_each_chunk`] は中で呼ぶので、呼び出し側では何もしなくてよい (二重に数えない)。
//!
//! 広げるのは既定の容量のままのパイプだけで、次のものは変えない。
//!
//! - 容量が既定と違うパイプ (他のプロセスが変えたものや、利用者ごとの上限で小さく作られたもの)。
//! - 自分の側の記述子が `O_NONBLOCK` (`EAGAIN` になる位置が変わる) か `O_DIRECT` (書き込みごとに区切られる)
//!   のパイプ。フラグは開いた側ごとのもので、相手側だけがそうなら広げる。
//!
//! 速度が変わるだけなので、失敗 (上限を超えたときの `EPERM` 等) は無視する。パイプの中のデータと、
//! 読む量は変わらない (標準入力を途中まで読んで次のコマンドに渡す使い方にも影響しない)。
//!
//! 容量は 1 MiB ではなく [`GROWN_PIPE_SIZE`] にする。1 人の利用者のパイプの容量の合計が
//! `/proc/sys/fs/pipe-user-pages-soft` (既定は 64 MiB) を超えると、その利用者が新しく作るパイプは
//! 8 KiB になり、関係の無いプログラムまで遅くなるため (計測はルートの README を参照)。

use std::fs::File;
use std::io::{self, Read};

/// Linux のパイプの既定の容量 (4 KiB ページの環境で 16 ページ分)。
pub const DEFAULT_PIPE_SIZE: usize = 64 * 1024;

/// 広げた後の容量。
pub const GROWN_PIPE_SIZE: usize = 256 * 1024;

/// 広げるまでの大きな転送の回数。
const TRIGGER: u8 = 2;

/// 1 つの記述子で起きた大きな転送を数え、2 回目でパイプを広げる。
///
/// 広げるか調べるのは 1 度だけなので、転送が小さいか 1 回だけならシステムコールは増えず、続いても
/// 高々 3 回 (パイプでなければ 1 回) しか増えない。
#[derive(Debug, Default)]
pub struct PipeGrow(u8);

impl PipeGrow {
    /// `file` に `len` バイトを書く直前に呼ぶ。
    ///
    /// 既定の容量を超える書き込みだけを数える (途中で必ず読み手を待つもの。64 KiB 以下ずつ書く
    /// `cut`・`nl` では、出力のパイプだけを広げても安定した差が無かった)。
    #[inline]
    pub fn before_write(&mut self, file: &File, len: usize) {
        if len > DEFAULT_PIPE_SIZE {
            self.count(file);
        }
    }

    /// `file` から `len` バイトを読んだ直後に呼ぶ。
    ///
    /// パイプがいっぱいになっていた (書き手を待たせていた) とみなせる読み込みだけを数える。
    #[inline]
    pub fn after_read(&mut self, file: &File, len: usize) {
        if len >= DEFAULT_PIPE_SIZE {
            self.count(file);
        }
    }

    #[inline]
    fn count(&mut self, file: &File) {
        if self.0 < TRIGGER {
            self.0 += 1;
            if self.0 == TRIGGER {
                grow(file, GROWN_PIPE_SIZE);
            }
        }
    }
}

/// 大きな読み込みが続いたら、入力のパイプの容量を広げる読み手 ([`PipeGrow::after_read`])。
#[derive(Debug)]
pub struct InputPipe<'a> {
    file: &'a File,
    grow: PipeGrow,
}

impl<'a> InputPipe<'a> {
    /// `file` を読む読み手を作る。
    pub fn new(file: &'a File) -> Self {
        InputPipe {
            file,
            grow: PipeGrow::default(),
        }
    }
}

impl Read for InputPipe<'_> {
    #[inline]
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.file.read(buf)?;
        self.grow.after_read(self.file, n);
        Ok(n)
    }
}

/// `file` が既定の容量のパイプなら `size` バイトまで広げる (条件はモジュールの説明を参照)。
#[cold]
pub fn grow(file: &File, size: usize) {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::fd::AsRawFd;
        let fd = file.as_raw_fd();
        // SAFETY: 有効な記述子に対する、ポインタを伴わない fcntl。パイプでなければ失敗するだけ。
        unsafe {
            if libc::fcntl(fd, libc::F_GETPIPE_SZ) != DEFAULT_PIPE_SIZE as libc::c_int {
                return;
            }
            let flags = libc::fcntl(fd, libc::F_GETFL);
            if flags != -1 && flags & (libc::O_NONBLOCK | libc::O_DIRECT) == 0 {
                libc::fcntl(fd, libc::F_SETPIPE_SZ, size as libc::c_int);
            }
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let _ = (file, size);
}

#[cfg(all(test, any(target_os = "linux", target_os = "android")))]
mod tests {
    use super::*;
    use std::os::fd::{AsRawFd, FromRawFd};

    /// `flags` のパイプを、`size` があればその容量にして作る。
    fn pipe(flags: libc::c_int, size: Option<usize>) -> (File, File) {
        let mut fds = [0; 2];
        // SAFETY: `fds` は 2 要素の配列。成功したら 2 つの記述子の所有権を得る。
        let (r, w) = unsafe {
            assert_eq!(libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | flags), 0);
            (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1]))
        };
        if let Some(size) = size {
            // SAFETY: 有効な記述子に対する、ポインタを伴わない fcntl。
            let r = unsafe { libc::fcntl(w.as_raw_fd(), libc::F_SETPIPE_SZ, size as libc::c_int) };
            assert_eq!(r, size as libc::c_int);
        }
        (r, w)
    }

    fn capacity(f: &File) -> usize {
        // SAFETY: 有効な記述子に対する、ポインタを伴わない fcntl。
        let n = unsafe { libc::fcntl(f.as_raw_fd(), libc::F_GETPIPE_SZ) };
        usize::try_from(n).unwrap()
    }

    #[test]
    fn grows_after_two_large_transfers() {
        if !fsh_testutil::pipes_can_grow(GROWN_PIPE_SIZE) {
            return;
        }
        let (r, w) = pipe(0, None);
        let mut g = PipeGrow::default();
        for _ in 0..9 {
            g.before_write(&w, DEFAULT_PIPE_SIZE);
        }
        g.before_write(&w, DEFAULT_PIPE_SIZE + 1);
        assert_eq!(capacity(&w), DEFAULT_PIPE_SIZE);
        g.before_write(&w, DEFAULT_PIPE_SIZE + 1);
        assert_eq!(capacity(&w), GROWN_PIPE_SIZE);

        // 読む側からも広げられる
        drop((r, w));
        let (r, w) = pipe(0, None);
        let mut g = PipeGrow::default();
        for _ in 0..9 {
            g.after_read(&r, DEFAULT_PIPE_SIZE - 1);
        }
        g.after_read(&r, DEFAULT_PIPE_SIZE);
        assert_eq!(capacity(&w), DEFAULT_PIPE_SIZE);
        g.after_read(&r, DEFAULT_PIPE_SIZE);
        assert_eq!(capacity(&w), GROWN_PIPE_SIZE);
    }

    #[test]
    fn other_pipes_are_left_alone() {
        // 広げられない環境では、変えないことを確かめられない (1 MiB のパイプも作る)
        if !fsh_testutil::pipes_can_grow(1 << 20) {
            return;
        }
        for (flags, size) in [
            (0, Some(4096)),
            (0, Some(128 * 1024)),
            (0, Some(1 << 20)),
            (libc::O_NONBLOCK, None),
            (libc::O_DIRECT, None),
        ] {
            let (_r, w) = pipe(flags, size);
            let before = capacity(&w);
            grow(&w, GROWN_PIPE_SIZE);
            assert_eq!(capacity(&w), before, "{flags:#o} {size:?}");
        }
        // パイプでなければ何も起きない
        grow(&File::open("/dev/null").unwrap(), GROWN_PIPE_SIZE);
    }
}
