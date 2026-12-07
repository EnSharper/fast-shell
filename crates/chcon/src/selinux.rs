//! SELinux のセキュリティコンテキストの処理 (libselinux 3.5 の代わり)。
//!
//! GNU coreutils 9.4 の chcon・runcon が使う libselinux の関数を、libselinux を使わずに同じ手順で
//! 行う (runcon はこのモジュールを `chcon::selinux` として使う)。
//!
//! | libselinux | ここ |
//! |---|---|
//! | `is_selinux_enabled` | [`is_enabled`] |
//! | `getfilecon`・`lgetfilecon` (と gnulib の `getfileconat`・`lgetfileconat`) | [`getfilecon`]・`getfilecon_at` (Unix) |
//! | `setfilecon`・`lsetfilecon` (と gnulib の `setfileconat`・`lsetfileconat`) | `setfilecon_at` (Unix) |
//! | `security_check_context` | [`check_context`] |
//! | `getcon`・`setexeccon` | [`getcon`]・[`setexeccon`] |
//! | `security_compute_create (..., string_to_security_class ("process"), ...)` | [`compute_process_context`] |
//! | `context_new`・`context_*_set`・`context_str` | [`Context`] |
//!
//! # Linux
//!
//! - 有効かどうかは libselinux の初期化と同じく判定する: `/sys/fs/selinux`、`/selinux` の順に
//!   selinuxfs (`statfs` の `f_type` が `SELINUX_MAGIC`) を探し (どちらでもなければ
//!   `/proc/filesystems` に selinuxfs があるときだけ `/proc/mounts` から探す)、最初に見つかった
//!   selinuxfs が読み書きできて (`ST_RDONLY` でない)、`/etc/selinux/config` があれば有効。
//! - ファイルのコンテキストは拡張属性 `security.selinux` (SELinux が無効でも読み書きする。
//!   GNU と同じ)。空の値は `ENOTSUP` にする。書き込みが `ENOTSUP` で失敗しても、今の値が同じなら
//!   成功とする (`setfilecon_raw`)。
//! - プロセスのコンテキストは `/proc/thread-self/attr/{current,exec}` (無ければ
//!   `/proc/self/task/TID/attr/...`)。
//! - mcstrans (`/var/run/setrans/.setrans-unix` のソケットがあるとき) による表示用の形と内部の形の
//!   変換も libselinux と同じ手順で行う (失敗したら変換しない)。
//! - ディレクトリの記述子からの相対名 (`*at`) は gnulib の `at-func.c` と同じく
//!   `/proc/self/fd/N/NAME` で行い、`ENOENT` などで失敗したら作業ディレクトリを一時的に移して行う。
//!
//! # Linux 以外
//!
//! GNU を libselinux 無しでビルドした場合 (gnulib の代わりの関数) と同じく、SELinux は無効で、
//! コンテキストの取得・設定は `ENOTSUP` (`Operation not supported`) で失敗する。

use std::io;

/// `EINVAL` (`Invalid argument`)。
pub fn einval() -> io::Error {
    #[cfg(unix)]
    {
        io::Error::from_raw_os_error(libc::EINVAL)
    }
    #[cfg(not(unix))]
    {
        io::Error::new(io::ErrorKind::InvalidInput, "Invalid argument")
    }
}

/// `ENOTSUP` (`Operation not supported`)。
pub fn not_supported() -> io::Error {
    #[cfg(unix)]
    {
        io::Error::from_raw_os_error(libc::ENOTSUP)
    }
    #[cfg(not(unix))]
    {
        io::Error::new(io::ErrorKind::Unsupported, "Operation not supported")
    }
}

/// 作業ディレクトリを保存・復帰できず、処理を続けられないエラー (gnulib の `openat_save_fail`・
/// `openat_restore_fail`。GNU はメッセージを表示して終了する)。
///
/// 記述子からの相対名の処理 (`getfilecon_at`・`setfilecon_at`) が、この値を中に持つ
/// [`io::Error`] を返す。呼び出し側は [`CwdError::find`] で見分け、溜めた出力を書き出してから
/// [`CwdError`] の表示 (`unable to record current working directory: 理由` 等) をして終了する。
#[derive(Debug)]
pub struct CwdError {
    msg: &'static str,
    source: io::Error,
}

