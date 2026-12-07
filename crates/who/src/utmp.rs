//! utmp の読み込み (gnulib の `readutmp.c`・`boot-time-aux.h` に相当)。
//!
//! - Linux (glibc): utmp のファイルを直接読み、glibc の `struct utmpx` (`libc::utmpx`) の並びで
//!   解釈する。glibc の `getutxent` は 1 件ごとに `fcntl` のロック・`alarm`・`pread` を行うが、
//!   ここではファイルを 1 回で読む (結果は同じ。ロックは取らない)。開けない・読めない
//!   (ディレクトリ・パイプ等) ファイルは、glibc と同じく 0 件として扱う。
//! - macOS: libc の `utmpxname`・`getutxent` で読む (gnulib と同じ)。
//! - Windows: utmp が無いため常に 0 件 (GNU の native Windows 版も、起動時刻を除いて 0 件)。
//!
//! gnulib と同じく、既定の utmp のファイル ([`UTMP_FILE`]) を読んだときに起動時刻の記録が
//! 無ければ、起動時刻を推定した記録を末尾に足す。

use std::borrow::Cow;
use std::ffi::OsStr;

/// 既定の utmp のファイル (gnulib の `UTMP_FILE`)。
#[cfg(target_vendor = "apple")]
pub const UTMP_FILE: &str = "/var/run/utmpx";
/// 既定の utmp のファイル (gnulib の `UTMP_FILE`)。
#[cfg(all(unix, not(target_vendor = "apple")))]
pub const UTMP_FILE: &str = "/var/run/utmp";
/// 既定の utmp のファイル (gnulib の `UTMP_FILE`)。
#[cfg(not(unix))]
pub const UTMP_FILE: &str = "/etc/utmp";

/// よく使われる wtmp のファイル (gnulib の `WTMP_FILE`。ヘルプの文面に使う)。
#[cfg(unix)]
pub const WTMP_FILE: &str = "/var/log/wtmp";
/// よく使われる wtmp のファイル (gnulib の `WTMP_FILE`。ヘルプの文面に使う)。
#[cfg(not(unix))]
pub const WTMP_FILE: &str = "/etc/wtmp";

/// 記録の種類 (`ut_type`)。値は Linux と macOS で共通 (時刻の変更だけが異なる)。
pub const RUN_LVL: i16 = 1;
pub const BOOT_TIME: i16 = 2;
/// 時刻の変更後 (`NEW_TIME`)。
#[cfg(target_vendor = "apple")]
pub const NEW_TIME: i16 = 4;
/// 時刻の変更後 (`NEW_TIME`)。
#[cfg(not(target_vendor = "apple"))]
pub const NEW_TIME: i16 = 3;
pub const INIT_PROCESS: i16 = 5;
pub const LOGIN_PROCESS: i16 = 6;
pub const USER_PROCESS: i16 = 7;
pub const DEAD_PROCESS: i16 = 8;

/// `read_utmp` の指定: プロセスが存在しない利用者の記録を除く (`READ_UTMP_CHECK_PIDS`)。
pub const CHECK_PIDS: u32 = 1;
/// `read_utmp` の指定: 利用者のプロセス以外の記録を除く (`READ_UTMP_USER_PROCESS`)。
pub const USER_PROCESS_ONLY: u32 = 2;

/// utmp の 1 件 (gnulib の `struct gl_utmp`)。文字列は NUL の手前まで。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Utmp<'a> {
    pub user: Cow<'a, [u8]>,
    pub id: Cow<'a, [u8]>,
    pub line: Cow<'a, [u8]>,
    pub host: Cow<'a, [u8]>,
    /// 時刻 (UNIX 時刻の秒)。
    pub sec: i64,
    pub pid: i32,
    pub ut_type: i16,
    pub termination: i32,
    pub exit: i32,
}

impl Utmp<'_> {
    /// 利用者のプロセスか (gnulib の `IS_USER_PROCESS`)。
    pub fn is_user_process(&self) -> bool {
        !self.user.is_empty() && self.ut_type == USER_PROCESS
    }

    /// 利用者名の末尾の空白を除いたもの (gnulib の `extract_trimmed_name`)。
    pub fn trimmed_name(&self) -> &[u8] {
        let n = self
            .user
            .iter()
            .rposition(|&b| b != b' ')
            .map_or(0, |i| i + 1);
        &self.user[..n]
    }

    /// 起動時刻を推定した記録 (gnulib が足す `reboot` の記録)。
    #[cfg_attr(
        not(any(target_os = "linux", target_vendor = "apple")),
        expect(dead_code, reason = "utmp を読む Unix でだけ使う")
    )]
    fn boot(sec: i64, line: &'static [u8]) -> Self {
        Utmp {
            user: Cow::Borrowed(b"reboot"),
            id: Cow::Borrowed(b""),
            line: Cow::Borrowed(line),
            host: Cow::Borrowed(b""),
            sec,
            pid: 0,
            ut_type: BOOT_TIME,
            termination: 0,
            exit: 0,
        }
    }
}

