//! ユーザー・グループの名前の解決と、所有者の指定 (`[USER][:GROUP]`) の解釈。
//!
//! - [`getpwnam`]・[`getpwuid`]・[`getgrnam`]・[`group_name`]: libc の `getpwnam`・`getpwuid`・
//!   `getgrnam`・`getgrgid` の安全なラッパー。結果は静的な領域を指したまま持ち越さず、すぐに
//!   所有する値 (`Vec<u8>` など) に写して返す (次の呼び出しで上書きされた領域を読まない)。
//!   GNU と同じ再入可能でない版を呼ぶので、失敗したときの `errno` も GNU と同じになる
//!   (chroot はその `errno` をメッセージに使う)。
//! - [`getgrouplist`]: gnulib の `mgetgroups` の `getgrouplist` を使う部分。
//! - [`parse_user_spec`]: gnulib の `userspec.c` の `parse_user_spec_warn` (chown・chroot)。
//!
//! Windows にはユーザー・グループのデータベースが無いので、名前の解決は常に `None` になる
//! (所有者の指定は数字だけを受け付ける)。
//!
//! libc の結果は静的な領域にあり、次の呼び出しで上書きされる。このモジュールの関数は、libc を
//! 呼んでから写し終えるまで [`LOCK`] を持つので、複数のスレッドから呼んでも競合しない (このモジュールを
//! 通さずに libc の同じ関数を呼ぶ処理とは排他しない)。

use crate::xstrtol::xstrtou_errno;

/// libc の `getpwnam`・`getpwuid`・`getgrnam`・`getgrgid` の静的な領域を守るロック。
#[cfg(unix)]
static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// [`LOCK`] を持って `f` を呼ぶ。
///
/// ロックを取る・外す処理が `errno` を変えても、`f` の直前と直後の `errno` を保つ (`f` の中の libc の
/// 呼び出しが残した `errno` を、chroot などの呼び出し側が読む)。
#[cfg(unix)]
fn locked<T>(f: impl FnOnce() -> T) -> T {
    use crate::errno::{errno, set_errno};
    let before = errno();
    let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    set_errno(before);
    let r = f();
    let after = errno();
    drop(guard);
    set_errno(after);
    r
}

/// 指定の無い UID・GID (`(uid_t) -1`・`(gid_t) -1`)。
pub const NO_ID: u32 = u32::MAX;

/// `struct passwd` のうち使う項目。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Passwd {
    /// ユーザー名 (`pw_name`)。
    pub name: Vec<u8>,
    /// UID (`pw_uid`)。
    pub uid: u32,
    /// ログイングループの GID (`pw_gid`)。
    pub gid: u32,
}

/// `getpwnam (name)`。見つからなければ (NUL を含む名前も) `None`。
pub fn getpwnam(name: &[u8]) -> Option<Passwd> {
    #[cfg(unix)]
    {
        let name = std::ffi::CString::new(name).ok()?;
        locked(|| {
            // SAFETY: name は NUL で終わる有効な文字列。結果の静的な領域は、LOCK を持っている間に
            // passwd_from で写し終える。
            let pw = unsafe { libc::getpwnam(name.as_ptr()) };
            // SAFETY: pw は getpwnam の結果で、LOCK を持っているので写し終えるまで上書きされない。
            unsafe { passwd_from(pw) }
        })
    }
    #[cfg(not(unix))]
    {
        let _ = name;
        None
    }
}

/// `getpwuid (uid)`。見つからなければ `None`。
pub fn getpwuid(uid: u32) -> Option<Passwd> {
    #[cfg(unix)]
    {
        locked(|| {
            // SAFETY: 引数は整数だけ。結果の静的な領域は、LOCK を持っている間に passwd_from で写し終える。
            let pw = unsafe { libc::getpwuid(uid) };
            // SAFETY: pw は getpwuid の結果で、LOCK を持っているので写し終えるまで上書きされない。
            unsafe { passwd_from(pw) }
        })
    }
    #[cfg(not(unix))]
    {
        let _ = uid;
        None
    }
}

