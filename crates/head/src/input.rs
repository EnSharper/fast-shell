//! 入力ファイル。

use std::cell::Cell;
use std::fs::File;
use std::io::{self, Seek, SeekFrom};

use fsh_common::safeio::{full_read, safe_read};

/// 入力ファイル (標準入力を含む)。
pub struct Input {
    /// `None` は Windows で開けなかったディレクトリ (読むと `Is a directory` になる)。
    file: Option<File>,
    /// 一度調べた [`Input::info`] の結果。
    info: Cell<Option<Info>>,
}

/// [`Input::info`] の結果。
#[derive(Clone, Copy, Debug)]
pub struct Info {
    /// 通常ファイル (サイズが意味を持つ) か。
    pub regular: bool,
    /// ファイルサイズ (通常ファイルのとき)。
    pub size: u64,
    /// I/O の推奨サイズ (GNU の `ST_BLKSIZE`)。
    pub blksize: u64,
    /// 端末かソケットか。
    ///
    /// これらからパイプへの `splice` は、次のデータを待つ間も出力先のパイプをロックしているので、
    /// コピー済みのデータを読み手が読めない。カーネル内コピーの対象から外す。
    pub interactive: bool,
}

impl Input {
    pub fn new(file: File) -> Self {
        Input {
            file: Some(file),
            info: Cell::new(None),
        }
    }

    /// 読むと `Is a directory` のエラーになる入力 (Windows でディレクトリを指定した場合)。
    pub fn directory() -> Self {
        Input {
            file: None,
            info: Cell::new(None),
        }
    }

    /// カーネル内コピーに使うファイル。
    pub fn file(&self) -> Option<&File> {
        self.file.as_ref()
    }

    /// 割り込み (EINTR) なら読み直す `read`。
    pub fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let Some(file) = self.file.as_mut() else {
            return Err(fsh_common::is_a_directory());
        };
        safe_read(file, buf)
    }

    /// `buf` がいっぱいになるか入力の終わりまで読む (GNU の `full_read`)。
    /// 戻り値は読んだバイト数と、途中で起きたエラー。
    pub fn read_full(&mut self, buf: &mut [u8]) -> (usize, Option<io::Error>) {
        match self.file.as_mut() {
            Some(file) => full_read(file, buf),
            None if buf.is_empty() => (0, None),
            None => (0, Some(fsh_common::is_a_directory())),
        }
    }

    /// 位置 `offset` から `buf` がいっぱいになるか入力の終わりまで読む。
    /// ファイル位置は変わる場合がある (Windows) ので、呼び出し側で設定し直すこと。
    pub fn read_full_at(&mut self, buf: &mut [u8], offset: u64) -> io::Result<usize> {
        let mut filled = 0;
        while filled < buf.len() {
            match self.read_at(&mut buf[filled..], offset + filled as u64) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(filled)
    }

    fn read_at(&mut self, buf: &mut [u8], offset: u64) -> io::Result<usize> {
        let Some(file) = self.file.as_mut() else {
            return Err(fsh_common::is_a_directory());
        };
        #[cfg(unix)]
        {
            std::os::unix::fs::FileExt::read_at(file, buf, offset)
        }
        #[cfg(windows)]
        {
            std::os::windows::fs::FileExt::seek_read(file, buf, offset)
        }
        #[cfg(not(any(unix, windows)))]
        {
            file.seek(SeekFrom::Start(offset))?;
            file.read(buf)
        }
    }

    pub fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        match self.file.as_mut() {
            Some(file) => file.seek(pos),
            None => Err(io::Error::from(io::ErrorKind::Unsupported)),
        }
    }

    /// 読み込みがデータの到着を待つ可能性がある入力 (パイプ・端末・ソケットなど) か。
    ///
    /// Linux では、これらの位置は変えられない (`ESPIPE`) ことで見分ける。多数のファイルを処理するときに
    /// ファイルごとに呼ぶので、`fstat` より軽い方法を使う。位置を変えられるデバイスなど (`/dev/null` や、
    /// 読み込みで待つことがある `/proc/kmsg`) も「待たない」側に入る。これらの前でも、GNU は出力先が
    /// 端末でなければ溜めたまま待つ。
    pub fn may_block(&mut self) -> bool {
        if cfg!(target_os = "linux") {
            self.seek(SeekFrom::Current(0)).is_err()
        } else {
            !self.info().is_ok_and(|i| i.regular)
        }
    }

    /// 種類とサイズ (GNU の `fstat`)。最初の呼び出しで調べた結果を覚えておく。
    pub fn info(&self) -> io::Result<Info> {
        if let Some(info) = self.info.get() {
            return Ok(info);
        }
        let info = self.query_info()?;
        self.info.set(Some(info));
        Ok(info)
    }

    fn query_info(&self) -> io::Result<Info> {
        let Some(file) = self.file.as_ref() else {
            return Ok(Info {
                regular: false,
                size: 0,
                blksize: DEFAULT_BLKSIZE,
                interactive: false,
            });
        };
        let meta = file.metadata()?;
        #[cfg(unix)]
        let (regular, blksize, interactive) = {
            use std::os::unix::fs::{FileTypeExt, MetadataExt};
            // gnulib の ST_BLKSIZE と同じく、異常な値なら DEV_BSIZE (512)
            let b = meta.blksize();
            let blksize = if b > 0 && b <= (usize::MAX / 8 + 1) as u64 {
                b
            } else {
                512
            };
            let kind = meta.file_type();
            let interactive = kind.is_socket()
                || (kind.is_char_device() && std::io::IsTerminal::is_terminal(file));
            (kind.is_file(), blksize, interactive)
        };
        #[cfg(not(unix))]
        let (regular, blksize, interactive) = (
            fsh_common::regular_file_metadata(file)?.is_some(),
            DEFAULT_BLKSIZE,
            false,
        );
        Ok(Info {
            regular,
            size: meta.len(),
            blksize,
            interactive,
        })
    }
}

/// `st_blksize` が無い環境での値。
const DEFAULT_BLKSIZE: u64 = 4096;
