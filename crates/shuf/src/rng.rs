//! 乱数源。
//!
//! - [`FileRng`]: `--random-source=FILE` のバイトを乱数として使う。gnulib の
//!   `randint_genmax` (棄却法と、使い残した乱数の持ち越し) と `randread` (必要な
//!   バイト数だけ順に読む) を同じ手順で再現し、同じ FILE から GNU と同じ値の列を作る。
//! - [`OsRng`]: 乱数源を指定しない場合。OS の乱数を種にした xoshiro256++ と、
//!   Lemire の方法 (乗算による範囲の縮小) で一様な整数を作る。GNU (ISAAC) とは値の列が
//!   異なるが、出力が乱数で決まる以上、比べられるのは性質だけなので問題にならない。

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read};

use fsh_common::io_error_message;
use fsh_common::quote::locale_quote_bytes;

/// 乱数源のエラー (表示するメッセージ。GNU はこれを表示して終了コード 1 で終える)。
#[derive(Debug)]
pub struct RandError(pub String);

/// 一様な整数の乱数源 (gnulib の `randint_source`)。
pub trait Rand {
    /// `0..choices` の一様な整数を返す (gnulib の `randint_choose`)。`choices` は 1 以上。
    fn choose(&mut self, choices: u64) -> Result<u64, RandError>;
}

/// `--random-source=FILE` の乱数源。
pub struct FileRng {
    /// 読み込み元。Windows で開けなかったディレクトリは `None` (読むと `EISDIR` 相当)。
    file: Option<File>,
    /// エラーメッセージに使う名前。
    name: OsString,
    utf8: bool,
    buf: Box<[u8]>,
    pos: usize,
    len: usize,
    /// まだ使っていない乱数 (`0..=randmax` に一様に分布する)。
    randnum: u64,
    randmax: u64,
}

/// [`FileRng`] の読み込みの単位 (GNU の `RANDREAD_BUFFER_SIZE`)。
const FILE_BUF_SIZE: usize = 4096;

impl FileRng {
    /// `name` を開く。
    ///
    /// # Errors
    ///
    /// 開けなかった場合 (GNU の `fopen` の失敗に当たる)。
    pub fn open(name: OsString, utf8: bool) -> io::Result<Self> {
        let file = match File::open(&name) {
            Ok(f) => Some(f),
            // Windows ではディレクトリを開けないが、GNU (Unix) は開けて、読むときに失敗する
            Err(_) if cfg!(windows) && std::fs::metadata(&name).is_ok_and(|m| m.is_dir()) => None,
            Err(e) => return Err(e),
        };
        Ok(FileRng {
            file,
            name,
            utf8,
            buf: vec![0; FILE_BUF_SIZE].into_boxed_slice(),
            pos: 0,
            len: 0,
            randnum: 0,
            randmax: 0,
        })
    }

    /// 1 バイト読む。ファイルの末尾や読み込みエラーなら GNU の `randread_error` と同じ文言の
    /// エラーを返す。
    #[inline]
    fn byte(&mut self) -> Result<u8, RandError> {
        if self.pos == self.len {
            self.fill()?;
        }
        let b = self.buf[self.pos];
        self.pos += 1;
        Ok(b)
    }

    #[cold]
    fn fill(&mut self) -> Result<(), RandError> {
        let name = || locale_quote_bytes(&fsh_common::osstr::to_bytes(&self.name), self.utf8);
        let Some(file) = self.file.as_mut() else {
            return Err(RandError(format!(
                "{}: read error: {}",
                name(),
                io_error_message(&fsh_common::is_a_directory())
            )));
        };
        loop {
            match file.read(&mut self.buf) {
                Ok(0) => return Err(RandError(format!("{}: end of file", name()))),
                Ok(n) => {
                    self.pos = 0;
                    self.len = n;
                    return Ok(());
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => {
                    return Err(RandError(format!(
                        "{}: read error: {}",
                        name(),
                        io_error_message(&e)
                    )))
                }
            }
        }
    }

    /// gnulib の `randint_genmax`: `0..=genmax` の一様な整数を返す。
    fn genmax(&mut self, genmax: u64) -> Result<u64, RandError> {
        let mut randnum = self.randnum;
        let mut randmax = self.randmax;
        let choices = genmax.wrapping_add(1);
        loop {
            if randmax < genmax {
                // GNU は必要なバイト数を先に求めてまとめて読むが、読む順序と数は同じ
                // (途中でファイルが尽きればどちらもエラーで終了する)
                loop {
                    randnum = (randnum << 8) + u64::from(self.byte()?);
                    randmax = (randmax << 8) + 0xff;
                    if randmax >= genmax {
                        break;
                    }
                }
            }
            if randmax == genmax {
                self.randnum = 0;
                self.randmax = 0;
                return Ok(randnum);
            }
            let excess_choices = randmax - genmax;
            let unusable_choices = excess_choices % choices;
            let last_usable_choice = randmax - unusable_choices;
            let reduced_randnum = randnum % choices;
            if randnum <= last_usable_choice {
                self.randnum = randnum / choices;
                self.randmax = excess_choices / choices;
                return Ok(reduced_randnum);
            }
            // 使えなかった範囲に落ちたという情報を残してやり直す
            randnum = reduced_randnum;
            randmax = unusable_choices - 1;
        }
    }
}

impl Rand for FileRng {
    #[inline]
    fn choose(&mut self, choices: u64) -> Result<u64, RandError> {
        self.genmax(choices - 1)
    }
}

/// OS の乱数を種にした擬似乱数 (xoshiro256++)。
pub struct OsRng {
    s: [u64; 4],
}

impl OsRng {
    /// OS の乱数で種を決める。
    pub fn new() -> Self {
        let mut s = os_seed();
        if s == [0; 4] {
            // xoshiro は全 0 の状態から抜け出せない
            s[0] = 0x9e37_79b9_7f4a_7c15;
        }
        OsRng { s }
    }

