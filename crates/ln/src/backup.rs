//! バックアップのファイル名 (gnulib の `backupfile.c`・`backup-find.c` の移植)。
//!
//! `--backup[=CONTROL]`・`-b`・`-S SUFFIX` と環境変数 `VERSION_CONTROL`・`SIMPLE_BACKUP_SUFFIX` の
//! 解釈 ([`xget_version`]・[`simple_backup_suffix`]) と、既存のファイルのバックアップの名前の決定
//! ([`find_backup_file_name`]。番号付きのバックアップの番号はディレクトリを読んで決める)。
//!
//! cp・mv・install でも同じ処理を使うため、ファイルシステムの操作は [`BackupFs`] で受け取り、
//! ln の他の部分には依存しない (fsh-common へ移す候補)。

use fsh_common::argmatch::xargmatch;
use fsh_common::getopt::UsageError;

/// バックアップの方式 (gnulib の `enum backup_type`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackupType {
    /// バックアップを作らない (`none`・`off`)。
    None,
    /// 常に単純なバックアップ (`FILE~`。`simple`・`never`)。
    Simple,
    /// 番号付きのバックアップがあれば番号付き、無ければ単純 (`existing`・`nil`)。
    NumberedExisting,
    /// 常に番号付きのバックアップ (`FILE.~N~`。`numbered`・`t`)。
    Numbered,
}

/// `--backup=CONTROL` と `VERSION_CONTROL` の候補 (gnulib の `backup_args`・`backup_types`)。
const BACKUP_ARGS: &[(&str, BackupType)] = &[
    ("none", BackupType::None),
    ("off", BackupType::None),
    ("simple", BackupType::Simple),
    ("never", BackupType::Simple),
    ("existing", BackupType::NumberedExisting),
    ("nil", BackupType::NumberedExisting),
    ("numbered", BackupType::Numbered),
    ("t", BackupType::Numbered),
];

/// gnulib の `get_version`: `version` が無いか空なら `NumberedExisting`、そうでなければ候補と
/// 照合する (一意な省略形も受け付ける)。照合できなければ `context` を付けたエラー
/// (`Try '... --help'` を続けて表示するもの)。
pub fn get_version(
    context: &str,
    version: Option<&[u8]>,
    utf8: bool,
) -> Result<BackupType, UsageError> {
    match version {
        None | Some([]) => Ok(BackupType::NumberedExisting),
        Some(v) => xargmatch(context, v, BACKUP_ARGS, utf8),
    }
}

/// gnulib の `xget_version`: `version` (`--backup=` の値) が空でなければそれを、そうでなければ
/// 環境変数 `VERSION_CONTROL` の値 (`env`) を `$VERSION_CONTROL` として解釈する。
pub fn xget_version(
    context: &str,
    version: Option<&[u8]>,
    env: Option<&[u8]>,
    utf8: bool,
) -> Result<BackupType, UsageError> {
    match version {
        Some(v) if !v.is_empty() => get_version(context, Some(v), utf8),
        _ => get_version("$VERSION_CONTROL", env, utf8),
    }
}

/// gnulib の `set_simple_backup_suffix`: `s` (`-S` の値) が無ければ環境変数
/// `SIMPLE_BACKUP_SUFFIX` の値 (`env`) を使う。空か、`/` を含む (最後の要素でない) なら `~`。
pub fn simple_backup_suffix(s: Option<&[u8]>, env: Option<&[u8]>) -> Vec<u8> {
    match s.or(env) {
        Some(s) if !s.is_empty() && last_component_offset(s) == 0 => s.to_vec(),
        _ => b"~".to_vec(),
    }
}

/// バックアップの名前を決めるためのファイルシステムの操作。
pub trait BackupFs {
    /// ディレクトリ `dir` の項目の名前をすべて `f` に渡す (`readdir`)。開けなければ何もしない
    /// (GNU と同じく、番号付きのバックアップが無いものとして扱う)。
    fn for_each_name(&mut self, dir: &[u8], f: &mut dyn FnMut(&[u8]));
    /// ディレクトリ `dir` のファイル名の長さの上限 (`pathconf (_PC_NAME_MAX)`)。
    fn name_max(&mut self, dir: &[u8]) -> NameMax;
}

