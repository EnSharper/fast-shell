//! Windows のシステムの呼び出し (合理的な近似)。
//!
//! - ディレクトリは `std::fs::read_dir` で読み、項目の情報は `std::fs::metadata`・
//!   `symlink_metadata` で取る。モードは gnulib の Windows 用の `stat` と同じ規則で属性から作る
//!   (読み取り専用なら書き込みの権限を落とす。`.exe` 等は実行可能。リパースポイントは
//!   シンボリックリンク)。i ノード番号は 0 (`-i` は `?`)、リンク数は 1、所有者・グループの ID は 0
//!   (名前は見つからない扱いで番号を表示する)。ブロック数はサイズを 512 バイト単位に切り上げた値。
//!   状態の変更時刻 (`-c`) は更新時刻、生成時刻は作成日時。
//! - `-R` の循環の検出に使うディレクトリの (デバイス番号, i ノード番号) は
//!   `GetFileInformationByHandle` のボリュームのシリアル番号とファイルインデックス。
//! - ACL・セキュリティコンテキストは扱わない。名前の比較はバイト順 (`strcoll` を使わない)。
//! - `fnmatch` は自前の実装 (`*`・`?`・`[...]`・`\`・`FNM_PERIOD`。バイト単位)。

use std::ffi::OsStr;
use std::fs::OpenOptions;
use std::io::{self, IsTerminal};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;

use fsh_common::filemode::{S_IFDIR, S_IFLNK, S_IFREG};
use fsh_common::osstr;
use windows_sys::Win32::Storage::FileSystem::{
    GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_READONLY,
    FILE_FLAG_BACKUP_SEMANTICS,
};
use windows_sys::Win32::System::Console::{GetConsoleScreenBufferInfo, CONSOLE_SCREEN_BUFFER_INFO};

use crate::{FileKind, Stat, TimeType, Ts};

/// 1601-01-01 から 1970-01-01 までの 100 ナノ秒単位の数。
const EPOCH_DIFF: i64 = 116_444_736_000_000_000;

fn ticks_to_ts(ticks: u64) -> Ts {
    let t = ticks as i64 - EPOCH_DIFF;
    Ts {
        sec: t.div_euclid(10_000_000),
        nsec: (t.rem_euclid(10_000_000) * 100) as i32,
    }
}

fn path_of(dir: Option<&Dir>, name: &[u8]) -> PathBuf {
    let name = PathBuf::from(osstr::from_bytes(name));
    match dir {
        Some(d) if !name.is_absolute() => d.path.join(name),
        _ => name,
    }
}

/// 開いたディレクトリ。
pub struct Dir {
    path: PathBuf,
    iter: std::fs::ReadDir,
    /// `.`・`..` をまだ返していないか (`read_dir` は返さないため補う)。
    dots: u8,
    name: Vec<u8>,
}

/// ディレクトリの 1 項目。
pub struct Entry<'a> {
    pub name: &'a [u8],
    pub kind: FileKind,
}

impl Dir {
    pub fn open(name: &[u8]) -> io::Result<Dir> {
        let path = PathBuf::from(osstr::from_bytes(name));
        let iter = std::fs::read_dir(&path)?;
        Ok(Dir {
            path,
            iter,
            dots: 0,
            name: Vec::new(),
        })
    }

    pub fn read(&mut self) -> Option<io::Result<Entry<'_>>> {
        if self.dots < 2 {
            self.dots += 1;
            self.name.clear();
            self.name
                .extend(std::iter::repeat_n(b'.', usize::from(self.dots)));
            return Some(Ok(Entry {
                name: &self.name,
                kind: FileKind::Directory,
            }));
        }
        let ent = match self.iter.next()? {
            Ok(e) => e,
            Err(e) => return Some(Err(e)),
        };
        self.name = osstr::to_bytes(&ent.file_name()).into_owned();
        let kind = match ent.file_type() {
            Ok(t) if t.is_symlink() => FileKind::SymbolicLink,
            Ok(t) if t.is_dir() => FileKind::Directory,
            Ok(t) if t.is_file() => FileKind::Normal,
            _ => FileKind::Unknown,
        };
        Some(Ok(Entry {
            name: &self.name,
            kind,
        }))
    }

    /// ディレクトリ自身の (ボリュームのシリアル番号, ファイルインデックス)。
    pub fn dev_ino(&self) -> io::Result<(u64, u64)> {
        let file = OpenOptions::new()
            .access_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(&self.path)?;
        // SAFETY: 構造体は整数だけなので 0 で埋めた値は有効。
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: ハンドルは開いているファイル、info は書き込める構造体。
        if unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((
            u64::from(info.dwVolumeSerialNumber),
            (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        ))
    }

    pub fn close(self) -> io::Result<()> {
        Ok(())
    }
}

