//! ユーザーとグループの解決 (Unix)。
//!
//! - [`parse_user_spec`]: gnulib の `parse_user_spec_warn` (`userspec.c`)。
//! - [`parse_additional_groups`]: chroot.c の `parse_additional_groups`。
//! - [`getgrouplist`]: gnulib の `xgetgroups` (`mgetgroups.c`。ユーザーを指定する形)。
//!
//! 名前の解決と所有者の指定の解釈は [`fsh_common::ids`] で行う (結果は静的な領域ではなく、写した
//! 値で持ち越す)。
//!
//! GNU はエラーの表示に直前の `errno` を使う (`invalid group 'X': <理由>` 等)。同じ文面になるよう、
//! gnulib の `xstrtoul`・`xstrtoumax` が `errno` を 0 (あふれたら `ERANGE`) にする処理も再現し、
//! libc の名前の検索の直後の `errno` を読む。

use std::io;

use fsh_common::errno::errno;
use fsh_common::ids::getgrnam;
pub use fsh_common::ids::{getgrouplist, getpwuid, NO_ID};
use fsh_common::xstrtol::{trim_leading_space, xstrtou_errno};

/// `[USER][:GROUP]` を解釈して `uid`・`gid` を更新する (gnulib の `parse_user_spec_warn`。
/// [`fsh_common::ids::parse_user_spec`])。指定の無い方は元の値のまま。失敗したら何も変えない。
///
/// `:` が無く、全体を解釈できなければ、`.` を区切りとして解釈し直す。成功すれば `Ok(true)`
/// (`warning: '.' should be ':'` を表示して続ける)。
pub fn parse_user_spec(spec: &[u8], uid: &mut u32, gid: &mut u32) -> Result<bool, &'static str> {
    // C の文字列なので NUL の手前まで
    let spec = spec.split(|&c| c == 0).next().unwrap_or_default();
    let (s, warn) = fsh_common::ids::parse_user_spec(spec)?;
    if let Some(u) = s.uid {
        *uid = u;
    }
    if let Some(g) = s.gid {
        *gid = g;
    }
    Ok(warn)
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
                let trimmed = trim_leading_space(tok);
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
