//! 入力のファイル (標準入力を含む)。

use std::fs::File;
use std::io::{self, Read};
use std::mem::ManuallyDrop;
use std::ops::{Deref, DerefMut};
use std::path::Path;

/// 入力のファイル。Unix の標準入力は fd 0 を複製せずに使い、drop では閉じない。
///
/// 標準入力と標準出力が同じファイルを指す場合 (`cmd <>file >&0`)、`close` で初めて分かる書き込みの
/// 失敗は最初の `close` で 1 度だけ返ることがある。複製した fd 0 を黙って閉じると、終了時に標準出力を
/// 閉じるときの確認 ([`crate::closeout::close_stdout_at_exit`]) で分からなくなる。
///
/// 開いたファイルと Windows の標準入力 (ハンドルの複製) は、`File` と同じく drop で閉じる。
/// 読み込みには `File` として ([`Deref`]) も使える。
#[derive(Debug)]
pub struct InFile {
    file: ManuallyDrop<File>,
    /// drop で閉じるか。
    owned: bool,
}

impl InFile {
    /// 標準入力。
    #[cfg(unix)]
    pub(crate) fn stdin() -> io::Result<Self> {
        use std::os::fd::FromRawFd;
        crate::closeout::set_stdin_used(true);
        // SAFETY: fd 0 を借りるだけで、`owned` が偽なので drop では閉じない。fd 0 は起動時から開いて
        // いて (閉じていれば `stdfds` が埋める)、閉じるのは `into_file` で得た `File` と、終了時の
        // フックだけ。
        let file = ManuallyDrop::new(unsafe { File::from_raw_fd(0) });
        Ok(InFile { file, owned: false })
    }

    /// 標準入力 (ハンドルの複製)。
    #[cfg(windows)]
    #[expect(
        clippy::disallowed_methods,
        reason = "標準入力のハンドルを借りて複製するだけで、`std::io` 経由では読み書きしない"
    )]
    pub(crate) fn stdin() -> io::Result<Self> {
        use std::os::windows::io::AsHandle;
        Ok(File::from(io::stdin().as_handle().try_clone_to_owned()?).into())
    }

    /// ファイルを開く。
    ///
    /// # Errors
    ///
    /// 開けなかった場合。
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        File::open(path).map(Self::from)
    }

    /// `File` にする。標準入力でも、返した `File` を drop すると閉じる (Unix では fd 0 そのもの)。
    ///
    /// 標準入力で呼ぶのはプロセスで 1 回だけにし、以後は標準入力を使わないこと。
    pub fn into_file(self) -> File {
        #[cfg(unix)]
        if !self.owned {
            // 閉じた後に開いたファイルは fd 0 になり得るので、終了時に閉じない
            crate::closeout::set_stdin_used(false);
        }
        let mut this = ManuallyDrop::new(self);
        // SAFETY: `this` は drop されず、この後は使わないので、`File` を取り出すのは一度だけ。
        unsafe { ManuallyDrop::take(&mut this.file) }
    }
}

impl Drop for InFile {
    fn drop(&mut self) {
        if self.owned {
            // SAFETY: drop の中の 1 回だけで、この後 `file` は使わない (`into_file` は drop を通らない)。
            unsafe { ManuallyDrop::drop(&mut self.file) }
        }
    }
}

impl From<File> for InFile {
    fn from(file: File) -> Self {
        InFile {
            file: ManuallyDrop::new(file),
            owned: true,
        }
    }
}

impl Deref for InFile {
    type Target = File;

    fn deref(&self) -> &File {
        &self.file
    }
}

impl DerefMut for InFile {
    fn deref_mut(&mut self) -> &mut File {
        &mut self.file
    }
}

impl Read for InFile {
    #[inline]
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.file.read(buf)
    }

    fn read_to_end(&mut self, buf: &mut Vec<u8>) -> io::Result<usize> {
        self.file.read_to_end(buf)
    }
}
