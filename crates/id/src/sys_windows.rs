//! ユーザー・グループの情報とプロセスの ID (Windows)。
//!
//! Windows には POSIX のユーザー ID・グループ ID とユーザーのデータベースが無いため、
//! プロセスのアクセストークンで近似する (README の「GNU との差異」)。
//!
//! - ユーザー ID はトークンのユーザーの SID の最後のサブオーソリティ (RID)、グループ ID は
//!   トークンのプライマリグループの RID、補助グループはトークンのグループ (ログオン SID を除く)
//!   の RID。実 ID と実効 ID は同じ。
//! - 名前は `LookupAccountSidW` の名前 (ドメインは付けない)。引けるのはトークンに含まれる SID
//!   だけで、ユーザーの指定は実行中のユーザーの名前 (大文字と小文字を区別しない) と、その ID だけを
//!   受け付ける。

use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::sync::OnceLock;

use fsh_common::osstr;
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INSUFFICIENT_BUFFER, HANDLE};
use windows_sys::Win32::Security::{
    GetLengthSid, GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation,
    LookupAccountSidW, TokenGroups, TokenPrimaryGroup, TokenUser, PSID, SID_NAME_USE, TOKEN_GROUPS,
    TOKEN_INFORMATION_CLASS, TOKEN_PRIMARY_GROUP, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::{Ids, Passwd};

/// `SE_GROUP_LOGON_ID` (ログオンセッションの SID。グループとしては表示しない)。
const SE_GROUP_LOGON_ID: u32 = 0xC000_0000;

/// トークンの SID の 1 つ。名前は必要になった時点で引く ([`Account::name`])。
struct Account {
    /// SID の RID。
    rid: u32,
    /// SID のコピー (u64 単位で確保して境界を揃える)。
    sid: Vec<u64>,
    name: OnceLock<Option<Vec<u8>>>,
}

impl Account {
    /// # Safety
    ///
    /// `sid` は有効な SID を指すこと。
    unsafe fn new(sid: PSID) -> Account {
        // SAFETY: 呼び出し側が sid の有効性を保証する。
        let len = unsafe { GetLengthSid(sid) } as usize;
        let mut copy = vec![0u64; len.div_ceil(8)];
        // SAFETY: sid は len バイトの SID で、copy は len バイト以上の書き込み可能な領域。
        unsafe { std::ptr::copy_nonoverlapping(sid.cast::<u8>(), copy.as_mut_ptr().cast(), len) };
        Account {
            // SAFETY: 呼び出し側が sid の有効性を保証する。
            rid: unsafe { rid(sid) },
            sid: copy,
            name: OnceLock::new(),
        }
    }

    fn name(&self) -> Option<&[u8]> {
        self.name
            // SAFETY: self.sid は new でコピーした有効な SID。
            .get_or_init(|| unsafe { sid_name(self.sid.as_ptr() as PSID) })
            .as_deref()
    }
}

/// トークンから読んだ ID。
struct Token {
    user: Account,
    primary_group: Account,
    groups: Vec<Account>,
}

fn token() -> Option<&'static Token> {
    static TOKEN: OnceLock<Option<Token>> = OnceLock::new();
    TOKEN.get_or_init(read_token).as_ref()
}

/// `GetTokenInformation` の結果のバッファ (8 バイト境界に揃える)。
fn token_info(handle: HANDLE, class: TOKEN_INFORMATION_CLASS) -> Option<Vec<u64>> {
    let mut len = 0u32;
    // SAFETY: 大きさ 0 で呼ぶと必要な大きさを len に書くだけ。
    unsafe { GetTokenInformation(handle, class, std::ptr::null_mut(), 0, &mut len) };
    if len == 0 {
        return None;
    }
    let mut buf = vec![0u64; (len as usize).div_ceil(8)];
    // SAFETY: buf は len バイト以上の書き込み可能な領域。
    let ok = unsafe { GetTokenInformation(handle, class, buf.as_mut_ptr().cast(), len, &mut len) };
    (ok != 0).then_some(buf)
}

/// SID の RID (最後のサブオーソリティ)。サブオーソリティが無ければ 0。
///
/// # Safety
///
/// `sid` は有効な SID を指すこと。
unsafe fn rid(sid: PSID) -> u32 {
    // SAFETY: 呼び出し側が sid の有効性を保証する。
    unsafe {
        let count = *GetSidSubAuthorityCount(sid);
        if count == 0 {
            0
        } else {
            *GetSidSubAuthority(sid, u32::from(count) - 1)
        }
    }
}