fn is_exec_name(name: &OsStr) -> bool {
    let s = name.to_string_lossy().to_ascii_lowercase();
    [".bat", ".cmd", ".com", ".exe"]
        .iter()
        .any(|e| s.ends_with(e))
}

/// `dir` からの相対の `name` の情報を取る。
pub fn stat_at(dir: Option<&Dir>, name: &[u8], follow: bool, time: TimeType) -> io::Result<Stat> {
    let path = path_of(dir, name);
    let m = if follow {
        std::fs::metadata(&path)?
    } else {
        std::fs::symlink_metadata(&path)?
    };
    let attr = m.file_attributes();
    let ro = attr & FILE_ATTRIBUTE_READONLY != 0;
    let mode = if m.file_type().is_symlink() {
        S_IFLNK | 0o777
    } else if m.is_dir() {
        S_IFDIR | 0o555 | if ro { 0 } else { 0o222 }
    } else {
        let mut mode = S_IFREG | 0o444 | if ro { 0 } else { 0o222 };
        if is_exec_name(path.as_os_str()) {
            mode |= 0o111;
        }
        mode
    };
    let size = m.file_size();
    let when = match time {
        TimeType::Mtime | TimeType::Ctime => Some(ticks_to_ts(m.last_write_time())),
        TimeType::Atime => Some(ticks_to_ts(m.last_access_time())),
        TimeType::Btime => Some(ticks_to_ts(m.creation_time())),
    };
    Ok(Stat {
        dev: 0,
        ino: 0,
        mode,
        nlink: 1,
        uid: 0,
        gid: 0,
        rdev: 0,
        size: size as i64,
        blocks: size.div_ceil(512),
        when,
    })
}

pub fn read_link_at(dir: Option<&Dir>, name: &[u8]) -> io::Result<Vec<u8>> {
    let t = std::fs::read_link(path_of(dir, name))?;
    Ok(osstr::to_bytes(t.as_os_str()).into_owned())
}

pub fn errno_unsupported(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::Unsupported
}

/// セキュリティコンテキストは扱わない (GNU の SELinux の代替と同じく「対応しない」)。
pub fn getfilecon(_name: &[u8], _deref: bool) -> io::Result<Vec<u8>> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

pub fn is_enodata(_e: &io::Error) -> bool {
    false
}

pub fn list_xattr(_name: &[u8], _follow: bool) -> io::Result<Vec<u8>> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

pub fn xattr_listed(_list: &[u8], _attr: &[u8]) -> bool {
    false
}

pub fn enodata() -> io::Error {
    io::Error::from(io::ErrorKind::Unsupported)
}

/// gnulib の `file_has_acl` の結果。
pub struct Acl {
    pub n: i8,
    pub errno: Option<io::Error>,
}

pub fn acl_from_list(_list: &[u8], _name: &[u8], _is_dir: bool) -> Acl {
    Acl { n: 0, errno: None }
}

/// SELinux に対応しない。
pub fn selinux_enabled() -> bool {
    false
}

/// ACL は扱わない。
pub fn file_has_acl(_name: &[u8], _is_dir: bool) -> Acl {
    Acl { n: 0, errno: None }
}

pub fn user_name(_uid: u32) -> Option<Vec<u8>> {
    None
}

pub fn group_name(_gid: u32) -> Option<Vec<u8>> {
    None
}

pub fn major(_dev: u64) -> u64 {
    0
}

pub fn minor(dev: u64) -> u64 {
    dev
}

