//! ユーザーとグループの解決 (Unix)。
//!
//! - [`parse_user_spec`]: gnulib の `parse_user_spec_warn` (`userspec.c`)。
//! - [`parse_additional_groups`]: chroot.c の `parse_additional_groups`。
//! - [`getgrouplist`]: gnulib の `xgetgroups` (`mgetgroups.c`。ユーザーを指定する形)。
//!
//! GNU はエラーの表示に直前の `errno` を使う (`invalid group 'X': <理由>` 等)。同じ文面になるよう、
//! gnulib の `xstrtoul`・`xstrtoumax` が `errno` を 0 (あふれたら `ERANGE`) にする処理も再現し、
//! libc の名前の検索の直後の `errno` を読む。

use std::ffi::{CStr, CString};
use std::io;

use fsh_common::errno::{errno, set_errno};
use fsh_common::xstrtol::{xstrtoumax, Status};

/// 指定の無い UID・GID (`(uid_t) -1`・`(gid_t) -1`)。
pub const NO_ID: u32 = u32::MAX;

/// `passwd` の項目のうち chroot が使うもの。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Passwd {
    pub uid: u32,
    pub gid: u32,
    pub name: Vec<u8>,
}

/// gnulib の `xstrtoul`・`xstrtoumax` を `errno` の変化ごと再現する (先頭の空白の後が `-` なら
/// `errno` に触れずに無効、それ以外は 0 にしてから解析し、あふれたら `ERANGE`)。
fn xstrtou_errno(s: &[u8]) -> Option<u64> {
    let r = xstrtoumax(s, Some(""));
    let negative = s.iter().copied().find(|c| !is_space(*c)) == Some(b'-');
    if !negative {
        let overflow = r.status == Status::Overflow || r.digits_overflow;
        set_errno(if overflow { libc::ERANGE } else { 0 });
    }
    (r.status == Status::Ok).then_some(r.value)
}

/// C ロケールの `isspace`。
fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// `getpwnam`。
fn getpwnam(name: &[u8]) -> Option<Passwd> {
    let name = CString::new(name).ok()?;
    // SAFETY: name は NUL で終わる有効な文字列。結果はすぐに値を写し、次の呼び出しの前に使い終える
    // (このプロセスは単一のスレッドで名前を引く)。
    let pw = unsafe { libc::getpwnam(name.as_ptr()) };
    passwd_from(pw)
}

/// `getpwuid`。
pub fn getpwuid(uid: u32) -> Option<Passwd> {
    // SAFETY: 引数は整数だけ。結果は getpwnam と同じく、すぐに写す。
    let pw = unsafe { libc::getpwuid(uid) };
    passwd_from(pw)
}

fn passwd_from(pw: *mut libc::passwd) -> Option<Passwd> {
    if pw.is_null() {
        return None;
    }
    // SAFETY: pw は getpwnam・getpwuid が返した NULL でないポインタで、次の呼び出しまで有効。
    // pw_name は NUL で終わる文字列を指す。
    unsafe {
        let pw = &*pw;
        Some(Passwd {
            uid: pw.pw_uid,
            gid: pw.pw_gid,
            name: CStr::from_ptr(pw.pw_name).to_bytes().to_vec(),
        })
    }
}

/// `getgrnam`。
fn getgrnam(name: &[u8]) -> Option<u32> {
    // NUL を含む名前は C の文字列では NUL の手前までになる
    let name = name.split(|&c| c == 0).next().unwrap_or_default();
    let name = CString::new(name).ok()?;
    // SAFETY: getpwnam と同じ。
    let gr = unsafe { libc::getgrnam(name.as_ptr()) };
    if gr.is_null() {
        return None;
    }
    // SAFETY: gr は getgrnam が返した NULL でないポインタで、次の呼び出しまで有効。
    Some(unsafe { (*gr).gr_gid })
}

