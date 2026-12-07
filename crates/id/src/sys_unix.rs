//! ユーザー・グループのデータベースとプロセスの ID (Unix)。
//!
//! GNU の `getpwnam`・`getpwuid`・`getgrgid` の代わりに、再入可能な `*_r` 版を使う
//! (結果は同じ。エラー番号は戻り値で受け取る)。

use std::ffi::{CStr, CString};
use std::io;

use crate::{Ids, Passwd};

/// `getpw*_r`・`getgr*_r` の初めのバッファの大きさ (足りなければ `ERANGE` で倍にする)。
const INITIAL_BUF: usize = 1024;

/// バッファの上限。これでも `ERANGE` なら諦めて `ERANGE` を返す (壊れたデータベースで
/// メモリを使い尽くさないため)。
const MAX_BUF: usize = 1 << 20;

/// `getpwnam_r` / `getpwuid_r` を呼ぶ。`call` は `(pwd, buf, len, result)` を受け取って戻り値を返す。
fn lookup_passwd(
    mut call: impl FnMut(*mut libc::passwd, *mut libc::c_char, usize, *mut *mut libc::passwd) -> i32,
) -> Result<Option<Passwd>, i32> {
    let mut buf = vec![0u8; INITIAL_BUF];
    loop {
        // SAFETY: passwd は C の構造体で、すべて 0 のビット列は有効な値 (ポインタは NULL)。
        let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        let rc = call(&mut pwd, buf.as_mut_ptr().cast(), buf.len(), &mut result);
        if rc == libc::ERANGE && buf.len() < MAX_BUF {
            buf.resize(buf.len() * 2, 0);
            continue;
        }
        if result.is_null() {
            return Err(rc);
        }
        // SAFETY: 成功したので pw_name は buf の中の NUL で終わる文字列を指す (buf は生きている)。
        let name = unsafe { CStr::from_ptr(pwd.pw_name) }.to_bytes().to_vec();
        return Ok(Some(Passwd {
            name,
            uid: pwd.pw_uid,
            gid: pwd.pw_gid,
        }));
    }
}

/// 見つからなければ `Err(0)` を `Ok(None)` に直す。
fn found_or_errno(r: Result<Option<Passwd>, i32>) -> Result<Option<Passwd>, i32> {
    match r {
        Err(0) => Ok(None),
        r => r,
    }
}

/// `getpwnam`。見つからなければ `Ok(None)`、検索がエラー番号を返したら `Err(errno)`。
pub fn getpwnam(name: &[u8]) -> Result<Option<Passwd>, i32> {
    let Ok(cname) = CString::new(name) else {
        return Ok(None);
    };
    found_or_errno(lookup_passwd(|pwd, buf, len, result| {
        // SAFETY: cname は NUL で終わる文字列、pwd・result は有効な書き込み先で、buf は len バイトの
        // 書き込み可能な領域 (lookup_passwd が用意する)。
        unsafe { libc::getpwnam_r(cname.as_ptr(), pwd, buf, len, result) }
    }))
}

/// `getpwuid`。見つからなければ `Ok(None)`、検索がエラー番号を返したら `Err(errno)`。
pub fn getpwuid(uid: u32) -> Result<Option<Passwd>, i32> {
    found_or_errno(lookup_passwd(|pwd, buf, len, result| {
        // SAFETY: pwd・result は有効な書き込み先で、buf は len バイトの書き込み可能な領域。
        unsafe { libc::getpwuid_r(uid, pwd, buf, len, result) }
    }))
}

/// `getgrgid` で引いたグループ名。見つからなければ (エラーでも) `None`。
pub fn group_name(gid: u32) -> Option<Vec<u8>> {
    let mut buf = vec![0u8; INITIAL_BUF];
    loop {
        // SAFETY: group は C の構造体で、すべて 0 のビット列は有効な値 (ポインタは NULL)。
        let mut grp: libc::group = unsafe { std::mem::zeroed() };
        let mut result: *mut libc::group = std::ptr::null_mut();
        // SAFETY: grp・result は有効な書き込み先で、buf は buf.len() バイトの書き込み可能な領域。
        let rc = unsafe {
            libc::getgrgid_r(
                gid,
                &mut grp,
                buf.as_mut_ptr().cast(),
                buf.len(),
                &mut result,
            )
        };
        if rc == libc::ERANGE && buf.len() < MAX_BUF {
            buf.resize(buf.len() * 2, 0);
            continue;
        }
        if result.is_null() {
            return None;
        }
        // SAFETY: 成功したので gr_name は buf の中の NUL で終わる文字列を指す (buf は生きている)。
        return Some(unsafe { CStr::from_ptr(grp.gr_name) }.to_bytes().to_vec());
    }
}

/// 実行中のプロセスの実 ID と実効 ID。
pub fn process_ids() -> Ids {
    // SAFETY: これらの関数は引数を取らず、常に成功する。
    unsafe {
        Ids {
            ruid: libc::getuid(),
            euid: libc::geteuid(),
            rgid: libc::getgid(),
            egid: libc::getegid(),
        }
    }
}

