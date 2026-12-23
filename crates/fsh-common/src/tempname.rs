//! 他と重ならない名前の一時ファイルの作成 (gnulib の tempname.c の `try_tempname_len` と同じ手順)。
//!
//! 名前を 62 文字 (`a-z A-Z 0-9`) の乱数の文字で作って作成を試み、名前が既にあれば (`EEXIST`)
//! 別の名前で 62³ 回まで試す ([`with_random_name`])。乱数は OS の乱数 (Linux は
//! `getrandom (GRND_NONBLOCK)`、macOS は `getentropy`) から 64 ビットずつ取り、偏りが出ない
//! 範囲の値だけを使って 1 回あたり 10 文字を取り出す (gnulib と同じ)。
//!
//! ファイルは [`create_new`] で、持ち主だけが読み書きできるモード 0600 で作る (`mkstemp` と同じ)。

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

/// 名前に使う文字 (gnulib と同じ並び)。
const LETTERS: &[u8; 62] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

/// 64 ビットの乱数 1 つから取り出す 62 進の桁数 (62^10 < 2^64)。
const BASE_62_DIGITS: u32 = 10;

/// 62^10。
const BASE_62_POWER: u64 = 62u64.pow(BASE_62_DIGITS);

/// この値以上の乱数は 10 桁に偏りが出るので捨てる。
const BIASED_MIN: u64 = u64::MAX - u64::MAX % BASE_62_POWER;

// 捨てる範囲は 62^10 未満 (取り直しはまれ)
const _: () = assert!(u64::MAX - BIASED_MIN < BASE_62_POWER);

/// 試す名前の数の上限 (gnulib の `ATTEMPTS_MIN` = 62³。glibc の `TMP_MAX` と同じ)。
const ATTEMPTS: u32 = 62 * 62 * 62;

/// 乱数の `len` 文字を `create` に渡して作成を試み、名前が既にあれば (`EEXIST`) 別の文字で
/// やり直す。作れたら `create` の値を返す。
///
/// `create` は、名前が既にあることを [`already_exists`] が真になるエラーで返すこと ([`create_new`] と
/// [`normalize_exists`] がそうする)。
///
/// # Errors
///
/// `create` が返した `EEXIST` 以外のエラー。名前を 62³ 回試しても作れなければ `EEXIST`
/// (gnulib と同じ)。
pub fn with_random_name<T>(
    len: usize,
    mut create: impl FnMut(&str) -> io::Result<T>,
) -> io::Result<T> {
    let mut rng = Base62::default();
    let mut name = String::with_capacity(len);
    for _ in 0..ATTEMPTS {
        name.clear();
        name.extend((0..len).map(|_| char::from(LETTERS[rng.next_digit()])));
        match create(&name) {
            Err(e) if already_exists(&e) => {}
            r => return r,
        }
    }
    Err(exists_error())
}

/// 新しいファイル `path` を読み書き用に作る (`O_RDWR | O_CREAT | O_EXCL | O_CLOEXEC`、モード 0600。
/// 他の利用者は開けない)。
///
/// `delete_on_close` は Windows だけで意味を持ち、ハンドルをすべて閉じたときに削除されるようにする
/// (Unix では作った後に呼び出し側で削除する)。
///
/// # Errors
///
/// 作れなかった場合。名前が既にあれば [`already_exists`] が真のエラー。
pub fn create_new(path: &Path, delete_on_close: bool) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let _ = delete_on_close;
        opts.mode(0o600);
    }
    #[cfg(windows)]
    if delete_on_close {
        use std::os::windows::fs::OpenOptionsExt;
        /// `FILE_FLAG_DELETE_ON_CLOSE`。
        const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
        opts.custom_flags(FILE_FLAG_DELETE_ON_CLOSE);
    }
    opts.open(path).map_err(|e| normalize_exists(path, e))
}