/// コンソールの幅。
pub fn terminal_width() -> Option<u64> {
    let out = fsh_common::stdout_file().ok()?;
    // SAFETY: 構造体は整数だけなので 0 で埋めた値は有効。
    let mut info: CONSOLE_SCREEN_BUFFER_INFO = unsafe { std::mem::zeroed() };
    // SAFETY: ハンドルは開いている標準出力の複製、info は書き込める構造体。
    if unsafe { GetConsoleScreenBufferInfo(out.as_raw_handle() as _, &mut info) } == 0 {
        return None;
    }
    let w = i32::from(info.srWindow.Right) - i32::from(info.srWindow.Left) + 1;
    (w > 0).then_some(w as u64)
}

pub fn stdout_isatty() -> bool {
    fsh_common::stdout_file().is_ok_and(|f| f.is_terminal())
}

pub fn hostname() -> Vec<u8> {
    std::env::var_os("COMPUTERNAME")
        .map(|v| osstr::to_bytes(&v).into_owned())
        .unwrap_or_default()
}

/// ロケールの状態。
pub struct Locale {
    pub utf8: bool,
    pub use_strcoll: bool,
    pub time_hard: bool,
}

/// 環境変数からロケールを判断する (Windows には `setlocale` の名前が無いため)。
pub fn init_locale() -> Locale {
    let get = |n: &str| std::env::var_os(n).filter(|v| !v.is_empty());
    let time = get("LC_ALL")
        .or_else(|| get("LC_TIME"))
        .or_else(|| get("LANG"));
    Locale {
        utf8: fsh_common::locale::ctype_is_utf8(),
        use_strcoll: false,
        time_hard: time.is_some_and(|t| t != "C" && t != "POSIX"),
    }
}

pub fn strcoll(a: &[u8], b: &[u8]) -> Result<std::cmp::Ordering, io::Error> {
    Ok(a.cmp(b))
}

pub fn is_eoverflow(_e: &io::Error) -> bool {
    false
}

pub fn is_enoent_or_eloop(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound
}

/// 絶対パス (たどれなければ今のディレクトリからの絶対パス)。区切りは `/` にする。
pub fn canonicalize(name: &[u8]) -> Option<Vec<u8>> {
    let p = PathBuf::from(osstr::from_bytes(name));
    let abs = std::fs::canonicalize(&p)
        .or_else(|_| std::path::absolute(&p))
        .ok()?;
    let mut s = osstr::to_bytes(abs.as_os_str()).into_owned();
    if let Some(rest) = s.strip_prefix(b"\\\\?\\") {
        s = rest.to_vec();
    }
    for c in &mut s {
        if *c == b'\\' {
            *c = b'/';
        }
    }
    Some(s)
}

/// `fnmatch (pattern, name, period ? FNM_PERIOD : 0) == 0` (バイト単位)。
pub fn fnmatch(pattern: &[u8], name: &[u8], period: bool) -> bool {
    if period && name.first() == Some(&b'.') {
        return match pattern {
            [b'.', rest @ ..] => glob(rest, &name[1..]),
            [b'\\', b'.', rest @ ..] => glob(rest, &name[1..]),
            _ => false,
        };
    }
    glob(pattern, name)
}

/// パターン全体と名前全体を照合する。`*` の後戻りは最後の `*` だけで行う (時間は
/// パターンの長さ × 名前の長さ程度)。
fn glob(p: &[u8], s: &[u8]) -> bool {
    let (mut pi, mut si) = (0, 0);
    // 最後の `*` の次の位置と、その `*` が一致させた名前の終わり
    let mut star: Option<(usize, usize)> = None;
    loop {
        if pi < p.len() {
            if p[pi] == b'*' {
                pi += 1;
                star = Some((pi, si));
                continue;
            }
            if si < s.len() {
                if let Some(next) = match_one(p, pi, s[si]) {
                    pi = next;
                    si += 1;
                    continue;
                }
            }
        } else if si == s.len() {
            return true;
        }
        match star {
            Some((sp, ss)) if ss < s.len() => {
                pi = sp;
                si = ss + 1;
                star = Some((sp, ss + 1));
            }
            _ => return false,
        }
    }
}