impl CwdError {
    #[cfg_attr(
        not(target_os = "linux"),
        expect(dead_code, reason = "作業ディレクトリを移すのは Linux だけ")
    )]
    fn error(msg: &'static str, source: io::Error) -> io::Error {
        let kind = source.kind();
        io::Error::new(kind, CwdError { msg, source })
    }

    /// `e` が [`CwdError`] なら、それを返す。
    #[must_use]
    pub fn find(e: &io::Error) -> Option<&CwdError> {
        e.get_ref()?.downcast_ref::<CwdError>()
    }
}

impl std::fmt::Display for CwdError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: {}",
            self.msg,
            fsh_common::io_error_message(&self.source)
        )
    }
}

impl std::error::Error for CwdError {}

/// コンテキストが付いていないことを表すエラー (`ENODATA`) か。
pub fn is_enodata(e: &io::Error) -> bool {
    #[cfg(target_os = "linux")]
    {
        e.raw_os_error() == Some(libc::ENODATA)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = e;
        false
    }
}

const COMP_USER: usize = 0;
const COMP_ROLE: usize = 1;
const COMP_TYPE: usize = 2;
const COMP_RANGE: usize = 3;

/// セキュリティコンテキスト `USER:ROLE:TYPE[:RANGE]` の各部分 (libselinux の `context_t`)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Context {
    components: [Option<Vec<u8>>; 4],
}

impl Context {
    /// コンテキストの文字列を分ける (libselinux の `context_new`)。
    ///
    /// `:` が 2〜5 個で、改行・タブ・復帰を含まず、空白は範囲 (4 つ目) にだけ含むこと。
    /// 最初の 3 つは `:` で区切り、残りをすべて範囲とする。
    ///
    /// # Errors
    ///
    /// 形が正しくなければ `EINVAL`。
    pub fn new(s: &[u8]) -> io::Result<Context> {
        let mut count = 0;
        for &b in s {
            match b {
                b':' => count += 1,
                b'\n' | b'\t' | b'\r' => return Err(einval()),
                b' ' if count < 3 => return Err(einval()),
                _ => {}
            }
        }
        if !(2..=5).contains(&count) {
            return Err(einval());
        }
        let mut components: [Option<Vec<u8>>; 4] = Default::default();
        let mut tok = 0;
        let mut i = 0;
        while tok < s.len() {
            let end = if i < 3 {
                s[tok..]
                    .iter()
                    .position(|&b| b == b':')
                    .map_or(s.len(), |p| tok + p)
            } else {
                // 範囲は 1 つの部分
                s.len()
            };
            components[i] = Some(s[tok..end].to_vec());
            tok = if end < s.len() { end + 1 } else { end };
            i += 1;
        }
        Ok(Context { components })
    }

    /// 1 つの部分を変える (libselinux の `set_comp`)。範囲以外は `:` と空白を含められない。
    fn set(&mut self, idx: usize, value: &[u8]) -> io::Result<()> {
        let bad = value.iter().any(|&b| {
            matches!(b, b'\t' | b'\n' | b'\r') || (matches!(b, b':' | b' ') && idx != COMP_RANGE)
        });
        if bad {
            return Err(einval());
        }
        self.components[idx] = Some(value.to_vec());
        Ok(())
    }

    /// ユーザーを変える (`context_user_set`)。
    ///
    /// # Errors
    ///
    /// 使えない文字を含めば `EINVAL`。
    pub fn set_user(&mut self, value: &[u8]) -> io::Result<()> {
        self.set(COMP_USER, value)
    }

    /// ロールを変える (`context_role_set`)。
    ///
    /// # Errors
    ///
    /// 使えない文字を含めば `EINVAL`。
    pub fn set_role(&mut self, value: &[u8]) -> io::Result<()> {
        self.set(COMP_ROLE, value)
    }

    /// タイプを変える (`context_type_set`)。
    ///
    /// # Errors
    ///
    /// 使えない文字を含めば `EINVAL`。
    pub fn set_type(&mut self, value: &[u8]) -> io::Result<()> {
        self.set(COMP_TYPE, value)
    }

    /// 範囲を変える (`context_range_set`)。
    ///
    /// # Errors
    ///
    /// 改行・タブ・復帰を含めば `EINVAL`。
    pub fn set_range(&mut self, value: &[u8]) -> io::Result<()> {
        self.set(COMP_RANGE, value)
    }

    /// 文字列に戻す (`context_str`)。無い部分 (`a:b:` の型など) は `:` ごと省く。
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut s = self.components[0].clone().unwrap_or_default();
        for c in self.components[1..].iter().flatten() {
            s.push(b':');
            s.extend_from_slice(c);
        }
        s
    }
}

/// [`Context`] の部分を変える関数 (`Context::set_user` 等)。
pub type Setter = fn(&mut Context, &[u8]) -> io::Result<()>;