/// gnulib の `parse_with_separator`。成功したら `uid`・`gid` を更新する (指定の無い方は元の値の
/// まま)。失敗したら何も変えずにメッセージを返す。
fn parse_with_separator(
    spec: &[u8],
    sep: Option<usize>,
    uid: &mut u32,
    gid: &mut u32,
) -> Result<(), &'static str> {
    let (user, group) = match sep {
        None => (spec, &[][..]),
        Some(i) => (&spec[..i], &spec[i + 1..]),
    };
    let user = (!user.is_empty()).then_some(user);
    let group = (!group.is_empty()).then_some(group);
    let mut unum = *uid;
    let mut gnum = *gid;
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
                    Some(n) if n < u64::from(NO_ID) => unum = n as u32,
                    _ => return Err("invalid user"),
                }
            }
            Some(pw) => {
                unum = pw.uid;
                if group.is_none() && sep.is_some() {
                    gnum = pw.gid;
                }
            }
        }
    }
    if let Some(g) = group {
        let gr = if g[0] == b'+' { None } else { getgrnam(g) };
        match gr {
            None => match xstrtou_errno(g) {
                Some(n) if n < u64::from(NO_ID) => gnum = n as u32,
                _ => return Err("invalid group"),
            },
            Some(n) => gnum = n,
        }
    }
    *uid = unum;
    *gid = gnum;
    Ok(())
}

/// `[USER][:GROUP]` を解釈して `uid`・`gid` を更新する (gnulib の `parse_user_spec_warn`)。
///
/// `:` が無く、全体を解釈できなければ、`.` を区切りとして解釈し直す。成功すれば `Ok(true)`
/// (`warning: '.' should be ':'` を表示して続ける)。
pub fn parse_user_spec(spec: &[u8], uid: &mut u32, gid: &mut u32) -> Result<bool, &'static str> {
    // C の文字列なので NUL の手前まで
    let spec = spec.split(|&c| c == 0).next().unwrap_or_default();
    let colon = spec.iter().position(|&c| c == b':');
    match parse_with_separator(spec, colon, uid, gid) {
        Ok(()) => Ok(false),
        Err(e) => {
            if colon.is_none() {
                if let Some(dot) = spec.iter().position(|&c| c == b'.') {
                    if parse_with_separator(spec, Some(dot), uid, gid).is_ok() {
                        return Ok(true);
                    }
                }
            }
            Err(e)
        }
    }
}

/// `--groups` の解釈の失敗。
#[derive(Debug)]
pub enum GroupsError {
    /// 名前でも数字でもないグループ (`invalid group 'X'`。直後の `errno` を付ける)。
    Invalid(Vec<u8>, io::Error),
    /// グループが 1 つも無い (`,,,` 等。`invalid group list 'X'`)。
    Empty,
}

/// `--groups` の `G1,G2,...` を GID の並びにする (chroot.c の `parse_additional_groups`)。
///
/// 空の要素は飛ばす (`strtok`)。`report` が真なら、解釈できない要素をすべて `report` に渡して
/// 最後まで続け、偽なら最初の失敗で止める。どちらも失敗したら最初の失敗を返す。
pub fn parse_additional_groups(
    groups: &[u8],
    mut report: Option<&mut dyn FnMut(&GroupsError)>,
) -> Result<Vec<u32>, GroupsError> {
    let groups = groups.split(|&c| c == 0).next().unwrap_or_default();
    let mut gids = Vec::new();
    let mut first_err = None;
    for tok in groups.split(|&c| c == b',').filter(|t| !t.is_empty()) {
        let gid = match xstrtou_errno(tok) {
            Some(value) if value <= u64::from(u32::MAX) => {
                let trimmed = &tok[tok.iter().take_while(|c| is_space(**c)).count()..];
                // 数字の名前のグループなら名前を優先する (`+` で始まれば引かない)
                let by_name = if trimmed.first() == Some(&b'+') {
                    None
                } else {
                    getgrnam(trimmed)
                };
                Some(by_name.unwrap_or(value as u32))
            }
            _ => getgrnam(tok),
        };
        match gid {
            Some(gid) => gids.push(gid),
            None => {
                let e = GroupsError::Invalid(tok.to_vec(), io::Error::from_raw_os_error(errno()));
                match report.as_mut() {
                    Some(report) => {
                        report(&e);
                        first_err.get_or_insert(e);
                    }
                    None => return Err(e),
                }
            }
        }
    }
    if let Some(e) = first_err {
        return Err(e);
    }
    if gids.is_empty() {
        if let Some(report) = report.as_mut() {
            report(&GroupsError::Empty);
        }
        return Err(GroupsError::Empty);
    }
    Ok(gids)
}