/// `getpwuid (uid)` のユーザー名。見つからなければ `None`。
pub fn user_name(uid: u32) -> Option<Vec<u8>> {
    getpwuid(uid).map(|pw| pw.name)
}

/// `getpwnam`・`getpwuid` の結果を写す。
///
/// # Safety
///
/// `pw` は NULL か、`getpwnam`・`getpwuid` が返した、まだ上書きされていない `passwd` を指すこと
/// ([`LOCK`] を持って呼ぶ)。
#[cfg(unix)]
unsafe fn passwd_from(pw: *const libc::passwd) -> Option<Passwd> {
    if pw.is_null() {
        return None;
    }
    // SAFETY: pw は NULL でなく、呼び出し側の保証により有効な passwd を指す。pw_name は NUL で
    // 終わる文字列を指す。
    unsafe {
        let pw = &*pw;
        Some(Passwd {
            name: std::ffi::CStr::from_ptr(pw.pw_name).to_bytes().to_vec(),
            uid: pw.pw_uid,
            gid: pw.pw_gid,
        })
    }
}

/// `getgrnam (name)` の GID。見つからなければ (NUL を含む名前も) `None`。
pub fn getgrnam(name: &[u8]) -> Option<u32> {
    #[cfg(unix)]
    {
        let name = std::ffi::CString::new(name).ok()?;
        locked(|| {
            // SAFETY: name は NUL で終わる有効な文字列。結果の静的な領域は、LOCK を持っている間に
            // gr_gid を写し終える。
            let gr = unsafe { libc::getgrnam(name.as_ptr()) };
            if gr.is_null() {
                return None;
            }
            // SAFETY: gr は getgrnam が返した NULL でないポインタで、LOCK を持っているので上書き
            // されない。
            Some(unsafe { (*gr).gr_gid })
        })
    }
    #[cfg(not(unix))]
    {
        let _ = name;
        None
    }
}

/// `getgrgid (gid)` のグループ名。見つからなければ `None`。
pub fn group_name(gid: u32) -> Option<Vec<u8>> {
    #[cfg(unix)]
    {
        locked(|| {
            // SAFETY: 引数は整数だけ。結果の静的な領域は、LOCK を持っている間に写し終える。
            let gr = unsafe { libc::getgrgid(gid) };
            if gr.is_null() {
                return None;
            }
            // SAFETY: gr は getgrgid が返した NULL でないポインタで、LOCK を持っているので上書き
            // されない。gr_name は NUL で終わる文字列を指す。
            Some(
                unsafe { std::ffi::CStr::from_ptr((*gr).gr_name) }
                    .to_bytes()
                    .to_vec(),
            )
        })
    }
    #[cfg(not(unix))]
    {
        let _ = gid;
        None
    }
}

/// ユーザー `name` の所属するグループ (`gid` を含む。gnulib の `mgetgroups` の `getgrouplist` を
/// 使う部分。重複は除かない)。`name` が NUL を含めば `[gid]`。
///
/// gnulib と同じく 10 要素から始め、足りなければ広げる (`getgrouplist` が必要な数を返せばその数、
/// 返さないシステム (Darwin など) では倍にする)。
///
/// # Errors
///
/// 広げる大きさが `int` に収まらない場合 (`ENOMEM`)。
#[cfg(unix)]
pub fn getgrouplist(name: &[u8], gid: u32) -> std::io::Result<Vec<u32>> {
    let Ok(cname) = std::ffi::CString::new(name) else {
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
                .ok_or_else(|| std::io::Error::from_raw_os_error(libc::ENOMEM))?;
        }
        groups.resize(max.max(0) as usize, 0);
        if ng >= 0 {
            // 成功しても 0 を返すシステムがあるため、ng ではなく max を使う (gnulib と同じ)
            return Ok(groups);
        }
    }
}

