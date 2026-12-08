//! 所有者の指定の解釈 (gnulib の `userspec.c` の `parse_user_spec_warn` と、chgrp.c の
//! `parse_group`)。

use fsh_common::ids;
use fsh_common::xstrtol::{xstrtoumax, Status};

use crate::NO_ID;

/// `[USER][:GROUP]` を解釈した結果。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UserSpec {
    /// 新しい所有者 ([`NO_ID`] は変えない)。
    pub uid: u32,
    /// 新しいグループ ([`NO_ID`] は変えない)。
    pub gid: u32,
    /// 表示用の所有者の名前 (名前で指定したときだけ。指定したとおりの文字列)。
    pub user_name: Option<Vec<u8>>,
    /// 表示用のグループの名前 (名前で指定したとき、またはログイングループ)。
    pub group_name: Option<Vec<u8>>,
}

/// gnulib の `parse_user_spec_warn` の結果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Parsed {
    /// 解釈できた。`warn` が真なら `.` を区切りとして解釈した (警告
    /// `warning: '.' should be ':'` を表示して続ける)。
    Ok { spec: UserSpec, warn: bool },
    /// 解釈できなかった (`invalid user`・`invalid group`・`invalid spec`)。
    Err(&'static str),
}

/// GNU の `MAXUID`・`MAXGID` (`uid_t`・`gid_t` はどのプラットフォームでも 32 ビット)。
const MAX_ID: u64 = u32::MAX as u64;

/// `[USER][:[GROUP]]` を解釈する (gnulib の `parse_user_spec_warn`。[`ids::parse_user_spec`])。
///
/// `:` が無く、全体を所有者の名前として解釈できなければ、`.` を区切りとして解釈し直す
/// (成功すれば警告付き)。
pub fn parse_user_spec(spec: &[u8]) -> Parsed {
    match ids::parse_user_spec(spec) {
        Ok((s, warn)) => Parsed::Ok {
            spec: UserSpec {
                uid: s.uid.unwrap_or(NO_ID),
                gid: s.gid.unwrap_or(NO_ID),
                user_name: s.user_name,
                group_name: s.group_name,
            },
            warn,
        },
        Err(e) => Parsed::Err(e),
    }
}

/// UID のユーザー名 (GNU の `uid_to_name`)。無ければ 10 進数。
pub fn uid_to_name(uid: u32) -> Vec<u8> {
    ids::user_name(uid).unwrap_or_else(|| uid.to_string().into_bytes())
}

/// GID のグループ名 (GNU の `gid_to_name`)。無ければ 10 進数。
pub fn gid_to_name(gid: u32) -> Vec<u8> {
    ids::group_name(gid).unwrap_or_else(|| gid.to_string().into_bytes())
}

/// chgrp の `GROUP` を解釈する (chgrp.c の `parse_group`)。空なら [`NO_ID`]。名前でも数字でも
/// なければ `None` (`invalid group`)。
///
/// chown と異なり、`+` で始まる名前も引き、`4294967295` (`(gid_t) -1`) も受け付ける (変えない
/// ことになる)。
pub fn parse_group(name: &[u8]) -> Option<u32> {
    if name.is_empty() {
        return Some(NO_ID);
    }
    if let Some(gid) = ids::getgrnam(name) {
        return Some(gid);
    }
    let r = xstrtoumax(name, Some(""));
    (r.status == Status::Ok && r.value <= MAX_ID).then_some(r.value as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(uid: u32, gid: u32, user: Option<&str>, group: Option<&str>, warn: bool) -> Parsed {
        Parsed::Ok {
            spec: UserSpec {
                uid,
                gid,
                user_name: user.map(|s| s.as_bytes().to_vec()),
                group_name: group.map(|s| s.as_bytes().to_vec()),
            },
            warn,
        }
    }

    // 名前の解決に依存しない数字の指定だけを確かめる (名前は結合テストと GNU との差分検証で確かめる)
    #[test]
    fn numeric() {
        assert_eq!(parse_user_spec(b""), ok(NO_ID, NO_ID, None, None, false));
        assert_eq!(parse_user_spec(b":"), ok(NO_ID, NO_ID, None, None, false));
        assert_eq!(parse_user_spec(b"12"), ok(12, NO_ID, None, None, false));
        assert_eq!(parse_user_spec(b"+12"), ok(12, NO_ID, None, None, false));
        assert_eq!(parse_user_spec(b" 12"), ok(12, NO_ID, None, None, false));
        assert_eq!(parse_user_spec(b"12:34"), ok(12, 34, None, None, false));
        assert_eq!(parse_user_spec(b":34"), ok(NO_ID, 34, None, None, false));
        assert_eq!(parse_user_spec(b"12.34"), ok(12, 34, None, None, true));
        assert_eq!(parse_user_spec(b".34"), ok(NO_ID, 34, None, None, true));
        assert_eq!(
            parse_user_spec(b"4294967294"),
            ok(4_294_967_294, NO_ID, None, None, false)
        );
    }

    #[test]
    fn invalid() {
        assert_eq!(parse_user_spec(b"12:"), Parsed::Err("invalid spec"));
        assert_eq!(parse_user_spec(b"+0:"), Parsed::Err("invalid spec"));
        assert_eq!(parse_user_spec(b"-1"), Parsed::Err("invalid user"));
        assert_eq!(parse_user_spec(b"4294967295"), Parsed::Err("invalid user"));
        assert_eq!(parse_user_spec(b"4294967296"), Parsed::Err("invalid user"));
        assert_eq!(parse_user_spec(b"12x"), Parsed::Err("invalid user"));
        assert_eq!(
            parse_user_spec(b"0:4294967295"),
            Parsed::Err("invalid group")
        );
        assert_eq!(parse_user_spec(b"1.2.3"), Parsed::Err("invalid user"));
        // `:` があれば `.` は区切りにしない
        assert_eq!(parse_user_spec(b"1.2:3"), Parsed::Err("invalid user"));
    }

    #[test]
    fn group() {
        assert_eq!(parse_group(b""), Some(NO_ID));
        assert_eq!(parse_group(b"7"), Some(7));
        assert_eq!(parse_group(b"+7"), Some(7));
        assert_eq!(parse_group(b"4294967295"), Some(NO_ID));
        assert_eq!(parse_group(b"4294967296"), None);
        assert_eq!(parse_group(b"7k"), None);
        assert_eq!(parse_group(b"-7"), None);
    }
}