/// gnulib の `mgetgroups` の `getgrouplist` を使う部分 (ユーザーを指定した場合)。
///
/// 重複は取り除かない (gnulib と同じ)。
pub fn getgrouplist(name: &[u8], gid: u32) -> io::Result<Vec<u32>> {
    let Ok(cname) = CString::new(name) else {
        return Ok(vec![gid]);
    };
    // gnulib の N_GROUPS_INIT
    let mut max: libc::c_int = 10;
    let mut groups: Vec<libc::gid_t> = vec![0; max as usize];
    loop {
        let last = max;
        // SAFETY: cname は NUL で終わる文字列で、groups は max 要素の書き込み可能な領域。
        // macOS の getgrouplist は int の配列を取るが、gid_t (u32) と大きさは同じ。
        let ng = unsafe {
            libc::getgrouplist(
                cname.as_ptr(),
                gid as _,
                groups.as_mut_ptr().cast(),
                &mut max,
            )
        };
        // Darwin などは足りなくても max を増やさない
        if ng < 0 && last == max {
            max = max
                .checked_mul(2)
                .ok_or_else(|| io::Error::from_raw_os_error(libc::ENOMEM))?;
        }
        groups.resize(max.max(0) as usize, 0);
        if ng >= 0 {
            // 成功しても 0 を返すシステムがあるため、ng ではなく max を使う (gnulib と同じ)
            return Ok(groups);
        }
    }
}

/// `getgroups` (補助グループ。実効 GID を含むかはシステムによる)。
pub fn getgroups() -> io::Result<Vec<u32>> {
    loop {
        // SAFETY: 大きさ 0 なら書き込まずに数だけを返す。
        let n = unsafe { libc::getgroups(0, std::ptr::null_mut()) };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut groups: Vec<libc::gid_t> = vec![0; n as usize];
        // SAFETY: groups は n 要素の書き込み可能な領域。
        let m = unsafe { libc::getgroups(n, groups.as_mut_ptr()) };
        if m < 0 {
            let err = io::Error::last_os_error();
            // 2 回の呼び出しの間に増えた場合はやり直す
            if err.raw_os_error() == Some(libc::EINVAL) {
                continue;
            }
            return Err(err);
        }
        groups.truncate(m as usize);
        return Ok(groups);
    }
}

/// SELinux が有効か (libselinux 3.5 の `is_selinux_enabled` の主な判定)。
///
/// `/sys/fs/selinux` か `/selinux` が selinuxfs (`statfs` の `f_type` が `SELINUX_MAGIC`) で、
/// 読み取り専用 (`statvfs` の `ST_RDONLY`) でなく、`/etc/selinux/config` があれば有効とする。
/// libselinux がこれらで見つからないときに読む `/proc/mounts` は調べない (README の差異)。
#[cfg(target_os = "linux")]
pub fn selinux_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        /// selinuxfs の `f_type` (`SELINUX_MAGIC`)。
        const SELINUX_MAGIC: u64 = 0xf97c_ff8c;
        // 最初に見つかった selinuxfs で決める (読み取り専用でも次の候補は見ない。libselinux の
        // verify_selinuxmnt と同じ)
        let selinuxfs = [c"/sys/fs/selinux", c"/selinux"].into_iter().find(|path| {
            // SAFETY: statfs は C の構造体で、すべて 0 のビット列は有効な値。
            let mut st: libc::statfs = unsafe { std::mem::zeroed() };
            // SAFETY: path は NUL で終わる文字列で、st は有効な書き込み先。
            let rc = unsafe { libc::statfs(path.as_ptr(), &mut st) };
            // f_type の型はアーキテクチャによって違う (i686 では負の i32 になる)
            let magic = st.f_type as u64 & 0xffff_ffff;
            rc == 0 && magic == SELINUX_MAGIC
        });
        let mounted = selinuxfs.is_some_and(|path| {
            // SAFETY: statvfs は C の構造体で、すべて 0 のビット列は有効な値。
            let mut vfs: libc::statvfs = unsafe { std::mem::zeroed() };
            // SAFETY: path は NUL で終わる文字列で、vfs は有効な書き込み先。
            let rc = unsafe { libc::statvfs(path.as_ptr(), &mut vfs) };
            rc == 0 && vfs.f_flag & libc::ST_RDONLY == 0
        });
        // SAFETY: 引数は NUL で終わる文字列。
        mounted && unsafe { libc::access(c"/etc/selinux/config".as_ptr(), libc::F_OK) } == 0
    })
}

#[cfg(not(target_os = "linux"))]
pub fn selinux_enabled() -> bool {
    false
}

/// プロセスのセキュリティコンテキスト (libselinux の `getcon`)。取得できなければ `None`。
#[cfg(target_os = "linux")]
pub fn getcon() -> Option<Vec<u8>> {
    let data = std::fs::read("/proc/thread-self/attr/current")
        .or_else(|_| std::fs::read("/proc/self/attr/current"))
        .ok()?;
    // カーネルは終端の NUL を含めて返す (libselinux は strdup で NUL の手前までを取る)
    let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
    let ctx = &data[..end];
    (!ctx.is_empty()).then(|| ctx.to_vec())
}

#[cfg(not(target_os = "linux"))]
pub fn getcon() -> Option<Vec<u8>> {
    None
}

/// 空のユーザーの指定 (`id ''`) で GNU が付けるエラー番号。
///
/// GNU は直前の `errno` をそのまま表示する。最初の指定では libselinux の初期化が残した
/// `errno` になる。SELinux が無効な Linux では、初期化の最後の `access ("/etc/selinux/config",
/// F_OK)` の失敗の `ENOENT` (有効なら 0 とみなす。[`selinux_enabled`] と同じ判定)。
pub fn startup_errno() -> i32 {
    if cfg!(target_os = "linux") && !selinux_enabled() {
        libc::ENOENT
    } else {
        0
    }
}

/// `strerror (ERANGE)` (glibc は `Numerical result out of range`、macOS は `Result too large`)。
pub fn erange_message() -> String {
    fsh_common::io_error_message(&io::Error::from_raw_os_error(libc::ERANGE))
}
