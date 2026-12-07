//! ファイルのモードの文字列化 (`-rw-r--r--` 等) と、ファイルの種類の定数。
//!
//! gnulib の filemode.c の移植 (chmod の `-c`/`-v` と警告、ls の `-l`、stat の `%A` 等で使う)。
//!
//! | この関数 | gnulib |
//! |---|---|
//! | [`ftypelet`] | `ftypelet` (filemode.c の static 関数) |
//! | [`strmode`] | `strmode` |
//! | [`filemodestring`] | `filemodestring` |
//! | [`strmode_perms`] | `strmode` の結果の 1〜9 文字目 (chmod.c が `perms[10] = '\0'` として `perms + 1` を出す箇所) |
//!
//! モードは POSIX の伝統的な値 (`S_IFREG` = 0o100000、`S_IRUSR` = 0o400 等) の `u32` で扱う。
//! Linux・macOS ではどれも `st_mode` と同じ値なので、`MetadataExt::mode()` の値をそのまま
//! 渡せる。プラットフォームに依存する処理は含まないため、Windows でもビルド・利用できる
//! (Windows で使う場合は、呼び出し側が POSIX の値のモードを組み立てて渡す)。
//! 種類のビットの定数 (`S_IFDIR` 等) と権限のビットの定数 (`S_IRUSR`・`S_IRWXU`・`S_IXUGO`・`S_ISUID` 等) は
//! このモジュールに置いている ([`crate::modechange`] からも同じ名前で使える)。
//!
//! ```
//! use fsh_common::filemode::{strmode, strmode_perms, S_IFDIR, S_IFREG};
//!
//! assert_eq!(&strmode(S_IFREG | 0o644), b"-rw-r--r-- ");
//! assert_eq!(&strmode(S_IFDIR | 0o1777), b"drwxrwxrwt ");
//! // chmod -v の `mode of 'f' changed from 0644 (rw-r--r--) to ...` の括弧内
//! assert_eq!(&strmode_perms(0o4644), b"rwSr--r--");
//! ```

/// set-user-ID。
pub const S_ISUID: u32 = 0o4000;
/// set-group-ID。
pub const S_ISGID: u32 = 0o2000;
/// sticky ビット。
pub const S_ISVTX: u32 = 0o1000;
/// 所有者の読み書き実行。
pub const S_IRWXU: u32 = 0o700;
/// 所有者の読み込み。
pub const S_IRUSR: u32 = 0o400;
/// 所有者の書き込み。
pub const S_IWUSR: u32 = 0o200;
/// 所有者の実行 (検索)。
pub const S_IXUSR: u32 = 0o100;
/// グループの読み書き実行。
pub const S_IRWXG: u32 = 0o070;
/// グループの読み込み。
pub const S_IRGRP: u32 = 0o040;
/// グループの書き込み。
pub const S_IWGRP: u32 = 0o020;
/// グループの実行 (検索)。
pub const S_IXGRP: u32 = 0o010;
/// その他のユーザーの読み書き実行。
pub const S_IRWXO: u32 = 0o007;
/// その他のユーザーの読み込み。
pub const S_IROTH: u32 = 0o004;
/// その他のユーザーの書き込み。
pub const S_IWOTH: u32 = 0o002;
/// その他のユーザーの実行 (検索)。
pub const S_IXOTH: u32 = 0o001;
/// 全員の読み込み (gnulib の `S_IRUGO`。`S_IRUSR | S_IRGRP | S_IROTH`)。
pub const S_IRUGO: u32 = 0o444;
/// 全員の書き込み (gnulib の `S_IWUGO`。`S_IWUSR | S_IWGRP | S_IWOTH`)。
pub const S_IWUGO: u32 = 0o222;
/// 全員の実行 (gnulib の `S_IXUGO`。`S_IXUSR | S_IXGRP | S_IXOTH`)。
pub const S_IXUGO: u32 = 0o111;
/// 全員の読み書き実行 (`S_IRWXUGO`)。mkfifo・mknod の「権限のビットだけか」の検査等に使う。
pub const S_IRWXUGO: u32 = 0o777;
/// ファイルの種類のビットのマスク。
pub const S_IFMT: u32 = 0o170000;
/// ソケット。
pub const S_IFSOCK: u32 = 0o140000;
/// シンボリックリンク。
pub const S_IFLNK: u32 = 0o120000;
/// 通常のファイル。
pub const S_IFREG: u32 = 0o100000;
/// ブロックデバイス。
pub const S_IFBLK: u32 = 0o060000;
/// ディレクトリ。
pub const S_IFDIR: u32 = 0o040000;
/// キャラクタデバイス。
pub const S_IFCHR: u32 = 0o020000;
/// FIFO (名前付きパイプ)。
pub const S_IFIFO: u32 = 0o010000;
/// ホワイトアウト (4.4BSD・macOS の `S_IFWHT`)。
///
/// libc クレートは定義していないが、macOS の `<sys/stat.h>` では 0o160000。Linux・Windows には
/// この種類が無い。[`ftypelet`] が `'w'` を返すのは macOS 系のターゲットだけ。gnulib の
/// filemode.c の `strmode` は `#if ! HAVE_DECL_STRMODE` で囲まれており、macOS では libc の
/// BSD 由来の `strmode` (`S_IFWHT` を `w`、それ以外の未知の種類を `?` にする) が使われるため。
pub const S_IFWHT: u32 = 0o160000;

