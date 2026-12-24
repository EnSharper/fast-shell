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
/// 出力がデータグラムなどメッセージ単位のソケットで、1 回の書き込みが大きすぎる (`EMSGSIZE`) 場合は、GNU と
/// 同じく送れるよう、小さい単位に分けて送り直す ([`OutFile::set_message_size`])。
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
    /// `EMSGSIZE` になったときに分ける単位。
    message_size: usize,
}

/// glibc の stdio がソケットに書き出す単位 (ソケットの `st_blksize`)。
const STDIO_MESSAGE_SIZE: usize = 4096;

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
            message_size: STDIO_MESSAGE_SIZE,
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

    /// メッセージ単位のソケットへの大きすぎる書き込みを分ける単位を、そのコマンドの GNU の書き込みの単位に
    /// 合わせる。既定は stdio の 4096 バイト。
    ///
    /// 分けるのは `EMSGSIZE` になった書き込みだけで、1 回で送れる大きさなら分けない (メッセージの区切りは
    /// GNU と異なり得る)。`size` でも大きすぎるなら、GNU と同じく `EMSGSIZE` のエラーになる。
    ///
    /// # Panics
    ///
    /// `size` が 0 の場合。
    pub fn set_message_size(&mut self, size: usize) {
        assert!(size > 0);
        self.message_size = size;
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

impl OutFile {
    /// `buf` を [`OutFile::set_message_size`] の単位に分けて送り、送れた長さを返す。分けられない大きさなら
    /// `too_long` を返す。
    ///
    /// 途中まで送った後でも、呼び出し側がやり直すエラー (`EINTR`・`EAGAIN`) 以外は返す。UDP の
    /// `ECONNREFUSED` のように、次の書き込みでは起きないエラーがあるため。
    #[cold]
    fn write_messages(&mut self, buf: &[u8], too_long: io::Error) -> io::Result<usize> {
        if buf.len() <= self.message_size {
            return Err(too_long);
        }
        let mut sent = 0;
        for message in buf.chunks(self.message_size) {
            match self.file.write(message) {
                Ok(n) => {
                    sent += n;
                    if n < message.len() {
                        // 続きは呼び出し側が書く (次のメッセージに進むと、間のデータが欠ける)
                        break;
                    }
                }
                Err(e)
                    if sent > 0
                        && matches!(
                            e.kind(),
                            io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                        ) =>
                {
                    break
                }
                Err(e) => return Err(e),
            }
        }
        Ok(sent)
    }
}

/// メッセージ単位のソケットに、1 つのメッセージで送れる大きさを超えて書いたときのエラーか。
#[inline]
fn is_message_too_long(e: &io::Error) -> bool {
    #[cfg(unix)]
    {
        e.raw_os_error() == Some(libc::EMSGSIZE)
    }
    #[cfg(not(unix))]
    {
        let _ = e;
        false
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
            message_size: STDIO_MESSAGE_SIZE,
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
        match self.file.write(buf) {
            Err(e) if is_message_too_long(&e) => self.write_messages(buf, e),
            r => r,
        }
    }

    fn write_vectored(&mut self, bufs: &[io::IoSlice<'_>]) -> io::Result<usize> {
        self.file.write_vectored(bufs)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

// UDP で 1 度に送れる大きさは OS で異なる
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::net::UdpSocket;
    use std::os::fd::OwnedFd;

    /// 大きすぎるメッセージだけを分けて送る。
    #[test]
    fn long_messages_are_split() {
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver
            .set_read_timeout(Some(std::time::Duration::from_secs(10)))
            .unwrap();
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        sender.connect(receiver.local_addr().unwrap()).unwrap();
        let mut out = OutFile::from(File::from(OwnedFd::from(sender)));
        // UDP で送れるのは 64 KiB 弱まで
        let data: Vec<u8> = (0..70_000u32).map(|i| (i % 251) as u8).collect();
        let mut buf = vec![0; 1 << 17];
        let mut receive = |total: usize| {
            let mut got = Vec::new();
            let mut sizes = Vec::new();
            while got.len() < total {
                let n = receiver.recv(&mut buf).unwrap();
                sizes.push(n);
                got.extend_from_slice(&buf[..n]);
            }
            assert!(got == data[..total]);
            sizes
        };

        // 1 回で送れれば分けない
        out.write_all(&data[..5000]).unwrap();
        assert_eq!(receive(5000), [5000]);
        out.write_all(&data).unwrap();
        let sizes = receive(data.len());
        assert_eq!(sizes[..17], [4096; 17]);
        assert_eq!(sizes[17..], [70_000 - 17 * 4096]);
        out.set_message_size(30_000);
        out.write_all(&data).unwrap();
        assert_eq!(receive(data.len()), [30_000, 30_000, 10_000]);
        // 分ける単位でも大きすぎればエラー
        out.set_message_size(69_000);
        let e = out.write_all(&data).unwrap_err();
        assert_eq!(e.raw_os_error(), Some(libc::EMSGSIZE));
    }

    /// 分けて送る途中の、1 度しか返らないエラーを見落とさない。
    #[test]
    fn error_after_a_message_is_reported() {
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        sender.connect(receiver.local_addr().unwrap()).unwrap();
        drop(receiver);
        let mut out = OutFile::from(File::from(OwnedFd::from(sender)));
        // 1 つ目は送れて、2 つ目で相手がいないと分かる
        out.set_message_size(40_000);
        let e = out.write_all(&[0; 70_000]).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::ConnectionRefused);
    }
}
