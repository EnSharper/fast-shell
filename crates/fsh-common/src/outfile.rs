//! 標準出力または開いたファイル ([`OutFile`])。

use std::fs::File;
use std::io::{self, Write};
use std::mem::ManuallyDrop;
use std::ops::{Deref, DerefMut};

use crate::pipegrow::PipeGrow;

/// 書き込み先のファイル。標準出力 ([`crate::stdout_file`]) か、コマンドが開いたファイル (`From<File>`)。
///
/// Unix の標準出力は、GNU と同じく fd 1 をそのまま使う (複製しない)。drop しても閉じず、終了時に
/// [`crate::closeout::close_stdout_at_exit`] で登録したフックが閉じて、エラーを確かめる。
/// NFS などのファイルシステムは、書き込みの失敗を最初の `close` で 1 度だけ返すことがあるため、
/// 複製した記述子を drop で閉じると、エラーが失われる。
///
/// 出力がパイプで、64 KiB を超える書き込みが続いたら、容量を広げる ([`crate::pipegrow`]。`write` で書いた
/// 分だけを数える)。
///
/// 開いたファイルと Windows の標準出力 (ハンドルの複製) は、`File` と同じく drop で閉じる。
/// 書き込んだファイルは [`OutFile::close`] で閉じてエラーを確かめること。
#[derive(Debug)]
pub struct OutFile {
    file: ManuallyDrop<File>,
    /// drop で閉じるか。
    owned: bool,
    /// 大きな書き込みが続いたら、出力のパイプの容量を広げる。
    grow: PipeGrow,
}

impl OutFile {
    /// 標準出力。
    #[cfg(unix)]
    pub(crate) fn stdout() -> io::Result<Self> {
        use std::os::fd::FromRawFd;
        // SAFETY: fd 1 を借りるだけで、`owned` が偽なので drop では閉じない。fd 1 は起動時から開いて
        // いて (閉じていれば `stdfds` が埋める)、閉じるのは `close`・`into_file` で明示的に閉じる
        // ときと、終了時のフックだけ。
        let file = ManuallyDrop::new(unsafe { File::from_raw_fd(1) });
        Ok(OutFile {
            file,
            owned: false,
            grow: PipeGrow::default(),
        })
    }

    /// 標準出力 (ハンドルの複製)。
    #[cfg(windows)]
    #[expect(
        clippy::disallowed_methods,
        reason = "標準出力のハンドルを借りて複製するだけで、`std::io` 経由では読み書きしない"
    )]
    pub(crate) fn stdout() -> io::Result<Self> {
        use std::os::windows::io::AsHandle;
        Ok(File::from(io::stdout().as_handle().try_clone_to_owned()?).into())
    }

    /// `File` にする。標準出力でも、返した `File` を drop すると閉じる (Unix では fd 1 そのもの)。
    ///
    /// 標準出力で呼ぶのはプロセスで 1 回だけにし、以後は標準出力を使わないこと。fd 1 を閉じた後に開いた
    /// ファイルは fd 1 になり得るので、別の `OutFile` での書き込みや 2 回目の `close`、終了時のフックが、
    /// そのファイルに働いてしまう。
    pub fn into_file(self) -> File {
        let mut this = ManuallyDrop::new(self);
        // SAFETY: `this` は drop されず、この後は使わないので、`File` を取り出すのは一度だけ。
        unsafe { ManuallyDrop::take(&mut this.file) }
    }

    /// 閉じて、`close` のエラーを返す ([`crate::close_file`])。標準出力も実際に閉じる
    /// (終了時のフックは、既に閉じていることを無視する)。
    ///
    /// 標準出力で呼ぶのはプロセスで 1 回だけにし、以後はファイルを開かないこと (閉じた後に開いたファイルは
    /// fd 1 になり得る。[`OutFile::into_file`] を参照)。
    ///
    /// # Errors
    ///
    /// `close` が失敗した場合。
    pub fn close(self) -> io::Result<()> {
        crate::close_file(self.into_file())
    }
}

impl Drop for OutFile {
    fn drop(&mut self) {
        if self.owned {
            // SAFETY: drop の中なので、`file` を使うのはこれが最後 (`into_file` は drop を動かさない)。
            unsafe { ManuallyDrop::drop(&mut self.file) }
        }
    }
}

impl From<File> for OutFile {
    fn from(file: File) -> Self {
        OutFile {
            file: ManuallyDrop::new(file),
            owned: true,
            grow: PipeGrow::default(),
        }
    }
}

impl Deref for OutFile {
    type Target = File;

    fn deref(&self) -> &File {
        &self.file
    }
}

impl DerefMut for OutFile {
    fn deref_mut(&mut self) -> &mut File {
        &mut self.file
    }
}

impl Write for OutFile {
    #[inline]
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.grow.before_write(&self.file, buf.len());
        self.file.write(buf)
    }

    fn write_vectored(&mut self, bufs: &[io::IoSlice<'_>]) -> io::Result<usize> {
        self.file.write_vectored(bufs)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}
