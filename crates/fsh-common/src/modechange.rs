//! chmod 形式のモード (`644`・`u=rw,go-w`・`a+X` 等) の解析と適用。
//!
//! gnulib の modechange.c と同じ処理 (chmod・mkdir・mkfifo・mknod・install の `-m` 等で使う)。
//!
//! | この型の関数 | gnulib |
//! |---|---|
//! | [`ModeChange::compile`] | `mode_compile` |
//! | [`ModeChange::from_ref_mode`] | `mode_create_from_ref` (`stat` は呼び出し側で行う) |
//! | [`ModeChange::adjust`] | `mode_adjust (..., nullptr)` |
//! | [`ModeChange::adjust_with_bits`] | `mode_adjust (..., &pmode_bits)` |
//!
//! モードのビットは伝統的な 8 進の値 (`S_IRUSR` = 0o400 等) の `u32` で扱う (対応するすべての
//! プラットフォームで同じ値。`libc::mode_t` への変換は呼び出し側で行う)。プラットフォームに
//! 依存する処理は含まないため、Windows でも使える。
//!
//! umask は引数で受け取るだけで、読み書きしない (現在の値は [`crate::perm::umask`] で読む)。
//!
//! ```
//! use fsh_common::modechange::ModeChange;
//!
//! // mkfifo -m: a=rw (0o666) を起点に、umask 022 で適用する
//! let change = ModeChange::compile(b"u+x,go-w").unwrap();
//! assert_eq!(change.adjust(0o666, false, 0o022), 0o744);
//! // 不正なモード
//! assert!(ModeChange::compile(b"u=ry").is_none());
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
/// chmod で変えられるすべてのビット (`CHMOD_MODE_BITS`)。
pub const CHMOD_MODE_BITS: u32 = 0o7777;

/// 変更の演算子。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    /// `=`: 対象のビットを `value` にする。
    Equals,
    /// `+`: `value` のビットを加える。
    Add,
    /// `-`: `value` のビットを除く。
    Remove,
}