/// `pathconf (_PC_NAME_MAX)` の結果。
#[cfg_attr(
    all(windows, not(test)),
    expect(dead_code, reason = "Windows では上限を固定の値にしている")
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameMax {
    /// 上限がある。
    Limit(u64),
    /// 上限が無い (`-1` を返し、`errno` は変わらない)。
    Unlimited,
    /// 調べられなかった (`-1` を返し、`errno` が設定された)。
    Error,
}

/// gnulib の `ISSLASH`。
#[inline]
fn is_slash(c: u8) -> bool {
    c == b'/' || (cfg!(windows) && c == b'\\')
}

/// gnulib の `last_component` の位置 (先頭の `/` を飛ばし、最後の要素の先頭。末尾の `/` は残す)。
pub fn last_component_offset(name: &[u8]) -> usize {
    let mut base = name.iter().take_while(|&&c| is_slash(c)).count();
    let mut last_was_slash = false;
    for (i, &c) in name.iter().enumerate().skip(base) {
        if is_slash(c) {
            last_was_slash = true;
        } else if last_was_slash {
            base = i;
            last_was_slash = false;
        }
    }
    base
}

/// gnulib の `base_len` (末尾の `/` を除いた長さ。ただし 1 文字は残す)。
pub fn base_len(name: &[u8]) -> usize {
    let mut len = name.len();
    while len > 1 && is_slash(name[len - 1]) {
        len -= 1;
    }
    len
}

/// ファイル名の長さの検査をせずに済む長さ (`_POSIX_NAME_MAX`)。
const NAME_MAX_MINIMUM: usize = 14;

/// gnulib の `numbered_backup` の結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Numbered {
    /// 既存のバックアップと同じ長さの名前 (長さの検査が要らない)。
    SameLength,
    /// 既存のバックアップより長い名前 (長さを検査する)。
    Longer,
    /// 番号付きのバックアップが無い。
    New,
}

/// `file` (ディレクトリ `dir` からの相対名) のバックアップの名前 (gnulib の
/// `find_backup_file_name`。名前を決めるだけで、名前の変更はしない)。
///
/// `backup_type` は `None` 以外。`suffix` は [`simple_backup_suffix`] の結果。
pub fn find_backup_file_name(
    fs: &mut dyn BackupFs,
    file: &[u8],
    backup_type: BackupType,
    suffix: &[u8],
) -> Vec<u8> {
    let base_offset = last_component_offset(file);
    let filelen = base_offset + base_len(&file[base_offset..]);
    let mut s = file[..filelen].to_vec();
    // ファイルの親ディレクトリ (`base` を `.` に置き換えた名前)
    let parent = || {
        let mut d = file[..base_offset].to_vec();
        d.push(b'.');
        d
    };
    // gnulib は単純なバックアップでは接尾辞を付けるだけで、長さを調べない (長すぎれば名前の変更が
    // `ENAMETOOLONG` で失敗する)
    let check = if backup_type == BackupType::Simple {
        s.extend_from_slice(suffix);
        false
    } else {
        let result = numbered_backup(fs, &parent(), &mut s, filelen, base_offset);
        match result {
            Numbered::SameLength => false,
            Numbered::New if backup_type == BackupType::NumberedExisting => {
                s.truncate(filelen);
                s.extend_from_slice(suffix);
                true
            }
            Numbered::New | Numbered::Longer => true,
        }
    };
    if check {
        check_extension(fs, &parent(), &mut s, filelen);
    }
    s
}