/// `[USER][:GROUP]` を解釈した結果 (gnulib の `parse_user_spec_warn` の出力)。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UserSpec {
    /// 所有者 (指定が無ければ `None`)。
    pub uid: Option<u32>,
    /// グループ (指定が無ければ `None`。`USER:` ならユーザーのログイングループ)。
    pub gid: Option<u32>,
    /// 所有者の名前 (名前で指定したときだけ。指定したとおりの文字列。gnulib の `username`)。
    pub user_name: Option<Vec<u8>>,
    /// グループの名前 (名前で指定したときは指定したとおりの文字列。`USER:` ならログイングループの
    /// 名前で、引けなければ 10 進数。gnulib の `groupname`)。
    pub group_name: Option<Vec<u8>>,
}

/// gnulib の `parse_with_separator`。`sep` は区切り (`:` か `.`) の位置。
fn parse_with_separator(spec: &[u8], sep: Option<usize>) -> Result<UserSpec, &'static str> {
    let (user, group) = match sep {
        None => (spec, &[][..]),
        Some(i) => (&spec[..i], &spec[i + 1..]),
    };
    let user = (!user.is_empty()).then_some(user);
    let group = (!group.is_empty()).then_some(group);
    let mut out = UserSpec::default();
    if let Some(u) = user {
        // `+` で始まれば名前を引かない
        let pw = if u[0] == b'+' { None } else { getpwnam(u) };
        match pw {
            None => {
                if sep.is_some() && group.is_none() {
                    // 区切りの後にグループが無ければログイングループを使うが、名前が無いので引けない
                    return Err("invalid spec");
                }
                match xstrtou_errno(u) {
                    // gnulib の `tmp <= MAXUID && (uid_t) tmp != (uid_t) -1`
                    Some(n) if n < u64::from(NO_ID) => out.uid = Some(n as u32),
                    _ => return Err("invalid user"),
                }
            }
            Some(pw) => {
                out.uid = Some(pw.uid);
                out.user_name = Some(u.to_vec());
                if group.is_none() && sep.is_some() {
                    out.gid = Some(pw.gid);
                    out.group_name =
                        Some(group_name(pw.gid).unwrap_or_else(|| pw.gid.to_string().into_bytes()));
                }
            }
        }
    }
    if let Some(g) = group {
        let gr = if g[0] == b'+' { None } else { getgrnam(g) };
        match gr {
            None => match xstrtou_errno(g) {
                Some(n) if n < u64::from(NO_ID) => out.gid = Some(n as u32),
                _ => return Err("invalid group"),
            },
            Some(n) => {
                out.gid = Some(n);
                out.group_name = Some(g.to_vec());
            }
        }
    }
    Ok(out)
}