/// SID の名前 (`LookupAccountSidW`。ドメインは付けない)。
///
/// # Safety
///
/// `sid` は有効な SID を指すこと。
unsafe fn sid_name(sid: PSID) -> Option<Vec<u8>> {
    let mut name = vec![0u16; 256];
    let mut domain = vec![0u16; 256];
    loop {
        let mut name_len = name.len() as u32;
        let mut domain_len = domain.len() as u32;
        let mut sid_use: SID_NAME_USE = 0;
        // SAFETY: 呼び出し側が sid の有効性を保証し、name・domain は *_len 要素の書き込み可能な領域。
        let ok = unsafe {
            LookupAccountSidW(
                std::ptr::null(),
                sid,
                name.as_mut_ptr(),
                &mut name_len,
                domain.as_mut_ptr(),
                &mut domain_len,
                &mut sid_use,
            )
        };
        if ok == 0 {
            // 足りなければ、返された長さ (終端の NUL を含む) で確保し直す
            let err = io::Error::last_os_error();
            let grow = name_len as usize > name.len() || domain_len as usize > domain.len();
            if err.raw_os_error() == Some(ERROR_INSUFFICIENT_BUFFER as i32) && grow {
                name.resize(name.len().max(name_len as usize), 0);
                domain.resize(domain.len().max(domain_len as usize), 0);
                continue;
            }
            return None;
        }
        let len = (name_len as usize).min(name.len());
        let name = OsString::from_wide(&name[..len]);
        return Some(osstr::to_bytes(&name).into_owned());
    }
}

fn read_token() -> Option<Token> {
    let mut handle: HANDLE = std::ptr::null_mut();
    // SAFETY: GetCurrentProcess の擬似ハンドルを渡し、handle は有効な書き込み先。
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut handle) } == 0 {
        return None;
    }
    let user = token_info(handle, TokenUser);
    let primary = token_info(handle, TokenPrimaryGroup);
    let groups = token_info(handle, TokenGroups);
    // SAFETY: handle は OpenProcessToken が開いたハンドルで、ここで閉じる。
    unsafe { CloseHandle(handle) };
    let (user, primary) = (user?, primary?);
    // SAFETY: GetTokenInformation が成功したので、各バッファの先頭は対応する構造体で、
    // その中の SID はバッファの中を指す (バッファはこの関数の中で生きている)。
    unsafe {
        let user_sid = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let group_sid = (*primary.as_ptr().cast::<TOKEN_PRIMARY_GROUP>()).PrimaryGroup;
        let mut list = Vec::new();
        if let Some(groups) = &groups {
            let tg = groups.as_ptr().cast::<TOKEN_GROUPS>();
            let n = (*tg).GroupCount as usize;
            let first = std::ptr::addr_of!((*tg).Groups)
                .cast::<windows_sys::Win32::Security::SID_AND_ATTRIBUTES>();
            for i in 0..n {
                let g = &*first.add(i);
                if g.Attributes & SE_GROUP_LOGON_ID == SE_GROUP_LOGON_ID {
                    continue;
                }
                list.push(Account::new(g.Sid));
            }
        }
        Some(Token {
            user: Account::new(user_sid),
            primary_group: Account::new(group_sid),
            groups: list,
        })
    }
}

fn current_passwd() -> Option<Passwd> {
    let t = token()?;
    Some(Passwd {
        name: t.user.name()?.to_vec(),
        uid: t.user.rid,
        gid: t.primary_group.rid,
    })
}

/// 実行中のユーザーの名前と一致すれば、その情報 (大文字と小文字を区別しない)。
pub fn getpwnam(name: &[u8]) -> Result<Option<Passwd>, i32> {
    Ok(current_passwd().filter(|pw| pw.name.eq_ignore_ascii_case(name)))
}

/// 実行中のユーザーの ID と一致すれば、その情報。
pub fn getpwuid(uid: u32) -> Result<Option<Passwd>, i32> {
    if token().is_none_or(|t| t.user.rid != uid) {
        return Ok(None);
    }
    Ok(current_passwd())
}

/// トークンのグループ (プライマリグループを含む) の中で ID が一致するものの名前。
pub fn group_name(gid: u32) -> Option<Vec<u8>> {
    let t = token()?;
    std::iter::once(&t.primary_group)
        .chain(&t.groups)
        .find(|a| a.rid == gid)
        .and_then(|a| a.name().map(<[u8]>::to_vec))
}

/// 実行中のプロセスの ID (実 ID と実効 ID は同じ)。トークンを読めなければ 0。
pub fn process_ids() -> Ids {
    let (uid, gid) = token().map_or((0, 0), |t| (t.user.rid, t.primary_group.rid));
    Ids {
        ruid: uid,
        euid: uid,
        rgid: gid,
        egid: gid,
    }
}

/// 指定したユーザー (実行中のユーザーだけ) のグループ。`gid` を先頭に置く。
pub fn getgrouplist(_name: &[u8], gid: u32) -> io::Result<Vec<u32>> {
    let mut list = vec![gid];
    list.extend(getgroups()?.into_iter().filter(|&g| g != gid));
    Ok(list)
}

/// トークンのグループ。
pub fn getgroups() -> io::Result<Vec<u32>> {
    Ok(token().map_or_else(Vec::new, |t| t.groups.iter().map(|g| g.rid).collect()))
}

pub fn selinux_enabled() -> bool {
    false
}

pub fn getcon() -> Option<Vec<u8>> {
    None
}

pub fn startup_errno() -> i32 {
    0
}

/// `strerror (ERANGE)` (MSVC の C ランタイムの文言。`ERANGE` (34) は Win32 のエラー番号としては
/// 別の意味になるため、`io::Error` からは作らない)。
pub fn erange_message() -> String {
    "Result too large".to_owned()
}
