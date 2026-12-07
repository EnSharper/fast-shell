//! 問い合わせの応答の読み込み (gnulib の `yesno`) と、終了時の標準入力の後始末 (`close_stdin`)。
//!
//! GNU と同じく標準入力を stdio のようにバッファ付きで読み、1 行 (`getline`) を読んで末尾の改行を
//! 除き、ロケールの肯定の応答に一致するか (`rpmatch`) で判定する。行を読めなければ (EOF・
//! 読み込みエラー) 否定とする。EOF は以降も EOF のまま (glibc 2.28 以降の stdio と同じ)。
//!
//! 終了時には、読み込んだが使わなかった分だけ標準入力の位置を戻す (シーク可能な場合。GNU の
//! `close_stdin` の `fflush (stdin)`)。読み込みエラーが起きていれば `error closing file` を表示して
//! 失敗とする。
//!
//! 使い方: コマンド全体で 1 つの [`Input`] を持ち、問い合わせのたびに [`Input::yesno`] を呼ぶ。
//! 終了時に [`Input::close`] を呼び、エラーメッセージが返れば `prog: msg` と表示して失敗とする
//! (GNU の `atexit (close_stdin)`)。標準入力を読むのはこの [`Input`] だけにする (読み過ぎた分を
//! 他の読み手は見られないため)。

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};

/// 一度に読む大きさ (glibc の stdio のバッファの既定の大きさ)。
const BUF_SIZE: usize = 4096;

/// 標準入力の読み手。
#[derive(Debug, Default)]
pub struct Input {
    /// 標準入力の複製 (最初に読むときに作る)。
    file: Option<File>,
    buf: Vec<u8>,
    /// `buf` の中の未使用の部分の先頭。
    pos: usize,
    /// EOF に達した。
    eof: bool,
    /// 読み込みエラーが起きた (stdio の `ferror`)。
    error: bool,
    /// ロケールの判定の準備 (Unix の `newlocale` の結果)。
    #[cfg(unix)]
    locale: Option<sys::Locale>,
}

impl Input {
    /// 1 行を読んで、肯定の応答なら真を返す (gnulib の `yesno`)。
    pub fn yesno(&mut self) -> bool {
        let Some(mut line) = self.getline() else {
            return false;
        };
        if line.last() == Some(&b'\n') {
            line.pop();
        }
        // C の文字列として扱うため、NUL の手前までにする
        if let Some(nul) = line.iter().position(|&b| b == 0) {
            line.truncate(nul);
        }
        self.rpmatch(&line)
    }

    #[cfg(unix)]
    fn rpmatch(&mut self, line: &[u8]) -> bool {
        self.locale
            .get_or_insert_with(sys::Locale::new)
            .rpmatch(line)
    }

    /// C ロケールの `rpmatch` (`^[yY]`)。
    #[cfg(not(unix))]
    fn rpmatch(&mut self, line: &[u8]) -> bool {
        matches!(line.first(), Some(b'y' | b'Y'))
    }

    /// 1 行 (改行を含む) を読む (`getline`)。1 バイトも読めなければ `None`。
    fn getline(&mut self) -> Option<Vec<u8>> {
        let mut line = Vec::new();
        loop {
            let rest = &self.buf[self.pos..];
            if let Some(i) = rest.iter().position(|&b| b == b'\n') {
                line.extend_from_slice(&rest[..=i]);
                self.pos += i + 1;
                return Some(line);
            }
            line.extend_from_slice(rest);
            self.pos = self.buf.len();
            if !self.fill() {
                return (!line.is_empty()).then_some(line);
            }
        }
    }

    /// バッファを読み直す。読めたら真。
    fn fill(&mut self) -> bool {
        if self.eof {
            return false;
        }
        if self.file.is_none() {
            match crate::stdin_file() {
                Ok(f) => self.file = Some(f),
                Err(_) => {
                    self.error = true;
                    return false;
                }
            }
        }
        let file = self.file.as_mut().expect("上で開いた");
        self.buf.resize(BUF_SIZE, 0);
        self.pos = 0;
        loop {
            match file.read(&mut self.buf) {
                Ok(0) => {
                    self.buf.clear();
                    self.eof = true;
                    return false;
                }
                Ok(n) => {
                    self.buf.truncate(n);
                    return true;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => {
                    self.buf.clear();
                    self.error = true;
                    return false;
                }
            }
        }
    }

    /// 終了時の後始末 (GNU の `close_stdin` の標準入力の部分)。読み込みエラーが起きていれば、
    /// 表示するエラーメッセージ (`error closing file` と、あればその原因) を返す。
    pub fn close(&mut self) -> Option<String> {
        let unread = self.buf.len() - self.pos;
        if let (Some(file), true) = (&mut self.file, unread > 0) {
            // シークできなければ (パイプ・端末) 何もしない。`unread` はバッファの大きさ以下
            if file.stream_position().is_ok() {
                let back = i64::try_from(unread).unwrap_or(i64::MAX);
                let _ = file.seek(SeekFrom::Current(-back));
            }
        }
        if !self.error {
            return None;
        }
        // 起動時に閉じていた標準入力なら、GNU の fclose が EBADF で失敗して原因が付く
        Some(match crate::stdfds::closed_error(0) {
            Some(e) => format!("error closing file: {}", crate::io_error_message(&e)),
            None => "error closing file".to_owned(),
        })
    }
}

#[cfg(unix)]
mod sys {
    use std::ffi::{c_char, c_int, CString};

    extern "C" {
        /// glibc・macOS の libc の `rpmatch` (libc クレートには無い)。
        fn rpmatch(response: *const c_char) -> c_int;
    }

    /// 環境変数で決まるロケール (GNU の `setlocale (LC_ALL, "")` に当たる)。
    #[derive(Debug)]
    pub struct Locale(libc::locale_t);

    impl Locale {
        /// 環境変数のロケールを作る。作れなければ (存在しないロケール) C ロケールを使う
        /// (GNU の `setlocale` が失敗した場合と同じ)。
        pub fn new() -> Locale {
            // SAFETY: 引数は NUL で終わる有効な文字列。失敗すれば null を返す。
            let mut loc =
                unsafe { libc::newlocale(libc::LC_ALL_MASK, c"".as_ptr(), std::ptr::null_mut()) };
            if loc.is_null() {
                // SAFETY: 同上。
                loc = unsafe {
                    libc::newlocale(libc::LC_ALL_MASK, c"C".as_ptr(), std::ptr::null_mut())
                };
            }
            // freelocale はしない: 作るのはプロセスで 1 度だけで、終了まで (問い合わせのたびに) 使う
            Locale(loc)
        }

        /// `line` がロケールの肯定の応答か (`rpmatch` が正を返すか)。
        pub fn rpmatch(&self, line: &[u8]) -> bool {
            let Ok(s) = CString::new(line) else {
                return false;
            };
            if self.0.is_null() {
                return matches!(line.first(), Some(b'y' | b'Y'));
            }
            // このスレッドだけロケールを切り替えて判定し、元に戻す
            // SAFETY: self.0 は newlocale が返した有効なロケール。s は NUL で終わる有効な文字列。
            unsafe {
                let old = libc::uselocale(self.0);
                let r = rpmatch(s.as_ptr());
                libc::uselocale(old);
                r > 0
            }
        }
    }
}