/// `[USER][:[GROUP]]` を解釈する (gnulib の `parse_user_spec_warn`)。
///
/// 成功したら `(結果, 警告)`。`:` が無く、全体を解釈できなければ、`.` を区切りとして解釈し直し、
/// 成功すれば警告を真にする (呼び出し側が `warning: '.' should be ':'` を表示して続ける)。
/// 失敗したら、最初の解釈の失敗の文面 (`invalid user`・`invalid group`・`invalid spec`) を返す。
///
/// 名前と数字の両方に当てはまれば名前を優先し、`+` で始まれば名前を引かずに数字とする。
///
/// # Errors
///
/// 解釈できない場合 (上の文面)。
pub fn parse_user_spec(spec: &[u8]) -> Result<(UserSpec, bool), &'static str> {
    let colon = spec.iter().position(|&c| c == b':');
    match parse_with_separator(spec, colon) {
        Ok(s) => Ok((s, false)),
        Err(e) => {
            if colon.is_none() {
                if let Some(dot) = spec.iter().position(|&c| c == b'.') {
                    if let Ok(s) = parse_with_separator(spec, Some(dot)) {
                        return Ok((s, true));
                    }
                }
            }
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn num(uid: Option<u32>, gid: Option<u32>) -> UserSpec {
        UserSpec {
            uid,
            gid,
            user_name: None,
            group_name: None,
        }
    }

    // 名前の解決に依存しない数字の指定だけを確かめる (名前は各コマンドの結合テストと GNU との
    // 差分検証で確かめる)
    #[test]
    fn numeric_spec() {
        let ok = |s: &str| parse_user_spec(s.as_bytes()).unwrap();
        assert_eq!(ok(""), (num(None, None), false));
        assert_eq!(ok(":"), (num(None, None), false));
        assert_eq!(ok("12"), (num(Some(12), None), false));
        assert_eq!(ok("+12"), (num(Some(12), None), false));
        assert_eq!(ok(" 12"), (num(Some(12), None), false));
        assert_eq!(ok("12:34"), (num(Some(12), Some(34)), false));
        assert_eq!(ok(":34"), (num(None, Some(34)), false));
        assert_eq!(ok("12.34"), (num(Some(12), Some(34)), true));
        assert_eq!(ok(".34"), (num(None, Some(34)), true));
        assert_eq!(ok("4294967294"), (num(Some(4_294_967_294), None), false));
    }

    #[test]
    fn invalid_spec() {
        let err = |s: &str| parse_user_spec(s.as_bytes()).unwrap_err();
        assert_eq!(err("12:"), "invalid spec");
        assert_eq!(err("+0:"), "invalid spec");
        assert_eq!(err("-1"), "invalid user");
        assert_eq!(err("4294967295"), "invalid user");
        assert_eq!(err("4294967296"), "invalid user");
        assert_eq!(err("12x"), "invalid user");
        assert_eq!(err("0:4294967295"), "invalid group");
        assert_eq!(err("12."), "invalid user");
        assert_eq!(err("1.2.3"), "invalid user");
        // `:` があれば `.` は区切りにしない
        assert_eq!(err("1.2:3"), "invalid user");
    }

    #[cfg(unix)]
    #[test]
    fn lock_keeps_errno() {
        use crate::errno::{errno, set_errno};
        set_errno(libc::EINVAL);
        locked(|| assert_eq!(errno(), libc::EINVAL));
        locked(|| set_errno(libc::ENOENT));
        assert_eq!(errno(), libc::ENOENT);
        // 毒されたロックも使える
        let _ = std::thread::spawn(|| {
            locked(|| panic!("ロックを毒する"));
        })
        .join();
        assert!(getpwuid(0).is_some());
    }

    /// 複数のスレッドから同時に引いても、結果が混ざらない。
    #[cfg(unix)]
    #[test]
    fn concurrent_lookups() {
        let expect = (user_name(0), group_name(0));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                std::thread::spawn(|| {
                    (0..200)
                        .map(|_| (user_name(0), group_name(0)))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        for h in handles {
            for r in h.join().unwrap() {
                assert_eq!(r, expect);
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn lookups_of_root() {
        // UID 0 と GID 0 はどの Unix にもある (名前は root・wheel などシステムによる)
        let pw = getpwuid(0).expect("UID 0");
        assert_eq!(pw.uid, 0);
        assert_eq!(user_name(0), Some(pw.name.clone()));
        assert_eq!(getpwnam(&pw.name).map(|p| p.uid), Some(0));
        let gname = group_name(0).expect("GID 0");
        assert_eq!(getgrnam(&gname), Some(0));
        assert_eq!(getpwnam(b"a\0b"), None);
        assert_eq!(getgrnam(b"a\0b"), None);
        let groups = getgrouplist(&pw.name, pw.gid).unwrap();
        assert!(groups.contains(&pw.gid), "{groups:?}");
        assert_eq!(getgrouplist(b"a\0b", 7).unwrap(), vec![7]);
        // 名前で引けるユーザーは名前を優先し、`+` なら数字
        let mut spec = pw.name.clone();
        spec.push(b':');
        let (s, warn) = parse_user_spec(&spec).unwrap();
        assert!(!warn);
        assert_eq!(s.uid, Some(0));
        assert_eq!(s.gid, Some(pw.gid));
        assert_eq!(s.user_name.as_deref(), Some(&pw.name[..]));
        assert!(s.group_name.is_some());
    }

    #[cfg(not(unix))]
    #[test]
    fn no_database() {
        assert_eq!(getpwuid(0), None);
        assert_eq!(getpwnam(b"root"), None);
        assert_eq!(getgrnam(b"root"), None);
        assert_eq!(group_name(0), None);
        assert_eq!(parse_user_spec(b"root"), Err("invalid user"));
    }
}