/// gnulib の `numbered_backup`: `dir` の既存の番号付きのバックアップ (`BASE.~N~`) のうち最大の
/// 番号に 1 を足した名前を `s` に入れる。無ければ `FILE.~1~`。
fn numbered_backup(
    fs: &mut dyn BackupFs,
    dir: &[u8],
    s: &mut Vec<u8>,
    filelen: usize,
    base_offset: usize,
) -> Numbered {
    s.truncate(filelen);
    s.extend_from_slice(b".~1~");
    let mut result = Numbered::New;
    let mut versionlenmax = 1;
    let baselen = filelen - base_offset;
    let mut prefix = s[base_offset..filelen].to_vec();
    prefix.extend_from_slice(b".~");
    fs.for_each_name(dir, &mut |name: &[u8]| {
        if name.len() < baselen + 4 || !name.starts_with(&prefix) {
            return;
        }
        let p = &name[baselen + 2..];
        if !(b'1'..=b'9').contains(&p[0]) {
            return;
        }
        let versionlen = p.iter().take_while(|c| c.is_ascii_digit()).count();
        let all_9s = p[..versionlen].iter().all(|&c| c == b'9');
        // 数字の後ろは `~` で終わり、これまでの最大 (に 1 を足したもの) 以上の番号
        if &p[versionlen..] != b"~"
            || !(versionlenmax < versionlen
                || (versionlenmax == versionlen
                    && s[filelen + 2..filelen + 2 + versionlen] <= p[..versionlen]))
        {
            return;
        }
        versionlenmax = usize::from(all_9s) + versionlen;
        result = if all_9s {
            Numbered::Longer
        } else {
            Numbered::SameLength
        };
        // 番号に 1 を足す (すべて 9 なら先頭に 0 を足してから)
        s.truncate(filelen);
        s.extend_from_slice(b".~");
        if all_9s {
            s.push(b'0');
        }
        s.extend_from_slice(&p[..versionlen]);
        let mut q = s.len();
        while s[q - 1] == b'9' {
            s[q - 1] = b'0';
            q -= 1;
        }
        s[q - 1] += 1;
        s.push(b'~');
    });
    result
}