/// NUL の手前まで (`strnlen`)。
#[cfg_attr(
    not(any(target_os = "linux", target_vendor = "apple")),
    expect(dead_code, reason = "utmp を読む Unix でだけ使う")
)]
fn until_nul(s: &[u8]) -> &[u8] {
    match s.iter().position(|&b| b == 0) {
        Some(n) => &s[..n],
        None => s,
    }
}

/// 呼び出し側の指定 `options` で残す記録か (gnulib の `desirable_utmp_entry`)。
#[cfg_attr(
    all(not(any(target_os = "linux", target_vendor = "apple")), not(test)),
    expect(dead_code, reason = "utmp を読む Unix でだけ使う")
)]
fn desirable(ut: &Utmp<'_>, options: u32) -> bool {
    let user_proc = ut.is_user_process();
    if options & USER_PROCESS_ONLY != 0 && !user_proc {
        return false;
    }
    if options & CHECK_PIDS != 0 && user_proc && ut.pid > 0 && crate::sys::process_is_gone(ut.pid) {
        return false;
    }
    true
}

/// 起動時刻の記録があるか。
#[cfg_attr(
    not(any(target_os = "linux", target_vendor = "apple")),
    expect(dead_code, reason = "utmp を読む Unix でだけ使う")
)]
fn have_boot_time(entries: &[Utmp<'_>]) -> bool {
    entries.iter().any(|u| u.ut_type == BOOT_TIME)
}

/// utmp のファイル `file` を読む (gnulib の `read_utmp`)。
///
/// Linux では記録の文字列が `buf` (ファイルの中身を読み込む) を指す。読めないファイルは
/// 0 件 (エラーにしない。glibc の `getutxent` と同じ)。
pub fn read_utmp<'a>(file: &OsStr, buf: &'a mut Vec<u8>, options: u32) -> Vec<Utmp<'a>> {
    read_utmp_errno(file, buf, options).0
}

/// [`read_utmp`] と同じく読み、読み込みで最後に起きたエラーの `errno` も返す。
///
/// glibc の `getutxent` はエラーを返さずに 0 件として扱うが、`errno` は残る (開けなければ `open` の、
/// 読めなければ `pread` の `errno`。最後まで読めれば変えない)。GNU の uptime はそれを表示に使う。
/// エラーが無ければ `None`。
#[cfg(target_os = "linux")]
pub fn read_utmp_errno<'a>(
    file: &OsStr,
    buf: &'a mut Vec<u8>,
    options: u32,
) -> (Vec<Utmp<'a>>, Option<i32>) {
    use std::mem::{offset_of, size_of};

    use libc::utmpx;

    let file_is_utmp = file == UTMP_FILE;
    let (name, access_errno) = glibc_file_name(file);
    let (data, read_errno) = read_file(&name);
    *buf = data;
    // 読み込みのエラーが無ければ、ファイル名を決めるときの `access` の `errno` が残る
    let errno = read_errno.or(access_errno);
    let size = size_of::<utmpx>();
    let field = |rec: &'a [u8], off: usize, len: usize| -> Cow<'a, [u8]> {
        Cow::Borrowed(until_nul(&rec[off..off + len]))
    };
    let mut entries = Vec::new();
    let mut runlevel_sec = 0;
    let buf: &'a [u8] = buf;
    for rec in buf.chunks_exact(size) {
        // SAFETY: `rec` は `utmpx` の大きさのバイト列で、`utmpx` は整数 (と整数の配列) だけの
        // 構造体なので、どのビットの並びも有効な値。境界がそろっていないため read_unaligned で読む。
        let ut: utmpx = unsafe { std::ptr::read_unaligned(rec.as_ptr().cast()) };
        #[allow(clippy::useless_conversion, reason = "tv_sec の型はターゲットで異なる")]
        let sec = i64::from(ut.ut_tv.tv_sec);
        let entry = Utmp {
            user: field(rec, offset_of!(utmpx, ut_user), ut.ut_user.len()),
            id: field(rec, offset_of!(utmpx, ut_id), ut.ut_id.len()),
            line: field(rec, offset_of!(utmpx, ut_line), ut.ut_line.len()),
            host: field(rec, offset_of!(utmpx, ut_host), ut.ut_host.len()),
            sec,
            pid: ut.ut_pid,
            ut_type: ut.ut_type,
            termination: i32::from(ut.ut_exit.e_termination),
            exit: i32::from(ut.ut_exit.e_exit),
        };
        // 起動直後に時計が合っていない場合の補正に使う runlevel の記録の時刻
        // (gnulib は名前を NUL まで含めて比べる)
        let user_off = offset_of!(utmpx, ut_user);
        let line_off = offset_of!(utmpx, ut_line);
        if file_is_utmp
            && rec[user_off..user_off + 9] == *b"runlevel\0"
            && rec[line_off..line_off + 2] == *b"~\0"
        {
            runlevel_sec = sec;
        }
        if desirable(&entry, options) {
            entries.push(entry);
        }
    }

    if options & USER_PROCESS_ONLY == 0 && file_is_utmp {
        // Raspbian の補正: 起動時刻が 1970 年の直後なら runlevel の記録の時刻にする
        if let Some(boot) = entries.iter_mut().find(|u| u.ut_type == BOOT_TIME) {
            if boot.sec <= 60 && runlevel_sec != 0 {
                boot.sec = runlevel_sec;
            }
        }
        if !have_boot_time(&entries) {
            if let Some(sec) = crate::sys::boot_time_from_files() {
                entries.push(Utmp::boot(sec, b"~"));
            }
        }
    }
    if options & USER_PROCESS_ONLY == 0 && file_is_utmp && !have_boot_time(&entries) {
        if let Some(sec) = crate::sys::boot_time_from_uptime() {
            entries.push(Utmp::boot(sec, b"~"));
        }
    }
    (entries, errno)
}