/// `p[pi..]` の先頭の 1 要素 (`?`・括弧式・`\x`・文字) が `c` に一致すれば、次の要素の位置。
fn match_one(p: &[u8], pi: usize, c: u8) -> Option<usize> {
    match p[pi] {
        b'?' => Some(pi + 1),
        b'[' => match bracket(&p[pi + 1..], Some(c)) {
            Some((true, n)) => Some(pi + 1 + n),
            Some((false, _)) => None,
            None => (c == b'[').then_some(pi + 1),
        },
        b'\\' if pi + 1 < p.len() => (p[pi + 1] == c).then_some(pi + 2),
        x => (x == c).then_some(pi + 1),
    }
}

/// `[` の後ろの括弧式を `c` と照合し、(一致したか, `]` までのバイト数) を返す。閉じていなければ
/// `None`。
fn bracket(p: &[u8], c: Option<u8>) -> Option<(bool, usize)> {
    let c = c.unwrap_or(0);
    let mut i = 0;
    let negate = matches!(p.first(), Some(b'!' | b'^'));
    if negate {
        i += 1;
    }
    let mut matched = false;
    let mut first = true;
    loop {
        let ch = *p.get(i)?;
        if ch == b']' && !first {
            return Some((matched != negate, i + 1));
        }
        first = false;
        if ch == b'[' && p.get(i + 1) == Some(&b':') {
            let end = p[i + 2..].windows(2).position(|w| w == b":]")? + i + 2;
            let class = &p[i + 2..end];
            let hit = match class {
                b"alpha" => c.is_ascii_alphabetic(),
                b"digit" => c.is_ascii_digit(),
                b"alnum" => c.is_ascii_alphanumeric(),
                b"upper" => c.is_ascii_uppercase(),
                b"lower" => c.is_ascii_lowercase(),
                b"space" => c.is_ascii_whitespace() || c == 0x0b,
                b"punct" => c.is_ascii_punctuation(),
                b"xdigit" => c.is_ascii_hexdigit(),
                b"print" => (0x20..0x7f).contains(&c),
                b"graph" => (0x21..0x7f).contains(&c),
                b"cntrl" => c < 0x20 || c == 0x7f,
                b"blank" => c == b' ' || c == b'\t',
                _ => false,
            };
            matched |= hit;
            i = end + 2;
            continue;
        }
        let lo = if ch == b'\\' {
            i += 1;
            *p.get(i)?
        } else {
            ch
        };
        i += 1;
        if p.get(i) == Some(&b'-') && p.get(i + 1).is_some_and(|&n| n != b']') {
            let mut hi = p[i + 1];
            i += 2;
            if hi == b'\\' {
                hi = *p.get(i)?;
                i += 1;
            }
            matched |= lo <= c && c <= hi;
        } else {
            matched |= lo == c;
        }
    }
}

/// `t` を地方時に変換して `tm` に書く。変換できなければ偽。
pub fn localtime_into(t: i64, tm: &mut fsh_common::datetime::tm::Tm) -> bool {
    match fsh_common::datetime::localtime_os(t) {
        Some(x) => {
            *tm = x;
            true
        }
        None => false,
    }
}

/// ロケールの月の略称は取らない (`%b` は C ロケールの名前)。
pub fn abmon() -> Option<[Vec<u8>; 12]> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globbing() {
        assert!(fnmatch(b"*.txt", b"a.txt", true));
        assert!(!fnmatch(b"*.txt", b".a.txt", true));
        assert!(fnmatch(b".*~", b".a~", true));
        assert!(fnmatch(b"[a-c]?", b"bx", false));
        assert!(!fnmatch(b"[!a-c]?", b"bx", false));
        assert!(fnmatch(b"con[0-9]*x[0-9]*", b"con80x25", false));
        assert!(fnmatch(b"\\*", b"*", false));
        assert!(fnmatch(b"a*b*c", b"axxbyyc", false));
        assert!(!fnmatch(b"a*b*c", b"axxbyy", false));
        assert!(fnmatch(b"*", b"", false));
        let long = vec![b'a'; 200];
        let mut pat = b"*a".repeat(30);
        pat.push(b'b');
        assert!(!fnmatch(&pat, &long, false));
    }
}