/// `path` を作ろうとして失敗したエラー `e` を、名前が既にあったのなら `EEXIST` に揃える
/// (Windows では、同名のディレクトリがあるとファイルの作成がアクセス拒否になる)。
pub fn normalize_exists(path: &Path, e: io::Error) -> io::Error {
    if cfg!(windows)
        && e.kind() == io::ErrorKind::PermissionDenied
        && std::fs::symlink_metadata(path).is_ok()
    {
        return exists_error();
    }
    e
}

/// 62 進の桁を順に取り出す乱数 (gnulib の `vdigbuf`・`vdigits`)。
#[derive(Default)]
struct Base62 {
    /// 直前に取った乱数 (取れなかったときの代わりの値の種にもする)。
    v: u64,
    buf: u64,
    digits: u32,
}

impl Base62 {
    fn next_digit(&mut self) -> usize {
        if self.digits == 0 {
            // 質の良い乱数のときだけ偏りを気にする
            loop {
                let (v, good) = random_bits(self.v);
                self.v = v;
                if !(good && BIASED_MIN <= v) {
                    break;
                }
            }
            self.buf = self.v;
            self.digits = BASE_62_DIGITS;
        }
        let d = (self.buf % 62) as usize;
        self.buf /= 62;
        self.digits -= 1;
        d
    }
}

/// 64 ビットの乱数と、それが OS の乱数か (偽なら代わりの値)。
fn random_bits(seed: u64) -> (u64, bool) {
    let mut bytes = [0u8; 8];
    if os_random(&mut bytes) {
        return (u64::from_ne_bytes(bytes), true);
    }
    (fallback_bits(seed), false)
}

/// `buf` を OS の乱数で埋める。埋められたら真。
#[cfg(any(target_os = "linux", target_os = "android"))]
fn os_random(buf: &mut [u8; 8]) -> bool {
    // gnulib と同じく、起動直後に長く待たないよう GRND_NONBLOCK を付ける
    // SAFETY: `buf` は書き込み可能な 8 バイトの領域。
    let n = unsafe { libc::getrandom(buf.as_mut_ptr().cast(), buf.len(), libc::GRND_NONBLOCK) };
    n == buf.len() as isize
}

/// `buf` を OS の乱数で埋める。埋められたら真。
#[cfg(target_vendor = "apple")]
fn os_random(buf: &mut [u8; 8]) -> bool {
    // SAFETY: `buf` は書き込み可能な 8 バイト (getentropy の上限 256 バイト以下) の領域。
    unsafe { libc::getentropy(buf.as_mut_ptr().cast(), buf.len()) == 0 }
}

/// Windows 等では OS の乱数を直接は取らず、[`fallback_bits`] を使う。
#[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
fn os_random(_buf: &mut [u8; 8]) -> bool {
    false
}

/// gnulib の `mix_random_values`: 乱数でない値どうしを混ぜる。
#[cfg(unix)]
fn mix_random_values(r: u64, s: u64) -> u64 {
    r.wrapping_mul(2_862_933_555_777_941_757)
        .wrapping_add(3_037_000_493)
        ^ s
}

#[cfg(unix)]
extern "C" {
    /// C 標準の `clock`: プロセスの CPU 時間 (失敗したら -1)。
    fn clock() -> libc::clock_t;
}

/// OS の乱数を取れないとき (seccomp で `getrandom` が拒まれた等) の値。gnulib の
/// `random_bits` と同じく、前の値に時刻 (`CLOCK_REALTIME` の秒・ナノ秒) と `clock ()` を混ぜる。
///
/// 標準ライブラリの `RandomState` は鍵を作れないと (`/dev/urandom` も開けない chroot 等) panic
/// するため使わない。
#[cfg(unix)]
fn fallback_bits(seed: u64) -> u64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let v = mix_random_values(seed, now.as_secs());
    let v = mix_random_values(v, u64::from(now.subsec_nanos()));
    // SAFETY: C 標準の `clock` (libc クレートに宣言が無い) を、引数無しで呼ぶだけ。
    let cpu = unsafe { clock() };
    // C の `(random_value) clock ()` と同じく、ビットをそのまま広げる (失敗の -1 も混ぜる)
    mix_random_values(v, cpu as u64)
}