/// `S_ISREG`。
#[inline]
#[must_use]
pub const fn s_isreg(mode: u32) -> bool {
    mode & S_IFMT == S_IFREG
}

/// `S_ISDIR`。
#[inline]
#[must_use]
pub const fn s_isdir(mode: u32) -> bool {
    mode & S_IFMT == S_IFDIR
}

/// `S_ISBLK`。
#[inline]
#[must_use]
pub const fn s_isblk(mode: u32) -> bool {
    mode & S_IFMT == S_IFBLK
}

/// `S_ISCHR`。
#[inline]
#[must_use]
pub const fn s_ischr(mode: u32) -> bool {
    mode & S_IFMT == S_IFCHR
}

/// `S_ISLNK`。
#[inline]
#[must_use]
pub const fn s_islnk(mode: u32) -> bool {
    mode & S_IFMT == S_IFLNK
}

/// `S_ISFIFO`。
#[inline]
#[must_use]
pub const fn s_isfifo(mode: u32) -> bool {
    mode & S_IFMT == S_IFIFO
}

/// `S_ISSOCK`。
#[inline]
#[must_use]
pub const fn s_issock(mode: u32) -> bool {
    mode & S_IFMT == S_IFSOCK
}

/// `S_ISWHT`。macOS 系のターゲットでだけ真になりうる (gnulib の sys_stat.h は、`S_ISWHT` の
/// 無い Linux 等では常に偽にする。macOS では GNU も libc の BSD 由来の `strmode` を使い、
/// `S_IFWHT` を `w` にする。[`S_IFWHT`] を参照)。
#[inline]
#[must_use]
pub const fn s_iswht(mode: u32) -> bool {
    cfg!(target_vendor = "apple") && mode & S_IFMT == S_IFWHT
}

/// モードの種類を表す 1 文字 (gnulib の `ftypelet`)。
///
/// | 文字 | 種類 |
/// |---|---|
/// | `-` | 通常のファイル |
/// | `d` | ディレクトリ |
/// | `b` | ブロックデバイス |
/// | `c` | キャラクタデバイス |
/// | `l` | シンボリックリンク |
/// | `p` | FIFO |
/// | `s` | ソケット |
/// | `w` | ホワイトアウト (macOS 系のターゲットだけ。[`S_IFWHT`] を参照) |
/// | `?` | その他 |
///
/// gnulib の `ftypelet` にはほかに `C` (contiguous)・`D` (door。Solaris)・`m` (multiplexed。V7)・
/// `n` (network special。HP-UX)・`P` (port。Solaris) があるが、対応するプラットフォーム
/// (Linux・macOS・Windows) にはどれも無く、gnulib でも `S_ISCTG` 等が常に偽になるため `?` になる。
#[must_use]
pub const fn ftypelet(mode: u32) -> u8 {
    if s_isreg(mode) {
        b'-'
    } else if s_isdir(mode) {
        b'd'
    } else if s_isblk(mode) {
        b'b'
    } else if s_ischr(mode) {
        b'c'
    } else if s_islnk(mode) {
        b'l'
    } else if s_isfifo(mode) {
        b'p'
    } else if s_issock(mode) {
        b's'
    } else if s_iswht(mode) {
        b'w'
    } else {
        b'?'
    }
}