    /// 乱数を使わない場合の乱数源 (OS の乱数を読まない。GNU は必要な乱数が
    /// 0 バイトなら乱数源を開かない)。
    pub fn unseeded() -> Self {
        OsRng {
            s: [0x9e37_79b9_7f4a_7c15, 1, 2, 3],
        }
    }

    #[inline(always)]
    fn next_u64(&mut self) -> u64 {
        let s = &mut self.s;
        let result = s[0].wrapping_add(s[3]).rotate_left(23).wrapping_add(s[0]);
        let t = s[1] << 17;
        s[2] ^= s[0];
        s[3] ^= s[1];
        s[1] ^= s[2];
        s[0] ^= s[3];
        s[2] ^= t;
        s[3] = s[3].rotate_left(45);
        result
    }
}

impl Rand for OsRng {
    /// Lemire の方法 (偏りの出る範囲だけ棄却する) で `0..choices` に縮める。
    #[inline(always)]
    fn choose(&mut self, choices: u64) -> Result<u64, RandError> {
        let mut m = u128::from(self.next_u64()) * u128::from(choices);
        if (m as u64) < choices {
            let threshold = choices.wrapping_neg() % choices;
            while (m as u64) < threshold {
                m = u128::from(self.next_u64()) * u128::from(choices);
            }
        }
        Ok((m >> 64) as u64)
    }
}

/// OS の乱数から 256 ビットの種を作る。
///
/// Linux では `getrandom(2)`、その他の Unix では `/dev/urandom` を読む。読めなければ
/// (Windows を含む)、標準ライブラリの `RandomState` (OS の乱数で初期化される SipHash の鍵)
/// から作る。
fn os_seed() -> [u64; 4] {
    #[cfg(unix)]
    {
        let mut bytes = [0u8; 32];
        if fill_os_random(&mut bytes) {
            let mut s = [0u64; 4];
            for (w, chunk) in s.iter_mut().zip(bytes.chunks_exact(8)) {
                *w = u64::from_le_bytes(chunk.try_into().unwrap_or([0; 8]));
            }
            return s;
        }
    }
    hasher_seed()
}

/// `buf` を OS の乱数で埋める。読めたら真。
#[cfg(unix)]
fn fill_os_random(buf: &mut [u8]) -> bool {
    #[cfg(target_os = "linux")]
    {
        let mut filled = 0;
        while filled < buf.len() {
            let rest = &mut buf[filled..];
            // SAFETY: `rest` は書き込み可能な `rest.len()` バイトの領域。
            let r = unsafe { libc::getrandom(rest.as_mut_ptr().cast(), rest.len(), 0) };
            if r > 0 {
                filled += r as usize;
            } else if r < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            } else {
                break;
            }
        }
        if filled == buf.len() {
            return true;
        }
    }
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(buf))
        .is_ok()
}

/// 標準ライブラリの `RandomState` から種を作る。
fn hasher_seed() -> [u64; 4] {
    use std::hash::{BuildHasher, Hasher};
    let state = std::collections::hash_map::RandomState::new();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    let mut s = [0u64; 4];
    for (i, w) in s.iter_mut().enumerate() {
        let mut h = state.build_hasher();
        h.write_u64(i as u64);
        h.write_u64(nanos);
        h.write_u32(std::process::id());
        *w = h.finish();
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file_rng(bytes: &[u8], name: &str) -> FileRng {
        let dir = std::env::temp_dir().join(format!("shuf-rng-{}-{name}", std::process::id()));
        std::fs::write(&dir, bytes).unwrap();
        let r = FileRng::open(dir.clone().into_os_string(), false).unwrap();
        let _ = std::fs::remove_file(&dir);
        r
    }

    #[test]
    fn genmax_matches_gnu_algorithm() {
        // 256 通りはちょうど 1 バイト
        let mut r = file_rng(&[7, 200], "a");
        assert_eq!(r.choose(256).unwrap(), 7);
        assert_eq!(r.choose(256).unwrap(), 200);
        assert!(r.choose(256).is_err());

        // 3 通り: 255 = 3 * 85 なので 0..=254 は使え、余りの情報を持ち越す
        let mut r = file_rng(&[10], "b");
        assert_eq!(r.choose(3).unwrap(), 1); // 10 % 3
                                             // 持ち越した randnum = 3, randmax = 84
        assert_eq!(r.choose(3).unwrap(), 0); // 3 % 3
        assert_eq!(r.choose(1).unwrap(), 0); // 1 通りは読まない
    }

    #[test]
    fn genmax_rejects_and_retries() {
        // 100 通り: 255 - 99 = 156 余り 56 なので last_usable = 199
        // 250 は棄却され、randnum = 50, randmax = 55 になり、次のバイトを足す
        let mut r = file_rng(&[250, 1], "c");
        // randnum = 50 * 256 + 1 = 12801, randmax = 55 * 256 + 255 = 14335
        assert_eq!(r.choose(100).unwrap(), 12801 % 100);
    }

    #[test]
    fn eof_message() {
        let mut r = file_rng(&[], "d");
        let e = r.choose(2).unwrap_err();
        assert!(e.0.ends_with(": end of file"), "{}", e.0);
    }

    #[test]
    fn os_rng_in_range() {
        let mut r = OsRng::new();
        for n in [1u64, 2, 3, 10, 1 << 40, u64::MAX] {
            for _ in 0..100 {
                assert!(r.choose(n).unwrap() < n);
            }
        }
    }
}