/// Windows では OS の乱数を直接は取らず、標準ライブラリの `RandomState` (OS の乱数で
/// 初期化される SipHash の鍵。作るたびに鍵が変わる) で、前の値と時刻とプロセス ID をハッシュする。
#[cfg(not(unix))]
fn fallback_bits(seed: u64) -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(seed);
    h.write_u128(nanos);
    h.write_u32(std::process::id());
    h.finish()
}

/// 名前を使い切ったときのエラー (`EEXIST`)。
pub fn exists_error() -> io::Error {
    #[cfg(unix)]
    {
        io::Error::from_raw_os_error(libc::EEXIST)
    }
    #[cfg(not(unix))]
    {
        io::Error::from(io::ErrorKind::AlreadyExists)
    }
}

/// 名前が既にあることを表すエラーか (`EEXIST`)。
pub fn already_exists(e: &io::Error) -> bool {
    #[cfg(unix)]
    {
        e.raw_os_error() == Some(libc::EEXIST)
    }
    #[cfg(not(unix))]
    {
        e.kind() == io::ErrorKind::AlreadyExists
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_are_in_range() {
        let mut rng = Base62::default();
        let mut seen = [false; 62];
        for _ in 0..10_000 {
            seen[rng.next_digit()] = true;
        }
        assert!(seen.iter().all(|&s| s));
    }

    #[test]
    fn fallback_changes() {
        let a = fallback_bits(0);
        let b = fallback_bits(a);
        assert_ne!(a, b);
    }

    #[test]
    fn biased_min() {
        assert_eq!(BASE_62_POWER, 839_299_365_868_340_224);
        assert_eq!(BIASED_MIN % BASE_62_POWER, 0);
    }

    /// 名前が既にあれば別の名前でやり直し、62³ 回で `EEXIST` を返す。他のエラーではやり直さない。
    #[test]
    fn retries_on_collision() {
        let mut names = Vec::new();
        let got = with_random_name(6, |n| {
            names.push(n.to_owned());
            if names.len() < 5 {
                Err(exists_error())
            } else {
                Ok(n.to_owned())
            }
        })
        .unwrap();
        assert_eq!(names.len(), 5);
        assert_eq!(got, names[4]);
        assert!(names
            .iter()
            .all(|n| n.len() == 6 && n.bytes().all(|b| b.is_ascii_alphanumeric())));
        names.sort();
        names.dedup();
        assert_eq!(names.len(), 5);

        let mut tries = 0u32;
        let e = with_random_name(6, |_| -> io::Result<()> {
            tries += 1;
            Err(exists_error())
        })
        .unwrap_err();
        assert!(already_exists(&e));
        assert_eq!(tries, ATTEMPTS);

        let mut tries = 0;
        let e = with_random_name(6, |_| -> io::Result<()> {
            tries += 1;
            Err(io::Error::from(io::ErrorKind::NotFound))
        })
        .unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
        assert_eq!(tries, 1);
    }

    /// 既にある名前 (ファイル・ディレクトリ) には作らず、Unix ではモードが 0600。
    #[test]
    fn create_new_is_private_and_exclusive() {
        let dir = std::env::temp_dir().join(format!("fsh-tempname-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("f");
        let f = create_new(&path, false).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(f.metadata().unwrap().permissions().mode() & 0o7777, 0o600);
        }
        drop(f);
        assert!(already_exists(&create_new(&path, false).unwrap_err()));
        std::fs::create_dir(dir.join("d")).unwrap();
        assert!(already_exists(
            &create_new(&dir.join("d"), false).unwrap_err()
        ));
        drop(create_new(&dir.join("t"), true).unwrap());
        assert_eq!(dir.join("t").exists(), cfg!(not(windows)));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