/// 読み込み・書き込みのビット `m` があれば `c`、無ければ `-`。
const fn bit(mode: u32, m: u32, c: u8) -> u8 {
    if mode & m != 0 {
        c
    } else {
        b'-'
    }
}

/// 実行のビットと特別なビット (setuid・setgid・sticky) から 1 文字を選ぶ。
const fn exec_char(mode: u32, x: u32, special: u32, set: u8, unset: u8) -> u8 {
    match (mode & special != 0, mode & x != 0) {
        (true, true) => set,
        (true, false) => unset,
        (false, true) => b'x',
        (false, false) => b'-',
    }
}

/// 権限の 9 文字 (`rwxr-xr-x` 等。[`strmode`] の 1〜9 文字目)。
///
/// 種類のビットは見ないので、`mode & CHMOD_MODE_BITS` を渡してもよい。setuid・setgid は
/// 実行のビットがあれば `s`、無ければ `S`、sticky は `t`・`T` になる。chmod の `-c`/`-v` の
/// `mode of 'f' changed from 0644 (rw-r--r--) to 0755 (rwxr-xr-x)` (chmod.c の `describe_change`)
/// と、`new permissions are %s, not %s` の警告の括弧内・文字列に使う。
#[must_use]
pub const fn strmode_perms(mode: u32) -> [u8; 9] {
    [
        bit(mode, S_IRUSR, b'r'),
        bit(mode, S_IWUSR, b'w'),
        exec_char(mode, S_IXUSR, S_ISUID, b's', b'S'),
        bit(mode, S_IRGRP, b'r'),
        bit(mode, S_IWGRP, b'w'),
        exec_char(mode, S_IXGRP, S_ISGID, b's', b'S'),
        bit(mode, S_IROTH, b'r'),
        bit(mode, S_IWOTH, b'w'),
        exec_char(mode, S_IXOTH, S_ISVTX, b't', b'T'),
    ]
}

/// ls 形式のモードの文字列 (gnulib の `strmode`)。
///
/// 1 文字目が種類 ([`ftypelet`])、続く 9 文字が権限 ([`strmode_perms`])、最後の 1 文字が空白の
/// 11 バイト (gnulib の末尾の NUL は含まない)。末尾の空白は 4.4BSD の `strmode` との互換のための
/// もの。ls (ls.c の `print_long_format`) は、一覧のどのファイルにも ACL・セキュリティ
/// コンテキストが無ければこれを取り除き、あるときは空白のまま残すか、`+` (ACL)・`.` (コンテキスト
/// のみ) に置き換える。stat の `%A` と chmod は取り除いて使う。
#[must_use]
pub const fn strmode(mode: u32) -> [u8; 11] {
    let p = strmode_perms(mode);
    [
        ftypelet(mode),
        p[0],
        p[1],
        p[2],
        p[3],
        p[4],
        p[5],
        p[6],
        p[7],
        p[8],
        b' ',
    ]
}