/// ユーザー `name` の所属するグループ (`gid` を含む。gnulib の `xgetgroups` の `getgrouplist` を
/// 使う部分。重複は除かない)。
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

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(s: &str, uid: u32, gid: u32) -> (Result<bool, &'static str>, u32, u32) {
        let (mut u, mut g) = (uid, gid);
        let r = parse_user_spec(s.as_bytes(), &mut u, &mut g);
        (r, u, g)
    }

    // 名前の解決に依存しない数字の指定だけを確かめる (名前は結合テストと GNU との差分検証で確かめる)
    #[test]
    fn numeric_spec() {
        assert_eq!(spec("", NO_ID, NO_ID), (Ok(false), NO_ID, NO_ID));
        assert_eq!(spec(":", NO_ID, NO_ID), (Ok(false), NO_ID, NO_ID));
        assert_eq!(spec("12", NO_ID, NO_ID), (Ok(false), 12, NO_ID));
        assert_eq!(spec("+12", NO_ID, NO_ID), (Ok(false), 12, NO_ID));
        assert_eq!(spec(" 12", NO_ID, NO_ID), (Ok(false), 12, NO_ID));
        assert_eq!(spec("12:34", NO_ID, NO_ID), (Ok(false), 12, 34));
        assert_eq!(spec(":34", NO_ID, NO_ID), (Ok(false), NO_ID, 34));
        assert_eq!(spec("12.34", NO_ID, NO_ID), (Ok(true), 12, 34));
        // 指定の無い方は元の値のまま
        assert_eq!(spec("12", 1, 2), (Ok(false), 12, 2));
        assert_eq!(spec(":34", 1, 2), (Ok(false), 1, 34));
    }

    #[test]
    fn invalid_spec() {
        assert_eq!(spec("12:", 1, 2), (Err("invalid spec"), 1, 2));
        assert_eq!(spec("-1", 1, 2), (Err("invalid user"), 1, 2));
        assert_eq!(spec("4294967295", 1, 2), (Err("invalid user"), 1, 2));
        assert_eq!(spec("12x", 1, 2), (Err("invalid user"), 1, 2));
        assert_eq!(spec("0:4294967295", 1, 2), (Err("invalid group"), 1, 2));
        assert_eq!(spec("12.", 1, 2), (Err("invalid user"), 1, 2));
        assert_eq!(spec("1.2:3", 1, 2), (Err("invalid user"), 1, 2));
    }

    #[test]
    fn groups() {
        let parse = |s: &str| parse_additional_groups(s.as_bytes(), None);
        assert_eq!(parse(",7,,+8, 9,").unwrap(), vec![7, 8, 9]);
        assert_eq!(parse("4294967295").unwrap(), vec![u32::MAX]);
        assert!(matches!(parse(",,"), Err(GroupsError::Empty)));
        assert!(matches!(parse(""), Err(GroupsError::Empty)));
        for bad in ["4294967296", "-5", "7k"] {
            match parse(bad) {
                Err(GroupsError::Invalid(tok, _)) => assert_eq!(tok, bad.as_bytes()),
                r => panic!("{bad}: {r:?}"),
            }
        }
        // 表示する場合は最後まで続ける
        let mut seen = Vec::new();
        let r = parse_additional_groups(
            b"x\x01,7,y\x01",
            Some(&mut |e: &GroupsError| {
                if let GroupsError::Invalid(t, _) = e {
                    seen.push(t.clone());
                }
            }),
        );
        assert!(matches!(r, Err(GroupsError::Invalid(..))));
        assert_eq!(seen, vec![b"x\x01".to_vec(), b"y\x01".to_vec()]);
    }
}