// glibc の `struct utmpx` の大きさ (libc の設定で並びが変わったらビルドを止める)
#[cfg(all(target_os = "linux", any(target_arch = "x86", target_arch = "x86_64")))]
const _: () = assert!(std::mem::size_of::<libc::utmpx>() == 384);
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
const _: () = assert!(std::mem::size_of::<libc::utmpx>() == 400);

/// glibc の `utmpxname` が開くファイル名 (`TRANSFORM_UTMP_FILE_NAME`) と、その判断に使った
/// `access` が失敗した場合の `errno`。
///
/// `/var/run/utmp`・`/var/log/wtmp` は `x` の付いた方があればそちらを、`/var/run/utmpx`・
/// `/var/log/wtmpx` は無ければ `x` の無い方を開く。
#[cfg(target_os = "linux")]
fn glibc_file_name(file: &OsStr) -> (Cow<'_, OsStr>, Option<i32>) {
    for (x, plain) in [
        ("/var/run/utmpx", "/var/run/utmp"),
        ("/var/log/wtmpx", "/var/log/wtmp"),
    ] {
        if file == x || file == plain {
            // glibc は `access (x, F_OK)` で確かめる
            let err = std::fs::metadata(x)
                .err()
                .map(|e| e.raw_os_error().unwrap_or(0));
            return match (file == x, err) {
                (true, Some(_)) => (Cow::Borrowed(OsStr::new(plain)), err),
                (false, None) => (Cow::Borrowed(OsStr::new(x)), None),
                _ => (Cow::Borrowed(file), err),
            };
        }
    }
    (Cow::Borrowed(file), None)
}

/// ファイルの中身を先頭から読む (glibc と同じく `pread` で読むので、パイプ等は読めない)。
///
/// 開けない・途中で読めなくなった場合は、それまでに読めた分とエラーの `errno` を返す。
#[cfg(target_os = "linux")]
fn read_file(name: &OsStr) -> (Vec<u8>, Option<i32>) {
    use std::os::unix::fs::FileExt;

    let mut data = Vec::new();
    let f = match std::fs::File::open(name) {
        Ok(f) => f,
        Err(e) => return (data, e.raw_os_error()),
    };
    let hint = f.metadata().map_or(0, |m| m.len());
    data.reserve(usize::try_from(hint).unwrap_or(0).min(1 << 30) + 1);
    let mut chunk = vec![0u8; 1 << 16];
    let mut pos = 0u64;
    loop {
        match f.read_at(&mut chunk, pos) {
            Ok(0) => break,
            Ok(n) => {
                data.extend_from_slice(&chunk[..n]);
                pos += n as u64;
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return (data, e.raw_os_error()),
        }
    }
    (data, None)
}

/// utmp のファイル `file` を読む (gnulib の `read_utmp`。macOS は libc の `getutxent`)。
///
/// `errno` は分からないので常に `None`。
#[cfg(target_vendor = "apple")]
pub fn read_utmp_errno<'a>(
    file: &OsStr,
    _buf: &'a mut Vec<u8>,
    options: u32,
) -> (Vec<Utmp<'a>>, Option<i32>) {
    use std::os::unix::ffi::OsStrExt;

    let mut entries = Vec::new();
    let mut name = file.as_bytes().to_vec();
    name.push(0);
    // SAFETY: `name` は NUL で終わる。これらの関数は単一スレッドで順に呼ぶ。返された記録は
    // 次の `getutxent` までの間だけ読む (すぐに複製する)。
    unsafe {
        // gnulib と同じく戻り値は見ない
        libc::utmpxname(name.as_ptr().cast());
        libc::setutxent();
        loop {
            let p = libc::getutxent();
            if p.is_null() {
                break;
            }
            let ut = &*p;
            let bytes = |s: &[libc::c_char]| -> Cow<'a, [u8]> {
                // c_char は i8 か u8 で、バイトとして読む
                let s: &[u8] = std::slice::from_raw_parts(s.as_ptr().cast(), s.len());
                Cow::Owned(until_nul(s).to_vec())
            };
            let entry = Utmp {
                user: bytes(&ut.ut_user),
                id: bytes(&ut.ut_id),
                line: bytes(&ut.ut_line),
                host: bytes(&ut.ut_host),
                sec: ut.ut_tv.tv_sec,
                pid: ut.ut_pid,
                ut_type: ut.ut_type,
                termination: 0,
                exit: 0,
            };
            if desirable(&entry, options) {
                entries.push(entry);
            }
        }
        libc::endutxent();
    }
    if options & USER_PROCESS_ONLY == 0 && file == UTMP_FILE && !have_boot_time(&entries) {
        if let Some(sec) = crate::sys::boot_time_from_sysctl() {
            entries.push(Utmp::boot(sec, b""));
        }
    }
    (entries, None)
}

