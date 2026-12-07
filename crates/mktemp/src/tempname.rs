//! 一時ファイル・ディレクトリの作成 (gnulib の tempname.c の `try_tempname_len` と同じ手順)。
//!
//! 雛形の `X` を 62 文字 (`a-z A-Z 0-9`) の乱数の文字に置き換えて作成を試み、名前が既に
//! あれば (`EEXIST`) 別の名前で 62³ 回まで試す。乱数は OS の乱数 (Linux は
//! `getrandom (GRND_NONBLOCK)`、macOS は `getentropy`) から 64 ビットずつ取り、偏りが出ない
//! 範囲の値だけを使って 1 回あたり 10 文字を取り出す (gnulib と同じ)。

use std::ffi::OsString;
use std::io;
use std::path::Path;

use fsh_common::osstr;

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

/// 作るものの種類 (gnulib の `GT_FILE`・`GT_DIR`・`GT_NOCREATE`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    NoCreate,
}

/// 1 回の試行の結果。
enum Attempt {
    Created,
    Exists,
}

/// `name` の末尾の `suffix_len` バイトの直前の `x_len` バイトを乱数の文字に置き換えながら、
/// `kind` のものを作る。成功したら作った名前を返す。
///
/// 名前を使い切ったら `EEXIST` のエラーを返す (gnulib と同じ)。
pub fn generate(name: &[u8], x_len: usize, suffix_len: usize, kind: Kind) -> io::Result<OsString> {
    let mut buf = name.to_vec();
    let start = buf.len() - suffix_len - x_len;
    let mut rng = Base62::default();
    for _ in 0..ATTEMPTS {
        for b in &mut buf[start..start + x_len] {
            *b = LETTERS[rng.next_digit()];
        }
        let path = osstr::from_bytes(&buf);
        match try_create(Path::new(&path), kind)? {
            Attempt::Created => return Ok(path),
            Attempt::Exists => {}
        }
    }
    Err(exists_error())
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
fn exists_error() -> io::Error {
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
fn is_exists(e: &io::Error) -> bool {
    #[cfg(unix)]
    {
        e.raw_os_error() == Some(libc::EEXIST)
    }
    #[cfg(not(unix))]
    {
        e.kind() == io::ErrorKind::AlreadyExists
    }
}

/// `path` に `kind` のものを作る。名前が既にあれば `Exists`、他のエラーはそのまま返す。
fn try_create(path: &Path, kind: Kind) -> io::Result<Attempt> {
    let result = match kind {
        Kind::File => create_file(path),
        Kind::Dir => create_dir(path),
        Kind::NoCreate => return check_absent(path),
    };
    match result {
        Ok(()) => Ok(Attempt::Created),
        Err(e) if is_exists(&e) => Ok(Attempt::Exists),
        // Windows では同名のディレクトリがあるとファイルの作成がアクセス拒否になる
        Err(e)
            if cfg!(windows)
                && e.kind() == io::ErrorKind::PermissionDenied
                && std::fs::symlink_metadata(path).is_ok() =>
        {
            Ok(Attempt::Exists)
        }
        Err(e) => Err(e),
    }
}

/// gnulib の `try_file`: `O_RDWR | O_CREAT | O_EXCL`、モード 0600 で作って閉じる。
fn create_file(path: &Path) -> io::Result<()> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    close(opts.open(path)?)
}

/// gnulib の `try_dir`: モード 0700 で作る。
fn create_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir(path)
    }
}

/// gnulib の `try_nocreate`: `lstat` して、無ければ (`ENOENT`) 成功、あれば既にある扱い。
fn check_absent(path: &Path) -> io::Result<Attempt> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(Attempt::Exists),
        Err(e) if is_not_found(&e) => Ok(Attempt::Created),
        #[cfg(unix)]
        Err(e) if e.raw_os_error() == Some(libc::EOVERFLOW) => Ok(Attempt::Exists),
        Err(e) => Err(e),
    }
}

/// `ENOENT` か (Windows ではパスの途中が無い場合を含む)。
fn is_not_found(e: &io::Error) -> bool {
    #[cfg(unix)]
    {
        e.raw_os_error() == Some(libc::ENOENT)
    }
    #[cfg(not(unix))]
    {
        e.kind() == io::ErrorKind::NotFound
    }
}

/// ファイルを閉じ、`close` のエラーを返す。
#[cfg(unix)]
fn close(file: std::fs::File) -> io::Result<()> {
    use std::os::fd::IntoRawFd;
    let fd = file.into_raw_fd();
    // SAFETY: `into_raw_fd` で所有権を受け取った記述子を一度だけ閉じる。
    if unsafe { libc::close(fd) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Windows ではハンドルを閉じるときのエラーを報告しない。
#[cfg(not(unix))]
fn close(file: std::fs::File) -> io::Result<()> {
    drop(file);
    Ok(())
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

    #[test]
    fn creates_and_retries() {
        let dir = std::env::temp_dir().join(format!("mktemp-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let mut tmpl = osstr::to_bytes(dir.as_os_str()).into_owned();
        tmpl.extend_from_slice(b"/aXXXb");
        let a = generate(&tmpl, 3, 1, Kind::File).unwrap();
        let b = generate(&tmpl, 3, 1, Kind::Dir).unwrap();
        assert!(Path::new(&a).is_file());
        assert!(Path::new(&b).is_dir());
        let c = generate(&tmpl, 3, 1, Kind::NoCreate).unwrap();
        assert!(!Path::new(&c).exists());
        let c = osstr::to_bytes(&c).into_owned();
        assert_eq!(c.len(), tmpl.len());
        assert!(c.ends_with(b"b"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