#[cfg(target_os = "linux")]
pub use linux::{
    check_context, compute_process_context, getcon, getfilecon, getfilecon_at, is_enabled,
    setexeccon, setfilecon_at,
};

#[cfg(not(target_os = "linux"))]
pub use stub::{
    check_context, compute_process_context, getcon, getfilecon, is_enabled, setexeccon,
};
#[cfg(all(unix, not(target_os = "linux")))]
pub use stub::{getfilecon_at, setfilecon_at};

#[cfg(target_os = "linux")]
mod linux {
    use std::ffi::{CStr, CString, OsStr};
    use std::fs::{File, OpenOptions};
    use std::io::{self, Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::sync::OnceLock;

    use super::CwdError;

    /// 拡張属性の名前 (`XATTR_NAME_SELINUX`)。
    const XATTR_NAME: &CStr = c"security.selinux";
    /// selinuxfs の `f_type` (`SELINUX_MAGIC`)。
    const SELINUX_MAGIC: u64 = 0xf97c_ff8c;
    /// mcstrans のソケット (`SETRANS_UNIX_SOCKET`)。
    const SETRANS_SOCKET: &str = "/var/run/setrans/.setrans-unix";
    /// `getxattr` の最初のバッファの大きさ (`INITCONTEXTLEN`)。
    const INITCONTEXTLEN: usize = 255;
    /// mcstrans の要求の種類。
    const RAW_TO_TRANS_CONTEXT: u32 = 2;
    const TRANS_TO_RAW_CONTEXT: u32 = 3;
    /// mcstrans の応答の上限 (`MAX_DATA_BUF`)。
    const MAX_DATA_BUF: u32 = 8192;

    fn last_error() -> io::Error {
        io::Error::last_os_error()
    }

    fn errno_of(e: &io::Error) -> i32 {
        e.raw_os_error().unwrap_or(0)
    }

    fn cstring(bytes: &[u8]) -> io::Result<CString> {
        CString::new(bytes).map_err(|_| super::einval())
    }

    /// ページの大きさ (`selinux_page_size`)。
    fn page_size() -> usize {
        // SAFETY: 引数は定数だけで、メモリを扱わない。
        let n = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        usize::try_from(n).ok().filter(|&n| n > 1).unwrap_or(4096)
    }

    /// `path` が selinuxfs なら、読み書きできるか (libselinux の `verify_selinuxmnt`)。
    fn verify_selinuxmnt(path: &CStr) -> Option<bool> {
        // SAFETY: statfs は C の構造体で、すべて 0 のビット列は有効な値。
        let mut st: libc::statfs = unsafe { std::mem::zeroed() };
        let rc = loop {
            // SAFETY: path は NUL で終わる文字列で、st は有効な書き込み先。
            let rc = unsafe { libc::statfs(path.as_ptr(), &mut st) };
            if rc < 0 && errno_of(&last_error()) == libc::EINTR {
                continue;
            }
            break rc;
        };
        // f_type の型はアーキテクチャによって違う (i686 では負の i32 になる)
        if rc != 0 || st.f_type as u64 & 0xffff_ffff != SELINUX_MAGIC {
            return None;
        }
        // SAFETY: statvfs は C の構造体で、すべて 0 のビット列は有効な値。
        let mut vfs: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: path は NUL で終わる文字列で、vfs は有効な書き込み先。
        if unsafe { libc::statvfs(path.as_ptr(), &mut vfs) } != 0 {
            return None;
        }
        Some(vfs.f_flag & libc::ST_RDONLY == 0)
    }

    /// selinuxfs の場所 (libselinux の `selinux_mnt`)。読み取り専用なら `None`。
    fn selinux_mnt() -> Option<&'static CStr> {
        static MNT: OnceLock<Option<CString>> = OnceLock::new();
        MNT.get_or_init(find_selinux_mnt).as_deref()
    }

    /// libselinux の `init_selinuxmnt`。
    fn find_selinux_mnt() -> Option<CString> {
        for path in [c"/sys/fs/selinux", c"/selinux"] {
            if let Some(rw) = verify_selinuxmnt(path) {
                return rw.then(|| path.to_owned());
            }
        }
        // `/proc/filesystems` を読めなければ、あるものとして探す (`selinuxfs_exists`)
        let exists = std::fs::read("/proc/filesystems").map_or(true, |data| {
            data.split(|&b| b == b'\n')
                .any(|line| line.windows(9).any(|w| w == b"selinuxfs"))
        });
        if !exists {
            return None;
        }
        let mounts = std::fs::read("/proc/mounts").ok()?;
        for line in mounts.split_inclusive(|&b| b == b'\n') {
            let first = line.iter().position(|&b| b == b' ')?;
            let rest = &line[first + 1..];
            let second = rest.iter().position(|&b| b == b' ')?;
            if rest[second + 1..].starts_with(b"selinuxfs ") {
                let path = CString::new(&rest[..second]).ok()?;
                return verify_selinuxmnt(&path).unwrap_or(false).then_some(path);
            }
        }
        None
    }