/// `stat` の結果のモードの文字列 (gnulib の `filemodestring`)。
///
/// gnulib は `strmode` の結果の 1 文字目を、セマフォ (`F`)・メッセージキュー (`Q`)・共有メモリ
/// (`S`)・typed memory object (`T`) で置き換える。これらを `stat` で判別できる (`S_TYPEISSEM` 等が
/// 定義されている) のは HP-UX・Solaris 等だけで、対応するプラットフォームでは常に偽になるため、
/// [`strmode`] と同じ結果になる。ls・stat の移植で gnulib と同じ名前の関数を使えるように置いている。
#[inline]
#[must_use]
pub const fn filemodestring(mode: u32) -> [u8; 11] {
    strmode(mode)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(mode: u32) -> String {
        String::from_utf8(strmode(mode).to_vec()).unwrap()
    }

    /// 種類の定数が POSIX の値どおりで、Unix では libc の値とも一致する。
    #[test]
    fn type_constants() {
        assert_eq!(
            [S_IFMT, S_IFSOCK, S_IFLNK, S_IFREG, S_IFBLK, S_IFDIR, S_IFCHR, S_IFIFO],
            [0o170000, 0o140000, 0o120000, 0o100000, 0o060000, 0o040000, 0o020000, 0o010000]
        );
        #[cfg(unix)]
        {
            #[allow(
                clippy::unnecessary_cast,
                reason = "mode_t は Linux では u32 (キャスト不要)、macOS では u16 で、expect が合わない"
            )]
            let libc_vals = [
                libc::S_IFMT as u32,
                libc::S_IFSOCK as u32,
                libc::S_IFLNK as u32,
                libc::S_IFREG as u32,
                libc::S_IFBLK as u32,
                libc::S_IFDIR as u32,
                libc::S_IFCHR as u32,
                libc::S_IFIFO as u32,
            ];
            assert_eq!(
                [S_IFMT, S_IFSOCK, S_IFLNK, S_IFREG, S_IFBLK, S_IFDIR, S_IFCHR, S_IFIFO],
                libc_vals
            );
        }
    }

    /// 権限の定数が POSIX の値どおりで、Unix では libc の値とも一致する。
    #[test]
    fn perm_constants() {
        use crate::modechange::CHMOD_MODE_BITS;
        let ours = [
            S_ISUID, S_ISGID, S_ISVTX, S_IRWXU, S_IRUSR, S_IWUSR, S_IXUSR, S_IRWXG, S_IRGRP,
            S_IWGRP, S_IXGRP, S_IRWXO, S_IROTH, S_IWOTH, S_IXOTH,
        ];
        assert_eq!(
            ours,
            [
                0o4000, 0o2000, 0o1000, 0o700, 0o400, 0o200, 0o100, 0o070, 0o040, 0o020, 0o010,
                0o007, 0o004, 0o002, 0o001
            ]
        );
        assert_eq!(S_IRUGO, S_IRUSR | S_IRGRP | S_IROTH);
        assert_eq!(S_IWUGO, S_IWUSR | S_IWGRP | S_IWOTH);
        assert_eq!(S_IXUGO, S_IXUSR | S_IXGRP | S_IXOTH);
        assert_eq!(S_IRWXUGO, S_IRWXU | S_IRWXG | S_IRWXO);
        assert_eq!(CHMOD_MODE_BITS, S_ISUID | S_ISGID | S_ISVTX | S_IRWXUGO);
        #[cfg(unix)]
        {
            #[allow(
                clippy::unnecessary_cast,
                reason = "mode_t は Linux では u32 (キャスト不要)、macOS では u16 で、expect が合わない"
            )]
            let libc_vals = [
                libc::S_ISUID as u32,
                libc::S_ISGID as u32,
                libc::S_ISVTX as u32,
                libc::S_IRWXU as u32,
                libc::S_IRUSR as u32,
                libc::S_IWUSR as u32,
                libc::S_IXUSR as u32,
                libc::S_IRWXG as u32,
                libc::S_IRGRP as u32,
                libc::S_IWGRP as u32,
                libc::S_IXGRP as u32,
                libc::S_IRWXO as u32,
                libc::S_IROTH as u32,
                libc::S_IWOTH as u32,
                libc::S_IXOTH as u32,
            ];
            assert_eq!(ours, libc_vals);
        }
    }

    /// 通常のファイルの主なモード。期待値は GNU coreutils 9.4 の `stat -c %A`・`ls -l` の出力。
    #[test]
    fn regular_file_modes() {
        let cases = [
            (0o0, "----------"),
            (0o644, "-rw-r--r--"),
            (0o755, "-rwxr-xr-x"),
            (0o4755, "-rwsr-xr-x"),
            (0o4644, "-rwSr--r--"),
            (0o2755, "-rwxr-sr-x"),
            (0o2644, "-rw-r-Sr--"),
            (0o1777, "-rwxrwxrwt"),
            (0o1776, "-rwxrwxrwT"),
            (0o7777, "-rwsrwsrwt"),
            (0o7000, "---S--S--T"),
            (0o777, "-rwxrwxrwx"),
            (0o700, "-rwx------"),
            (0o070, "----rwx---"),
            (0o007, "-------rwx"),
            (0o444, "-r--r--r--"),
            (0o222, "--w--w--w-"),
            (0o111, "---x--x--x"),
            (0o6711, "-rws--s--x"),
        ];
        for (perm, want) in cases {
            assert_eq!(s(S_IFREG | perm), format!("{want} "), "mode {perm:o}");
        }
    }

    /// 各種類。期待値は GNU coreutils 9.4 の `stat -c %A` の出力 (FIFO・デバイス・ソケット等を
    /// 作って確かめた)。
    #[test]
    fn file_types() {
        let cases = [
            (S_IFIFO | 0o1755, "prwxr-xr-t"),
            (S_IFCHR | 0o1755, "crwxr-xr-t"),
            (S_IFBLK | 0o1755, "brwxr-xr-t"),
            (S_IFDIR | 0o1755, "drwxr-xr-t"),
            (S_IFSOCK | 0o1755, "srwxr-xr-t"),
            (S_IFIFO | 0o4644, "prwSr--r--"),
            (S_IFCHR | 0o2601, "crw---S--x"),
            (S_IFDIR | 0o7000, "d--S--S--T"),
            (0o120777, "lrwxrwxrwx"), // stat -c %f: a1ff
            (0o141755, "srwxr-xr-t"), // stat -c %f: c3ed
            (S_IFBLK | 0o644, "brw-r--r--"),
            (S_IFCHR | 0o644, "crw-r--r--"),
            (S_IFDIR | 0o755, "drwxr-xr-x"),
            (S_IFLNK | 0o777, "lrwxrwxrwx"),
            (S_IFSOCK | 0o755, "srwxr-xr-x"),
        ];
        for (mode, want) in cases {
            assert_eq!(s(mode), format!("{want} "), "mode {mode:o}");
            assert_eq!(filemodestring(mode), strmode(mode));
        }
    }

    /// 対応するプラットフォームに無い種類は `?` (macOS のホワイトアウトだけ `w`)。
    #[test]
    fn unknown_types() {
        assert_eq!(s(0o644), "?rw-r--r-- ");
        assert_eq!(s(0o030644), "?rw-r--r-- ");
        assert_eq!(s(0o050644), "?rw-r--r-- ");
        assert_eq!(s(0o070644), "?rw-r--r-- ");
        assert_eq!(s(0o150644), "?rw-r--r-- ");
        assert_eq!(s(0o170644), "?rw-r--r-- ");
        let wht = if cfg!(target_vendor = "apple") {
            'w'
        } else {
            '?'
        };
        assert_eq!(s(S_IFWHT | 0o644), format!("{wht}rw-r--r-- "));
    }

    /// chmod -v の括弧内 (GNU 9.4 の `chmod -v 4644 f` が
    /// `mode of 'f' changed from 6711 (rws--s--x) to 4644 (rwSr--r--)` を出す)。
    #[test]
    fn perms_for_chmod() {
        assert_eq!(&strmode_perms(0o6711), b"rws--s--x");
        assert_eq!(&strmode_perms(0o4644), b"rwSr--r--");
        assert_eq!(&strmode_perms(S_IFREG | 0o4744), b"rwsr--r--");
        for mode in 0..=0o177777 {
            assert_eq!(strmode_perms(mode)[..], strmode(mode)[1..10]);
        }
    }
}