/// gnulib の `check_extension`: `s` の最後の要素が長すぎれば、付けた部分を `~` 1 文字に置き換え、
/// それでも長すぎれば `~` の直前を削る。
fn check_extension(fs: &mut dyn BackupFs, dir: &[u8], s: &mut Vec<u8>, filelen: usize) {
    let base = last_component_offset(s);
    let baselen = base_len(&s[base..]);
    if baselen <= NAME_MAX_MINIMUM {
        return;
    }
    // gnulib は pathconf が成功したとき (errno が 0 のまま) に 1 を引く
    let baselen_max = match fs.name_max(dir) {
        NameMax::Limit(n) => usize::try_from(n.saturating_sub(1)).unwrap_or(usize::MAX),
        NameMax::Unlimited => NAME_MAX_MINIMUM,
        NameMax::Error => usize::MAX,
    };
    if baselen <= baselen_max {
        return;
    }
    let mut baselen = filelen - base;
    if baselen_max <= baselen {
        baselen = baselen_max.saturating_sub(1);
    }
    s.truncate(base + baselen);
    s.push(b'~');
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeFs {
        names: Vec<&'static str>,
        name_max: NameMax,
        dirs: Vec<Vec<u8>>,
    }

    impl BackupFs for FakeFs {
        fn for_each_name(&mut self, dir: &[u8], f: &mut dyn FnMut(&[u8])) {
            self.dirs.push(dir.to_vec());
            for n in &self.names {
                f(n.as_bytes());
            }
        }
        fn name_max(&mut self, _dir: &[u8]) -> NameMax {
            self.name_max
        }
    }

    fn fake(names: &[&'static str]) -> FakeFs {
        FakeFs {
            names: names.to_vec(),
            name_max: NameMax::Limit(255),
            dirs: Vec::new(),
        }
    }

    fn find(fs: &mut FakeFs, file: &str, t: BackupType, suffix: &str) -> String {
        String::from_utf8(find_backup_file_name(
            fs,
            file.as_bytes(),
            t,
            suffix.as_bytes(),
        ))
        .unwrap()
    }

    #[test]
    fn versions() {
        use BackupType::{Numbered, NumberedExisting, Simple};
        assert_eq!(get_version("c", None, false), Ok(NumberedExisting));
        assert_eq!(get_version("c", Some(b""), false), Ok(NumberedExisting));
        assert_eq!(get_version("c", Some(b"nu"), false), Ok(Numbered));
        assert_eq!(get_version("c", Some(b"ne"), false), Ok(Simple));
        assert_eq!(get_version("c", Some(b"o"), false), Ok(BackupType::None));
        assert!(get_version("c", Some(b"n"), false).is_err());
        assert_eq!(
            xget_version("c", Some(b""), Some(b"t"), false),
            Ok(Numbered)
        );
        assert_eq!(xget_version("c", None, None, false), Ok(NumberedExisting));
        assert_eq!(
            xget_version("c", Some(b"s"), Some(b"bad"), false),
            Ok(Simple)
        );
        let e = xget_version("c", None, Some(b"bad"), false).unwrap_err();
        assert!(e
            .0
            .starts_with("invalid argument 'bad' for '$VERSION_CONTROL'\n"));
    }

    #[test]
    fn suffixes() {
        assert_eq!(simple_backup_suffix(None, None), b"~");
        assert_eq!(simple_backup_suffix(Some(b".b"), Some(b".e")), b".b");
        assert_eq!(simple_backup_suffix(None, Some(b".e")), b".e");
        assert_eq!(simple_backup_suffix(Some(b""), Some(b".e")), b"~");
        assert_eq!(simple_backup_suffix(Some(b"a/b"), None), b"~");
        assert_eq!(simple_backup_suffix(Some(b"/b"), None), b"~");
        assert_eq!(simple_backup_suffix(Some(b"b/"), None), b"b/");
    }

    #[test]
    fn numbered() {
        use BackupType::*;
        let mut fs = fake(&[]);
        assert_eq!(find(&mut fs, "d/f", Numbered, "~"), "d/f.~1~");
        assert_eq!(fs.dirs, [b"d/.".to_vec()]);
        assert_eq!(find(&mut fs, "f", NumberedExisting, ".s"), "f.s");
        assert_eq!(find(&mut fs, "f", Simple, ".s"), "f.s");
        let mut fs = fake(&[
            "f.~1~", "f.~3~", "f.~2~", "f.~10x~", "f.~01~", "g.~20~", "f.~",
        ]);
        assert_eq!(find(&mut fs, "f", Numbered, "~"), "f.~4~");
        assert_eq!(find(&mut fs, "f", NumberedExisting, "~"), "f.~4~");
        let mut fs = fake(&["f.~9~", "f.~8~"]);
        assert_eq!(find(&mut fs, "f", Numbered, "~"), "f.~10~");
        let mut fs = fake(&["f.~99~", "f.~100~", "f.~7~"]);
        assert_eq!(find(&mut fs, "f", Numbered, "~"), "f.~101~");
        let mut fs = fake(&["f.~199~"]);
        assert_eq!(find(&mut fs, "f", Numbered, "~"), "f.~200~");
    }

    #[test]
    fn long_names() {
        use BackupType::{NumberedExisting, Simple};
        let mut fs = fake(&[]);
        let long = "x".repeat(254);
        // 番号付きが無い existing は単純な名前になり、長さを調べる。上限 255 から 1 を引いた 254 を
        // 超えるので `~` 1 文字に置き換え、さらに 1 文字削る
        let got = find(&mut fs, &long, NumberedExisting, "0");
        assert_eq!(got, format!("{}~", "x".repeat(253)));
        let got = find(&mut fs, &"x".repeat(250), NumberedExisting, "0123456789");
        assert_eq!(got, format!("{}~", "x".repeat(250)));
        let got = find(&mut fs, &"x".repeat(253), NumberedExisting, "0");
        assert_eq!(got, format!("{}0", "x".repeat(253)));
        // simple では切り詰めない (gnulib は接尾辞を付けるだけ)
        let got = find(&mut fs, &"x".repeat(253), Simple, "0123");
        assert_eq!(got, format!("{}0123", "x".repeat(253)));
        fs.name_max = NameMax::Error;
        let got = find(&mut fs, &long, NumberedExisting, "0");
        assert_eq!(got, format!("{long}0"));
        fs.name_max = NameMax::Unlimited;
        assert_eq!(
            find(&mut fs, "abcdefghijklmn", NumberedExisting, "~"),
            "abcdefghijklm~"
        );
        assert_eq!(
            find(&mut fs, "abcdefghijklm", NumberedExisting, "~"),
            "abcdefghijklm~"
        );
        assert_eq!(
            find(&mut fs, "abcdefghijklmn", Simple, "~"),
            "abcdefghijklmn~"
        );
    }
}