impl Op {
    fn from_byte(c: u8) -> Option<Op> {
        match c {
            b'=' => Some(Op::Equals),
            b'+' => Some(Op::Add),
            b'-' => Some(Op::Remove),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flag {
    /// 通常の変更。
    Ordinary,
    /// `X`: 既に実行ビットがあるか、ディレクトリなら実行ビットも変える。
    XIfAnyX,
    /// `u`・`g`・`o`: 既存の権限を他の 2 つへ写す。
    CopyExisting,
}

/// 1 つの変更 (gnulib の `struct mode_change`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Change {
    op: Op,
    flag: Flag,
    /// `u`・`g`・`o`・`a` で選んだビット (0 なら umask を適用する)。
    affected: u32,
    /// 加える・除くビット。
    value: u32,
    /// 明示されたビット。
    mentioned: u32,
}

/// 解析済みのモードの変更の列 (gnulib の `mode_compile` の戻り値の `struct mode_change` の配列)。
///
/// 一度解析すれば、[`ModeChange::adjust`] で何度でも (ファイルごとに) 適用できる。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModeChange(Vec<Change>);

/// `=ddd` 形式の変更を 1 つだけ持つ列を作る (gnulib の `make_node_op_equals`)。
fn op_equals(new_mode: u32, mentioned: u32) -> ModeChange {
    ModeChange(vec![Change {
        op: Op::Equals,
        flag: Flag::Ordinary,
        affected: CHMOD_MODE_BITS,
        value: new_mode,
        mentioned,
    }])
}

/// 8 進数字 (`'0'`〜`'7'`) かどうか。
fn is_octal(c: Option<&u8>) -> bool {
    matches!(c, Some(b'0'..=b'7'))
}

impl ModeChange {
    /// モードの文字列を解析する (gnulib の `mode_compile`)。不正なら `None`。
    ///
    /// 8 進数 (`0`〜`7777`) か、`[ugoa]*([-+=]([rwxXst]*|[ugo]))+|[-+=][0-7]+` を `,` で
    /// 区切って並べた記号形式を受け付ける。gnulib と同じく、`None` の理由 (構文の誤り・
    /// 8 進数が 07777 を超える) は区別しない (呼び出し側が `invalid mode` 等を表示する)。
    ///
    /// 4 桁以下の 8 進数 (`755` 等) は、ディレクトリに適用したときに set-user-ID・set-group-ID を
    /// 保つ (`dir` が真の [`ModeChange::adjust`] を参照)。5 桁以上 (`00755`) なら消す。
    pub fn compile(s: &[u8]) -> Option<ModeChange> {
        if is_octal(s.first()) {
            let mut octal = 0u32;
            let mut i = 0;
            while is_octal(s.get(i)) {
                octal = 8 * octal + u32::from(s[i] - b'0');
                i += 1;
                if octal > CHMOD_MODE_BITS {
                    return None;
                }
            }
            if i != s.len() {
                return None;
            }
            // 5 桁未満なら、明示していない set-user-ID・set-group-ID は保つ (ディレクトリ用)
            let mentioned = if i < 5 {
                (octal & (S_ISUID | S_ISGID)) | S_ISVTX | S_IRWXUGO
            } else {
                CHMOD_MODE_BITS
            };
            return Some(op_equals(octal, mentioned));
        }

        let mut changes = Vec::new();
        let mut p = 0;
        loop {
            // 対象のビット
            let mut affected = 0;
            loop {
                match s.get(p) {
                    Some(b'u') => affected |= S_ISUID | S_IRWXU,
                    Some(b'g') => affected |= S_ISGID | S_IRWXG,
                    Some(b'o') => affected |= S_ISVTX | S_IRWXO,
                    Some(b'a') => affected |= CHMOD_MODE_BITS,
                    Some(c) if Op::from_byte(*c).is_some() => break,
                    _ => return None,
                }
                p += 1;
            }
            loop {
                let Some(op) = Op::from_byte(s[p]) else {
                    unreachable!("直前に演算子であることを確かめている")
                };
                p += 1;
                let mut mentioned = 0;
                let mut flag = Flag::CopyExisting;
                let value;
                match s.get(p) {
                    Some(b'0'..=b'7') => {
                        let mut octal = 0u32;
                        while is_octal(s.get(p)) {
                            octal = 8 * octal + u32::from(s[p] - b'0');
                            p += 1;
                            if octal > CHMOD_MODE_BITS {
                                return None;
                            }
                        }
                        if affected != 0 || !matches!(s.get(p), None | Some(b',')) {
                            return None;
                        }
                        affected = CHMOD_MODE_BITS;
                        mentioned = CHMOD_MODE_BITS;
                        value = octal;
                        flag = Flag::Ordinary;
                    }
                    Some(b'u') => {
                        value = S_IRWXU;
                        p += 1;
                    }
                    Some(b'g') => {
                        value = S_IRWXG;
                        p += 1;
                    }
                    Some(b'o') => {
                        value = S_IRWXO;
                        p += 1;
                    }
                    _ => {
                        let mut v = 0;
                        flag = Flag::Ordinary;
                        loop {
                            match s.get(p) {
                                Some(b'r') => v |= S_IRUGO,
                                Some(b'w') => v |= S_IWUGO,
                                Some(b'x') => v |= S_IXUGO,
                                Some(b'X') => flag = Flag::XIfAnyX,
                                Some(b's') => v |= S_ISUID | S_ISGID,
                                Some(b't') => v |= S_ISVTX,
                                _ => break,
                            }
                            p += 1;
                        }
                        value = v;
                    }
                }
                let mentioned = if mentioned != 0 {
                    mentioned
                } else if affected != 0 {
                    affected & value
                } else {
                    value
                };
                changes.push(Change {
                    op,
                    flag,
                    affected,
                    value,
                    mentioned,
                });
                if !s.get(p).is_some_and(|&c| Op::from_byte(c).is_some()) {
                    break;
                }
            }
            if s.get(p) != Some(&b',') {
                break;
            }
            p += 1;
        }
        if p == s.len() {
            Some(ModeChange(changes))
        } else {
            None
        }
    }

    /// 参照するファイルのモード `mode` と同じにする変更 (gnulib の `mode_create_from_ref`)。
    ///
    /// `mode` は参照するファイルの `stat` の `st_mode` (種類のビットを含んでもよい。適用時に
    /// [`CHMOD_MODE_BITS`] の範囲だけが使われる)。gnulib は名前を受け取って `stat` するが、
    /// ここでは `stat` の結果を受け取る (エラーの表示は呼び出し側で行う)。chmod の `--reference` 用。
    ///
    /// 適用の結果は `dir`・`umask` によらず `mode & CHMOD_MODE_BITS` になる。
    #[must_use]
    pub fn from_ref_mode(mode: u32) -> ModeChange {
        op_equals(mode, CHMOD_MODE_BITS)
    }

    /// `old_mode` に変更を適用したモードを返す (gnulib の `mode_adjust` で `pmode_bits` が
    /// `NULL` の場合)。
    ///
    /// - `old_mode`: 変更前のモード。種類のビット (`S_IFDIR` 等) を含んでもよい (無視する)。
    ///   chmod では対象の `st_mode`、mkdir・mkfifo のように新しく作る場合は起点のモード
    ///   (mkdir は `S_IRWXUGO`、mkfifo は `0o666`、install は 0)。
    /// - `dir`: 対象がディレクトリかどうか (gnulib の `dir`)。真なら `X` は既存の実行ビットが
    ///   無くても実行ビットを変え、変更で明示していない set-user-ID・set-group-ID は保つ
    ///   (`chmod 755 dir` は set-group-ID を消さない。`chmod 00755 dir` は消す)。
    /// - `umask`: 対象 (`ugoa`) を省いた変更 (`+x`・`=rw` 等) にだけ適用するマスク
    ///   (gnulib の `umask_value`)。この関数は umask を読まない。chmod・mkdir は
    ///   [`crate::perm::umask`] で読んだ値を、install は 0 を渡す。
    ///
    /// 戻り値はモードのビット ([`CHMOD_MODE_BITS`] の範囲) だけを含む。
    #[must_use]
    pub fn adjust(&self, old_mode: u32, dir: bool, umask: u32) -> u32 {
        self.adjust_with_bits(old_mode, dir, umask).0
    }

    /// [`ModeChange::adjust`] に加えて、変更が影響するビットの集合 (gnulib の `mode_adjust` の
    /// `*pmode_bits`) も返す。戻り値は `(新しいモード, pmode_bits)`。引数は
    /// [`ModeChange::adjust`] と同じ。
    ///
    /// chmod が「指定どおりにならなかったビット」を診断する (umask で落ちたビットの警告) のと、
    /// mkdir・install がディレクトリの作成後に chmod し直す必要があるかを判断するのに使う。
    #[must_use]
    pub fn adjust_with_bits(&self, old_mode: u32, dir: bool, umask: u32) -> (u32, u32) {
        let mut new_mode = old_mode & CHMOD_MODE_BITS;
        let mut mode_bits = 0;
        for c in &self.0 {
            let affected = c.affected;
            let omit_change = (if dir { S_ISUID | S_ISGID } else { 0 }) & !c.mentioned;
            let mut value = c.value;
            match c.flag {
                Flag::Ordinary => {}
                Flag::CopyExisting => {
                    value &= new_mode;
                    value |= (if value & S_IRUGO != 0 { S_IRUGO } else { 0 })
                        | (if value & S_IWUGO != 0 { S_IWUGO } else { 0 })
                        | (if value & S_IXUGO != 0 { S_IXUGO } else { 0 });
                }
                Flag::XIfAnyX => {
                    if new_mode & S_IXUGO != 0 || dir {
                        value |= S_IXUGO;
                    }
                }
            }
            value &= (if affected != 0 { affected } else { !umask }) & !omit_change;
            match c.op {
                Op::Equals => {
                    let preserved = (if affected != 0 { !affected } else { 0 }) | omit_change;
                    mode_bits |= CHMOD_MODE_BITS & !preserved;
                    new_mode = (new_mode & preserved) | value;
                }
                Op::Add => {
                    mode_bits |= value;
                    new_mode |= value;
                }
                Op::Remove => {
                    mode_bits |= value;
                    new_mode &= !value;
                }
            }
        }
        (new_mode, mode_bits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 通常のファイル (`a=rw` から) に umask 022 で適用した結果。
    fn file_mode(s: &str) -> Option<u32> {
        ModeChange::compile(s.as_bytes()).map(|c| c.adjust(0o666, false, 0o022))
    }

    #[test]
    fn octal() {
        assert_eq!(file_mode("644"), Some(0o644));
        assert_eq!(file_mode("0"), Some(0));
        assert_eq!(file_mode("7777"), Some(0o7777));
        assert_eq!(file_mode("00000644"), Some(0o644));
        assert_eq!(file_mode("1777"), Some(0o1777));
        assert_eq!(file_mode("10000"), None);
        assert_eq!(file_mode("8"), None);
        assert_eq!(file_mode("64x"), None);
        assert_eq!(file_mode("-0"), Some(0o666));
    }

    #[test]
    fn symbolic() {
        assert_eq!(file_mode("u=rwx"), Some(0o766));
        assert_eq!(file_mode("a=r"), Some(0o444));
        assert_eq!(file_mode("=rw"), Some(0o644));
        assert_eq!(file_mode("+x"), Some(0o777));
        assert_eq!(file_mode("-w"), Some(0o466));
        assert_eq!(file_mode("go-w"), Some(0o644));
        assert_eq!(file_mode("u=rw,g=r,o="), Some(0o640));
        assert_eq!(file_mode("o=u"), Some(0o666));
        assert_eq!(file_mode("u-w,g=u"), Some(0o446));
        assert_eq!(file_mode("a+X"), Some(0o666));
        assert_eq!(file_mode("u+x,a+X"), Some(0o777));
        assert_eq!(file_mode("u+s"), Some(0o4666));
        assert_eq!(file_mode("+t"), Some(0o1666));
        assert_eq!(file_mode("=644"), Some(0o644));
        assert_eq!(file_mode("u=r-w+x"), Some(0o566));
        assert_eq!(file_mode("u="), Some(0o066));
        assert_eq!(file_mode("="), Some(0));
        assert_eq!(file_mode(""), None);
        assert_eq!(file_mode("u"), None);
        assert_eq!(file_mode("u=644"), None);
        assert_eq!(file_mode("=644x"), None);
        assert_eq!(file_mode("u=r,"), None);
        assert_eq!(file_mode(",u=r"), None);
        assert_eq!(file_mode("u=ry"), None);
        assert_eq!(file_mode("u=ug"), None);
    }

    #[test]
    fn directory() {
        let c = ModeChange::compile(b"a+X").unwrap();
        assert_eq!(c.adjust(0o644, true, 0o022), 0o755);
        let c = ModeChange::compile(b"755").unwrap();
        assert_eq!(c.adjust(0o2700, true, 0), 0o2755);
        let c = ModeChange::compile(b"00755").unwrap();
        assert_eq!(c.adjust(0o2700, true, 0), 0o755);
    }

    #[test]
    fn mode_bits() {
        let bits = |s: &str, old: u32, dir: bool, umask: u32| {
            ModeChange::compile(s.as_bytes())
                .unwrap()
                .adjust_with_bits(old, dir, umask)
        };
        assert_eq!(bits("644", 0o777, false, 0), (0o644, 0o7777));
        // 5 桁未満の 8 進数は、ディレクトリの set-user-ID・set-group-ID に触れない
        assert_eq!(bits("755", 0o2700, true, 0), (0o2755, 0o1777));
        assert_eq!(bits("u+x", 0o644, false, 0), (0o744, 0o100));
        assert_eq!(bits("+w", 0o444, false, 0o022), (0o644, 0o200));
        assert_eq!(bits("go=", 0o755, false, 0), (0o700, 0o3077));
        assert_eq!(bits("a-x", 0o644, false, 0), (0o644, 0o111));
        assert_eq!(bits("o=u", 0o640, false, 0), (0o646, 0o1007));
        assert_eq!(bits("=", 0o644, false, 0o022), (0, 0o7777));
    }

    #[test]
    fn from_ref_mode() {
        // 種類のビット (S_IFREG) は無視する
        let c = ModeChange::from_ref_mode(0o100_640);
        assert_eq!(c.adjust_with_bits(0o4777, false, 0o077), (0o640, 0o7777));
        assert_eq!(c.adjust(0o2755, true, 0), 0o640);
    }
}