/// utmp のファイル `file` を読む。utmp の無いプラットフォームでは常に 0 件。
#[cfg(not(any(target_os = "linux", target_vendor = "apple")))]
pub fn read_utmp_errno<'a>(
    _file: &OsStr,
    _buf: &'a mut Vec<u8>,
    _options: u32,
) -> (Vec<Utmp<'a>>, Option<i32>) {
    (Vec::new(), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(name: &'static [u8], ut_type: i16) -> Utmp<'static> {
        Utmp {
            user: Cow::Borrowed(name),
            id: Cow::Borrowed(b""),
            line: Cow::Borrowed(b"tty1"),
            host: Cow::Borrowed(b""),
            sec: 0,
            pid: 0,
            ut_type,
            termination: 0,
            exit: 0,
        }
    }

    #[test]
    fn trimmed_name() {
        assert_eq!(user(b"bob  ", USER_PROCESS).trimmed_name(), b"bob");
        assert_eq!(user(b"   ", USER_PROCESS).trimmed_name(), b"");
        assert_eq!(user(b" a b ", USER_PROCESS).trimmed_name(), b" a b");
    }

    #[test]
    fn user_process() {
        assert!(user(b"a", USER_PROCESS).is_user_process());
        assert!(!user(b"", USER_PROCESS).is_user_process());
        assert!(!user(b"a", LOGIN_PROCESS).is_user_process());
        assert!(desirable(&user(b"a", USER_PROCESS), USER_PROCESS_ONLY));
        assert!(!desirable(&user(b"a", DEAD_PROCESS), USER_PROCESS_ONLY));
        assert!(desirable(&user(b"a", DEAD_PROCESS), CHECK_PIDS));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn read_records() {
        use std::mem::{offset_of, size_of};

        let size = size_of::<libc::utmpx>();
        let mut data = vec![0u8; size * 2 + 10];
        let put =
            |data: &mut [u8], off: usize, s: &[u8]| data[off..off + s.len()].copy_from_slice(s);
        data[..2].copy_from_slice(&USER_PROCESS.to_ne_bytes());
        put(&mut data, offset_of!(libc::utmpx, ut_user), b"alice");
        put(&mut data, offset_of!(libc::utmpx, ut_line), &[b'L'; 32]);
        put(&mut data, offset_of!(libc::utmpx, ut_host), b"h:0");
        let dir = std::env::temp_dir().join(format!("who-utmp-test-{}", std::process::id()));
        std::fs::write(&dir, &data).unwrap();
        let mut buf = Vec::new();
        let entries = read_utmp(dir.as_os_str(), &mut buf, 0);
        assert_eq!(entries.len(), 2);
        assert_eq!(&*entries[0].user, b"alice");
        assert_eq!(&*entries[0].line, &[b'L'; 32]);
        assert_eq!(&*entries[0].host, b"h:0");
        assert!(entries[0].is_user_process());
        assert_eq!(entries[1].ut_type, 0);
        let mut buf = Vec::new();
        assert_eq!(
            read_utmp(dir.as_os_str(), &mut buf, USER_PROCESS_ONLY).len(),
            1
        );
        std::fs::remove_file(&dir).unwrap();
        let mut buf = Vec::new();
        assert!(read_utmp(dir.as_os_str(), &mut buf, 0).is_empty());
    }
}