    /// SELinux が有効か (libselinux の `is_selinux_enabled`)。
    pub fn is_enabled() -> bool {
        static ENABLED: OnceLock<bool> = OnceLock::new();
        *ENABLED.get_or_init(|| {
            if selinux_mnt().is_none() {
                return false;
            }
            // SAFETY: 引数は NUL で終わる文字列。
            let rc = unsafe { libc::access(c"/etc/selinux/config".as_ptr(), libc::F_OK) };
            rc == 0
        })
    }

    // ---- mcstrans -------------------------------------------------------------------------

    /// mcstrans が動いているか (ソケットがあるか。libselinux の `has_setrans`)。
    fn has_setrans() -> bool {
        static HAS: OnceLock<bool> = OnceLock::new();
        *HAS.get_or_init(|| std::fs::metadata(SETRANS_SOCKET).is_ok())
    }

    /// 読み込みを 1 回行う (`EINTR` ならやり直す)。
    fn read_once(r: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            match r.read(buf) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                r => return r,
            }
        }
    }

    /// mcstrans に変換を頼む (libselinux の `raw_to_trans_context`・`trans_to_raw_context`)。
    /// 失敗したら `None`。
    fn setrans_request(function: u32, data: &[u8]) -> Option<Vec<u8>> {
        let mut stream = std::os::unix::net::UnixStream::connect(SETRANS_SOCKET).ok()?;
        let size1 = u32::try_from(data.len() + 1).ok()?;
        let mut msg = Vec::with_capacity(12 + data.len() + 2);
        msg.extend_from_slice(&function.to_ne_bytes());
        msg.extend_from_slice(&size1.to_ne_bytes());
        msg.extend_from_slice(&1u32.to_ne_bytes());
        msg.extend_from_slice(data);
        msg.push(0);
        // 2 つ目の値は空の文字列
        msg.push(0);
        let sent = loop {
            // SAFETY: msg は msg.len() バイト読める。MSG_NOSIGNAL で SIGPIPE を起こさない。
            let n = unsafe {
                libc::send(
                    stream.as_raw_fd(),
                    msg.as_ptr().cast(),
                    msg.len(),
                    libc::MSG_NOSIGNAL,
                )
            };
            if n < 0 && errno_of(&last_error()) == libc::EINTR {
                continue;
            }
            break n;
        };
        if usize::try_from(sent).ok()? != msg.len() {
            return None;
        }
        let mut hdr = [0u8; 12];
        if read_once(&mut stream, &mut hdr).ok()? != hdr.len() {
            return None;
        }
        let word = |i: usize| u32::from_ne_bytes([hdr[i], hdr[i + 1], hdr[i + 2], hdr[i + 3]]);
        let (func, size, ret_val) = (word(0), word(4), word(8));
        if func != function || size == 0 || size > MAX_DATA_BUF {
            return None;
        }
        let mut out = vec![0u8; size as usize];
        let n = read_once(&mut stream, &mut out).ok()?;
        if n != out.len() || out[out.len() - 1] != 0 || ret_val != 0 {
            return None;
        }
        truncate_at_nul(&mut out);
        Some(out)
    }

    /// 内部の形を表示用の形にする (`selinux_raw_to_trans_context`)。
    fn raw_to_trans(raw: Vec<u8>) -> Vec<u8> {
        if !has_setrans() {
            return raw;
        }
        setrans_request(RAW_TO_TRANS_CONTEXT, &raw).unwrap_or(raw)
    }

    /// 表示用の形を内部の形にする (`selinux_trans_to_raw_context`)。
    fn trans_to_raw(trans: &[u8]) -> Vec<u8> {
        if !has_setrans() {
            return trans.to_vec();
        }
        setrans_request(TRANS_TO_RAW_CONTEXT, trans).unwrap_or_else(|| trans.to_vec())
    }

    /// C の文字列として最初の NUL の手前までにする (`strdup`)。
    fn truncate_at_nul(buf: &mut Vec<u8>) {
        if let Some(end) = buf.iter().position(|&b| b == 0) {
            buf.truncate(end);
        }
    }

    // ---- ファイルのコンテキスト ----------------------------------------------------------

    /// `getxattr`・`lgetxattr` (`buf` が空なら大きさを調べる)。
    fn get_xattr(path: &CStr, follow: bool, buf: &mut [u8]) -> isize {
        let (p, n) = (buf.as_mut_ptr().cast(), buf.len());
        // SAFETY: path・XATTR_NAME は NUL で終わる文字列で、buf は n バイト書き込める。
        unsafe {
            if follow {
                libc::getxattr(path.as_ptr(), XATTR_NAME.as_ptr(), p, n)
            } else {
                libc::lgetxattr(path.as_ptr(), XATTR_NAME.as_ptr(), p, n)
            }
        }
    }

    /// `getfilecon_raw`・`lgetfilecon_raw`。
    fn getfilecon_raw(path: &CStr, follow: bool) -> io::Result<Vec<u8>> {
        let mut buf = vec![0u8; INITCONTEXTLEN + 1];
        let mut ret = get_xattr(path, follow, &mut buf[..INITCONTEXTLEN]);
        if ret < 0 && errno_of(&last_error()) == libc::ERANGE {
            let size = get_xattr(path, follow, &mut []);
            let size = usize::try_from(size).map_err(|_| last_error())?;
            buf = vec![0u8; size + 1];
            ret = get_xattr(path, follow, &mut buf[..size]);
        }
        let len = match usize::try_from(ret) {
            Err(_) => return Err(last_error()),
            // 空の値はエラーにする
            Ok(0) => return Err(super::not_supported()),
            Ok(len) => len,
        };
        buf.truncate(len);
        truncate_at_nul(&mut buf);
        Ok(buf)
    }

    /// `getfilecon`・`lgetfilecon` (表示用の形に変換する)。
    fn getfilecon_path(path: &CStr, follow: bool) -> io::Result<Vec<u8>> {
        getfilecon_raw(path, follow).map(raw_to_trans)
    }

    /// `setfilecon`・`lsetfilecon`。
    fn setfilecon_path(path: &CStr, context: &[u8], follow: bool) -> io::Result<()> {
        let mut raw = trans_to_raw(context);
        let len = raw.len() + 1;
        raw.push(0);
        // SAFETY: path・XATTR_NAME は NUL で終わる文字列で、raw は len バイト読める。
        let rc = unsafe {
            if follow {
                libc::setxattr(
                    path.as_ptr(),
                    XATTR_NAME.as_ptr(),
                    raw.as_ptr().cast(),
                    len,
                    0,
                )
            } else {
                libc::lsetxattr(
                    path.as_ptr(),
                    XATTR_NAME.as_ptr(),
                    raw.as_ptr().cast(),
                    len,
                    0,
                )
            }
        };
        if rc == 0 {
            return Ok(());
        }
        let err = last_error();
        // 書き込めないファイルシステムでも、今の値が同じなら成功とする
        if errno_of(&err) == libc::ENOTSUP {
            raw.pop();
            if getfilecon_raw(path, follow).is_ok_and(|cur| cur == raw) {
                return Ok(());
            }
        }
        Err(err)
    }

    /// `path` のコンテキスト (シンボリックリンクは辿る。`getfilecon`)。
    ///
    /// # Errors
    ///
    /// 拡張属性を読めない場合 (付いていなければ `ENODATA`)。
    pub fn getfilecon(path: &OsStr) -> io::Result<Vec<u8>> {
        getfilecon_path(&cstring(path.as_bytes())?, true)
    }

    /// gnulib の `at-func.c`: 記述子 `dirfd` からの相対名 `name` に `f` を行う。
    fn at<T>(dirfd: RawFd, name: &CStr, f: impl Fn(&CStr) -> io::Result<T>) -> io::Result<T> {
        if dirfd == libc::AT_FDCWD || name.to_bytes().first() == Some(&b'/') {
            return f(name);
        }
        if !name.to_bytes().is_empty() {
            let mut proc_name = format!("/proc/self/fd/{dirfd}/").into_bytes();
            proc_name.extend_from_slice(name.to_bytes());
            let proc_name = cstring(&proc_name)?;
            match f(&proc_name) {
                Err(e)
                    if matches!(
                        errno_of(&e),
                        libc::ENOTDIR
                            | libc::ENOENT
                            | libc::EPERM
                            | libc::EACCES
                            | libc::ENOSYS
                            | libc::EOPNOTSUPP
                    ) => {}
                r => return r,
            }
        }
        // /proc で行えなければ、作業ディレクトリを移して行う (`save_cwd`・`fchdir`・`restore_cwd`)
        let saved = save_cwd()?;
        if let SavedCwd::Fd(fd) = &saved {
            if fd.as_raw_fd() == dirfd {
                return Err(io::Error::from_raw_os_error(libc::EBADF));
            }
        }
        // SAFETY: 引数は記述子だけ。
        if unsafe { libc::fchdir(dirfd) } != 0 {
            return Err(last_error());
        }
        let result = f(name);
        restore_cwd(&saved)?;
        result
    }

    /// 保存した作業ディレクトリ (gnulib の `struct saved_cwd`)。
    enum SavedCwd {
        Fd(OwnedFd),
        Name(CString),
    }

    /// 作業ディレクトリを保存する (gnulib の `save_cwd`)。読めないディレクトリでも開けるよう
    /// `O_PATH` で開き (Linux の `fchdir` は `O_PATH` の記述子で使える)、開けなければ名前
    /// (`getcwd`) で覚える。どちらも失敗したら [`CwdError`] (GNU の `openat_save_fail`)。
    fn save_cwd() -> io::Result<SavedCwd> {
        // SAFETY: 引数は NUL で終わる文字列と定数だけ。
        let fd = unsafe {
            libc::open(
                c".".as_ptr(),
                libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        };
        if fd >= 0 {
            // SAFETY: open が返した新しい記述子で、ほかに所有者はいない。
            return Ok(SavedCwd::Fd(unsafe { OwnedFd::from_raw_fd(fd) }));
        }
        match std::env::current_dir() {
            Ok(dir) => Ok(SavedCwd::Name(cstring(dir.as_os_str().as_bytes())?)),
            Err(e) => Err(CwdError::error(
                "unable to record current working directory",
                e,
            )),
        }
    }

    /// 保存した作業ディレクトリへ戻る (gnulib の `restore_cwd`)。失敗したら [`CwdError`]
    /// (GNU の `openat_restore_fail`)。
    fn restore_cwd(saved: &SavedCwd) -> io::Result<()> {
        // SAFETY: 引数は開いている記述子か、NUL で終わる文字列。
        let rc = unsafe {
            match saved {
                SavedCwd::Fd(fd) => libc::fchdir(fd.as_raw_fd()),
                SavedCwd::Name(name) => libc::chdir(name.as_ptr()),
            }
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(CwdError::error(
                "failed to return to initial working directory",
                last_error(),
            ))
        }
    }

    /// 記述子からの相対名のコンテキスト (gnulib の `getfileconat`・`lgetfileconat`)。
    ///
    /// # Errors
    ///
    /// 拡張属性を読めない場合 (付いていなければ `ENODATA`)。
    pub fn getfilecon_at(dirfd: RawFd, name: &CStr, follow: bool) -> io::Result<Vec<u8>> {
        at(dirfd, name, |p| getfilecon_path(p, follow))
    }

    /// 記述子からの相対名のコンテキストを変える (gnulib の `setfileconat`・`lsetfileconat`)。
    ///
    /// # Errors
    ///
    /// 拡張属性を書けない場合。
    pub fn setfilecon_at(
        dirfd: RawFd,
        name: &CStr,
        context: &[u8],
        follow: bool,
    ) -> io::Result<()> {
        at(dirfd, name, |p| setfilecon_path(p, context, follow))
    }

    /// コンテキストが正しいか、selinuxfs の `context` に書いて確かめる (`security_check_context`)。
    ///
    /// # Errors
    ///
    /// selinuxfs が無い (`ENOENT`) か、カーネルが受け付けない場合。
    pub fn check_context(context: &[u8]) -> io::Result<()> {
        let mnt = selinux_mnt().ok_or_else(|| io::Error::from_raw_os_error(libc::ENOENT))?;
        let mut raw = trans_to_raw(context);
        raw.push(0);
        let mut path = mnt.to_bytes().to_vec();
        path.extend_from_slice(b"/context");
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(OsStr::from_bytes(&path))?;
        file.write(&raw).map(drop)
    }

    // ---- プロセスのコンテキスト -----------------------------------------------------------

    /// `/proc/thread-self/attr/ATTR` を開く (無ければ `/proc/self/task/TID/attr/ATTR`。
    /// libselinux の `openattr`)。
    fn open_attr(attr: &str, write: bool) -> io::Result<File> {
        let mut opts = OpenOptions::new();
        opts.read(true).write(write);
        match opts.open(format!("/proc/thread-self/attr/{attr}")) {
            Err(e) if errno_of(&e) == libc::ENOENT => {
                // SAFETY: 引数の無いシステムコール。
                let tid = unsafe { libc::syscall(libc::SYS_gettid) };
                opts.open(format!("/proc/self/task/{tid}/attr/{attr}"))
            }
            r => r,
        }
    }

    /// 自分のコンテキスト (`getcon`)。空なら `None` (libselinux は NULL を返して成功する)。
    ///
    /// # Errors
    ///
    /// `/proc` の属性を読めない場合 (SELinux などの LSM が無ければ `EINVAL`)。
    pub fn getcon() -> io::Result<Option<Vec<u8>>> {
        let mut file = open_attr("current", false)?;
        let mut buf = vec![0u8; page_size() - 1];
        let n = read_once(&mut file, &mut buf)?;
        if n == 0 {
            return Ok(None);
        }
        buf.truncate(n);
        truncate_at_nul(&mut buf);
        Ok(Some(raw_to_trans(buf)))
    }

    /// 次の `exec` で使うコンテキストを設定する (`setexeccon`)。
    ///
    /// # Errors
    ///
    /// `/proc` の属性に書けない場合。
    pub fn setexeccon(context: &[u8]) -> io::Result<()> {
        let mut raw = trans_to_raw(context);
        raw.push(0);
        let mut file = open_attr("exec", true)?;
        loop {
            match file.write(&raw) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                r => return r.map(drop),
            }
        }
    }

    /// クラスの番号 (`string_to_security_class`)。わからなければ 0。
    fn security_class(mnt: &CStr, name: &str) -> u16 {
        let mut path = mnt.to_bytes().to_vec();
        path.extend_from_slice(format!("/class/{name}/index").as_bytes());
        let Ok(mut file) = File::open(OsStr::from_bytes(&path)) else {
            return 0;
        };
        let mut buf = [0u8; 20];
        let Ok(n) = read_once(&mut file, &mut buf[..19]) else {
            return 0;
        };
        // sscanf の "%hu"
        let text = std::str::from_utf8(&buf[..n]).unwrap_or("").trim_start();
        let digits = text.bytes().take_while(u8::is_ascii_digit).count();
        text[..digits]
            .parse::<u64>()
            .map_or(0, |v| (v & 0xffff) as u16)
    }

    /// `scon` のプロセスが `tcon` のファイルを実行したときのコンテキスト
    /// (`security_compute_create (scon, tcon, string_to_security_class ("process"), ...)`)。
    ///
    /// # Errors
    ///
    /// selinuxfs が無い (`ENOENT`) か、カーネルが計算できない場合。
    pub fn compute_process_context(scon: &[u8], tcon: &[u8]) -> io::Result<Vec<u8>> {
        let mnt = selinux_mnt().ok_or_else(|| io::Error::from_raw_os_error(libc::ENOENT))?;
        let class = security_class(mnt, "process");
        let mut req = trans_to_raw(scon);
        req.push(b' ');
        req.extend_from_slice(&trans_to_raw(tcon));
        req.extend_from_slice(format!(" {class}").as_bytes());
        // libselinux と同じく、先に開いてから長さを確かめる
        let mut path = mnt.to_bytes().to_vec();
        path.extend_from_slice(b"/create");
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(OsStr::from_bytes(&path))?;
        let size = page_size();
        if req.len() >= size {
            return Err(io::Error::from_raw_os_error(libc::EOVERFLOW));
        }
        // libselinux と同じく 1 回だけ書く
        let _written = file.write(&req)?;
        let mut buf = vec![0u8; size - 1];
        let n = file.read(&mut buf)?;
        buf.truncate(n);
        truncate_at_nul(&mut buf);
        Ok(raw_to_trans(buf))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn xattr_roundtrip_in_temp_dir() {
            let dir = std::env::temp_dir().join(format!("fsh-selinux-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let file = dir.join("f");
            std::fs::write(&file, b"").unwrap();
            let name = cstring(file.as_os_str().as_bytes()).unwrap();
            match getfilecon_path(&name, true) {
                Err(e) => assert!(
                    super::super::is_enodata(&e) || errno_of(&e) == libc::ENOTSUP,
                    "{e}"
                ),
                Ok(c) => assert!(!c.is_empty()),
            }
            // 書けるのは root だけ (SELinux が無効なら値は検査されない)
            if setfilecon_path(&name, b"u:r:t:s0", true).is_ok() && !is_enabled() {
                assert_eq!(getfilecon_path(&name, true).unwrap(), b"u:r:t:s0");
                // 記述子からの相対名
                let d = File::open(&dir).unwrap();
                assert_eq!(
                    getfilecon_at(d.as_raw_fd(), c"f", false).unwrap(),
                    b"u:r:t:s0"
                );
            }
            std::fs::remove_dir_all(&dir).unwrap();
        }

        #[test]
        fn proc_attr_does_not_panic() {
            let _ = getcon();
            let _ = is_enabled();
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod stub {
    //! libselinux 無しの GNU (gnulib の `selinux/selinux.h` の代わり) と同じく、すべて `ENOTSUP`。

    use std::ffi::OsStr;
    use std::io;

    use super::not_supported;

    pub fn is_enabled() -> bool {
        false
    }

    /// # Errors
    ///
    /// 常に `ENOTSUP`。
    pub fn getfilecon(_path: &OsStr) -> io::Result<Vec<u8>> {
        Err(not_supported())
    }

    /// # Errors
    ///
    /// 常に `ENOTSUP`。
    #[cfg(unix)]
    pub fn getfilecon_at(
        _dirfd: std::os::fd::RawFd,
        _name: &std::ffi::CStr,
        _follow: bool,
    ) -> io::Result<Vec<u8>> {
        Err(not_supported())
    }

    /// # Errors
    ///
    /// 常に `ENOTSUP`。
    #[cfg(unix)]
    pub fn setfilecon_at(
        _dirfd: std::os::fd::RawFd,
        _name: &std::ffi::CStr,
        _context: &[u8],
        _follow: bool,
    ) -> io::Result<()> {
        Err(not_supported())
    }

    /// # Errors
    ///
    /// 常に `ENOTSUP`。
    pub fn check_context(_context: &[u8]) -> io::Result<()> {
        Err(not_supported())
    }

    /// # Errors
    ///
    /// 常に `ENOTSUP`。
    pub fn getcon() -> io::Result<Option<Vec<u8>>> {
        Err(not_supported())
    }

    /// # Errors
    ///
    /// 常に `ENOTSUP`。
    pub fn setexeccon(_context: &[u8]) -> io::Result<()> {
        Err(not_supported())
    }

    /// # Errors
    ///
    /// 常に `ENOTSUP`。
    pub fn compute_process_context(_scon: &[u8], _tcon: &[u8]) -> io::Result<Vec<u8>> {
        Err(not_supported())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(s: &str) -> Context {
        Context::new(s.as_bytes()).unwrap()
    }

    #[test]
    fn context_new_splits_components() {
        assert_eq!(ctx("u:r:t").to_bytes(), b"u:r:t");
        assert_eq!(ctx("u:r:t:s0").to_bytes(), b"u:r:t:s0");
        assert_eq!(ctx("u:r:t:s0-s1:c0.c3").to_bytes(), b"u:r:t:s0-s1:c0.c3");
        // 範囲には空白を含められる
        assert_eq!(ctx("u:r:t:s0 x").to_bytes(), b"u:r:t:s0 x");
        // 末尾の `:` の後ろの部分は無い
        assert_eq!(ctx("a:b:").to_bytes(), b"a:b");
        assert_eq!(ctx("::").to_bytes(), b":");
        let mut c = ctx("a:b:");
        c.set_type(b"t").unwrap();
        assert_eq!(c.to_bytes(), b"a:b:t");
    }

    #[test]
    fn context_new_rejects() {
        for s in [
            "",
            "a",
            "a:b",
            "a:b:c:d:e:f:g",
            "a b:c:d",
            "a:b:c\n",
            "a:b:\tc",
        ] {
            assert!(Context::new(s.as_bytes()).is_err(), "{s:?}");
        }
        assert!(Context::new(b"a:b:c:d:e:f").is_ok());
    }

    #[test]
    fn set_components() {
        let mut c = ctx("u:r:t:s0");
        c.set_user(b"x").unwrap();
        c.set_role(b"y").unwrap();
        c.set_range(b"s0:c1 c2").unwrap();
        assert_eq!(c.to_bytes(), b"x:y:t:s0:c1 c2");
        assert!(c.set_type(b"a:b").is_err());
        assert!(c.set_user(b"a b").is_err());
        assert!(c.set_range(b"a\tb").is_err());
        let mut c = ctx("u:r:t");
        c.set_range(b"s0").unwrap();
        assert_eq!(c.to_bytes(), b"u:r:t:s0");
        c.set_type(b"").unwrap();
        assert_eq!(c.to_bytes(), b"u:r::s0");
    }
}
