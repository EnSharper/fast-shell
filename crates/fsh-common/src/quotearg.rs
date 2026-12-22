//! gnulib の `quotearg` の全方式 (`quotearg_buffer_restyled` の移植)。
//!
//! ls のファイル名の表示 (`--quoting-style`・`QUOTING_STYLE`)、stat の `%N`、エラーメッセージの
//! ファイル名 ([`crate::quote`] の `quote`・`quotef`・`quoteaf`) に使う。
//!
//! - フラグは 0。`set_char_quoting` で加えた文字 (`quote_these_too`。ls.c の
//!   `filename_quoting_options`・`dirname_quoting_options` や `quotef` の `:`) を扱う。
//! - マルチバイトの判定は UTF-8 のロケールのときだけ行い、それ以外は 1 バイトずつ (C ロケールの
//!   `isprint`) 判定する。UTF-8 の文字の表示可否は近似 (C1 制御文字・行/段落区切り・非文字を
//!   除き、未割り当てのコードポイントは表示できるものとする)。
//! - gnulib の癖も再現する: `shell-always`・`shell-escape-always` で `'` を含む (C 形式にできない)
//!   名前は、gnulib は一度走査してから書き直すが、書き直すときに走査の終わりの状態
//!   (`$'...'` の途中か) を引き継ぐ。そのため名前がエスケープした文字で終わると、書き直した結果の
//!   先頭に余分な `''` が付く (`x'y⏎` は `'''x'\''y'$'\n'`) か、先頭のエスケープの前の `'$'` が
//!   抜ける (`⏎x'y⏎` は `'\n''x'\''y'$'\n'`)。gnulib の呼び出し元 (`quotearg_buffer`・
//!   `quotearg_n_options`) が空でないバッファを渡す場合の動作で、coreutils の ls・stat・エラー
//!   メッセージはすべてこれに当たる (空のバッファで長さだけを数える `quotearg_alloc` は当たらない)。

/// 引用の方式 (gnulib の `enum quoting_style`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuotingStyle {
    Literal,
    Shell,
    ShellAlways,
    ShellEscape,
    ShellEscapeAlways,
    C,
    CMaybe,
    Escape,
    Locale,
    CLocale,
}

impl QuotingStyle {
    /// 引用が要らない名前にも外側の引用符を付ける方式か。
    pub fn always_quotes(self) -> bool {
        matches!(
            self,
            QuotingStyle::ShellAlways
                | QuotingStyle::ShellEscapeAlways
                | QuotingStyle::C
                | QuotingStyle::Locale
                | QuotingStyle::CLocale
        )
    }
}

/// `QUOTING_STYLE` に書ける名前 (gnulib の `quoting_style_args` と同じ順)。
pub const QUOTING_STYLE_ARGS: &[(&str, QuotingStyle)] = &[
    ("literal", QuotingStyle::Literal),
    ("shell", QuotingStyle::Shell),
    ("shell-always", QuotingStyle::ShellAlways),
    ("shell-escape", QuotingStyle::ShellEscape),
    ("shell-escape-always", QuotingStyle::ShellEscapeAlways),
    ("c", QuotingStyle::C),
    ("c-maybe", QuotingStyle::CMaybe),
    ("escape", QuotingStyle::Escape),
    ("locale", QuotingStyle::Locale),
    ("clocale", QuotingStyle::CLocale),
];

/// `arg` を `style` で引用する (`quotearg_style`)。`utf8` はロケールの文字コードが UTF-8 か。
pub fn quotearg(arg: &[u8], style: QuotingStyle, utf8: bool) -> Vec<u8> {
    let mut out = Vec::new();
    quotearg_buffer(&mut out, arg, style, &[], utf8);
    out
}

/// どの方式でも引用やエスケープが要らない文字 (英数字と、シェルで特別な意味を持たない ASCII の記号)。
/// `:` も当たるが、`quotef` やディレクトリの見出しで引用の対象に加えられるので含めない。
static PLAIN: [bool; 256] = {
    let mut t = [false; 256];
    let mut i = 0;
    while i < 256 {
        let c = i as u8;
        t[i] = c.is_ascii_alphanumeric()
            || matches!(c, b'%' | b'+' | b',' | b'-' | b'.' | b'/' | b']' | b'_');
        i += 1;
    }
    t
};

/// `arg` が、外側の引用符を必ず付ける方式 ([`QuotingStyle::always_quotes`]) を除くどの方式でも
/// そのまま表示される普通の名前か (偽でも、そのまま表示されることはある)。
///
/// 真なら、どのロケールでも表示幅は `arg.len()`。
#[inline]
pub fn is_plain(arg: &[u8]) -> bool {
    !arg.is_empty() && arg.iter().all(|&b| PLAIN[usize::from(b)])
}

/// `arg` を `style` で引用して `out` の末尾に加える (`quotearg_buffer`)。`these_too` は
/// `set_char_quoting` で引用の対象に加えた文字。
pub fn quotearg_buffer(
    out: &mut Vec<u8>,
    arg: &[u8],
    style: QuotingStyle,
    these_too: &[u8],
    utf8: bool,
) {
    // ほとんどの名前は引用が要らないので、1 文字ずつ調べる処理の前に判定する
    if !style.always_quotes() && is_plain(arg) && !these_too.iter().any(|&b| PLAIN[usize::from(b)])
    {
        out.extend_from_slice(arg);
        return;
    }
    restyled(out, arg, style, these_too, false, utf8);
}

/// 処理の途中で使う方式 (gnulib が内部で書き換える `quoting_style` の値)。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Internal {
    Literal,
    ShellAlways,
    C,
    Escape,
    Locale,
}

/// 外側の引用符を省けないと分かったときの、やり直しの指示 (`force_outer_quoting_style`)。
struct ForceOuter;

fn restyled(
    out: &mut Vec<u8>,
    arg: &[u8],
    style: QuotingStyle,
    these_too: &[u8],
    elide: bool,
    utf8: bool,
) {
    let start = out.len();
    match restyled_inner(out, arg, style, these_too, elide, utf8) {
        Ok(()) => {}
        Err(ForceOuter) => {
            out.truncate(start);
            // `shell` 系は外側の引用符を付けてやり直す (gnulib と同じ)
            let style = match style {
                QuotingStyle::ShellEscape => QuotingStyle::ShellEscapeAlways,
                QuotingStyle::Shell => QuotingStyle::ShellAlways,
                QuotingStyle::CMaybe => QuotingStyle::C,
                s => s,
            };
            // gnulib と同じく `quote_these_too` は使わない (外側の引用符で十分)
            restyled(out, arg, style, &[], false, utf8);
        }
    }
}

/// 1 文字ぶんのバイト列を取り出す (`mbrtoc32` の結果)。
enum Mb {
    /// 長さと表示できるか。
    Char(usize, bool),
    /// 不正なバイト (`(size_t) -1`)。
    Invalid,
    /// 末尾で途切れた (`(size_t) -2`)。
    Incomplete,
}

fn decode(s: &[u8]) -> Mb {
    let len = match s[0] {
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return Mb::Invalid,
    };
    let avail = &s[..len.min(s.len())];
    match std::str::from_utf8(avail) {
        Ok(t) => {
            let c = t.chars().next().map_or(0, u32::from);
            let printable = !(matches!(c, 0x80..=0x9f | 0x2028 | 0x2029 | 0xfdd0..=0xfdef)
                || c & 0xfffe == 0xfffe);
            Mb::Char(len, printable)
        }
        Err(e) if e.error_len().is_none() => Mb::Incomplete,
        Err(_) => Mb::Invalid,
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "gnulib の quotearg_buffer_restyled の構造をそのまま移植している"
)]
fn restyled_inner(
    out: &mut Vec<u8>,
    arg: &[u8],
    style: QuotingStyle,
    these_too: &[u8],
    elide_in: bool,
    utf8: bool,
) -> Result<(), ForceOuter> {
    let left_q: &[u8] = if utf8 {
        "\u{2018}".as_bytes()
    } else if style == QuotingStyle::CLocale {
        b"\""
    } else {
        b"'"
    };
    let right_q: &[u8] = if utf8 {
        "\u{2019}".as_bytes()
    } else if style == QuotingStyle::CLocale {
        b"\""
    } else {
        b"'"
    };

    let mut elide = elide_in;
    let mut backslash_escapes = false;
    let quote_string: &[u8];
    let qs: Internal;
    match style {
        QuotingStyle::CMaybe | QuotingStyle::C => {
            if style == QuotingStyle::CMaybe {
                elide = true;
            }
            if !elide {
                out.push(b'"');
            }
            backslash_escapes = true;
            quote_string = b"\"";
            qs = Internal::C;
        }
        QuotingStyle::Escape => {
            backslash_escapes = true;
            elide = false;
            quote_string = b"";
            qs = Internal::Escape;
        }
        QuotingStyle::Locale | QuotingStyle::CLocale => {
            if !elide {
                out.extend_from_slice(left_q);
            }
            backslash_escapes = true;
            quote_string = right_q;
            qs = Internal::Locale;
        }
        QuotingStyle::ShellEscape
        | QuotingStyle::Shell
        | QuotingStyle::ShellEscapeAlways
        | QuotingStyle::ShellAlways => {
            if style == QuotingStyle::ShellEscape {
                backslash_escapes = true;
            }
            if matches!(style, QuotingStyle::ShellEscape | QuotingStyle::Shell) {
                elide = true;
            }
            if matches!(
                style,
                QuotingStyle::ShellEscape | QuotingStyle::Shell | QuotingStyle::ShellEscapeAlways
            ) && !elide
            {
                backslash_escapes = true;
            }
            if !elide {
                out.push(b'\'');
            }
            quote_string = b"'";
            qs = Internal::ShellAlways;
        }
        QuotingStyle::Literal => {
            elide = false;
            quote_string = b"";
            qs = Internal::Literal;
        }
    }
    let shell = qs == Internal::ShellAlways;

    let mut pending_shell_escape_end = false;
    let mut encountered_single_quote = false;
    let mut all_compat = true;
    let start_len = out.len();

    // START_ESC / END_ESC
    macro_rules! start_esc {
        ($escaping:ident) => {{
            if elide {
                return Err(ForceOuter);
            }
            $escaping = true;
            if shell && !pending_shell_escape_end {
                out.extend_from_slice(b"'$'");
                pending_shell_escape_end = true;
            }
            out.push(b'\\');
        }};
    }
    macro_rules! end_esc {
        ($escaping:ident) => {{
            if pending_shell_escape_end && !$escaping {
                out.extend_from_slice(b"''");
                pending_shell_escape_end = false;
            }
        }};
    }

    let n = arg.len();
    // gnulib の書き直し (`goto process_input`) をしたか
    let mut rescanned = false;
    'process_input: loop {
        let mut i = 0;
        while i < n {
            let mut c = arg[i];
            let mut is_right_quote = false;
            let mut escaping = false;
            let mut compat = false;

            if backslash_escapes
                && !shell
                && !quote_string.is_empty()
                && arg[i..].starts_with(quote_string)
            {
                if elide {
                    return Err(ForceOuter);
                }
                is_right_quote = true;
            }

            // 0: そのまま格納、1: エスケープして格納 (store_escape)
            let mut action = 0;
            match c {
                0 => {
                    if backslash_escapes {
                        start_esc!(escaping);
                        if !shell && i + 1 < n && arg[i + 1].is_ascii_digit() {
                            out.extend_from_slice(b"00");
                        }
                        c = b'0';
                    }
                }
                b'?' => {
                    if shell && elide {
                        return Err(ForceOuter);
                    }
                }
                0x07 | 0x08 | 0x0c | b'\n' | b'\r' | b'\t' | 0x0b | b'\\' => {
                    let esc = match c {
                        0x07 => b'a',
                        0x08 => b'b',
                        0x0c => b'f',
                        b'\n' => b'n',
                        b'\r' => b'r',
                        b'\t' => b't',
                        0x0b => b'v',
                        _ => b'\\',
                    };
                    let c_and_shell = matches!(c, b'\n' | b'\r' | b'\t');
                    let mut to_escape = true;
                    if c == b'\\' {
                        if shell {
                            if elide {
                                return Err(ForceOuter);
                            }
                            to_escape = false;
                        } else if backslash_escapes && elide && !quote_string.is_empty() {
                            to_escape = false;
                        }
                    }
                    if to_escape {
                        if (c_and_shell || c == b'\\') && shell && elide {
                            return Err(ForceOuter);
                        }
                        if backslash_escapes {
                            c = esc;
                            action = 1;
                        }
                    }
                }
                b'{' | b'}' | b'#' | b'~' | b' ' | b'!' | b'"' | b'$' | b'&' | b'(' | b')'
                | b'*' | b';' | b'<' | b'=' | b'>' | b'[' | b'^' | b'`' | b'|' => {
                    let special = match c {
                        b'{' | b'}' => n == 1 && i == 0,
                        b'#' | b'~' => i == 0,
                        _ => true,
                    };
                    if special {
                        if matches!(c, b'{' | b'}' | b'#' | b'~' | b' ') {
                            compat = true;
                        }
                        if shell && elide {
                            return Err(ForceOuter);
                        }
                    }
                }
                b'\'' => {
                    encountered_single_quote = true;
                    compat = true;
                    if shell {
                        if elide {
                            return Err(ForceOuter);
                        }
                        out.extend_from_slice(b"'\\'");
                        pending_shell_escape_end = false;
                    }
                }
                b'%'
                | b'+'
                | b','
                | b'-'
                | b'.'
                | b'/'
                | b'0'..=b'9'
                | b':'
                | b'A'..=b'Z'
                | b']'
                | b'_'
                | b'a'..=b'z' => {
                    compat = true;
                }
                _ => {
                    let (m, printable) = if !utf8 {
                        (1, (0x20..0x7f).contains(&c))
                    } else {
                        match decode(&arg[i..]) {
                            // UTF-8 の 2 バイト目以降に ASCII は現れないため、gnulib の古いシェル向けの
                            // 回避策 (2 バイト目の `[\^`|`) は不要
                            Mb::Char(len, p) => (len, p),
                            Mb::Invalid => (0, false),
                            Mb::Incomplete => (n - i, false),
                        }
                    };
                    // C ロケールの制御文字 (0x01〜0x1f・0x7f) と、UTF-8 の 1 バイトの ASCII 制御文字
                    let (m, printable) = if utf8 && c < 0x80 {
                        (1, (0x20..0x7f).contains(&c))
                    } else {
                        (m, printable)
                    };
                    compat = printable;
                    if 1 < m || (backslash_escapes && !printable) {
                        let ilim = i + m;
                        loop {
                            if backslash_escapes && !printable {
                                start_esc!(escaping);
                                out.push(b'0' + (c >> 6));
                                out.push(b'0' + ((c >> 3) & 7));
                                c = b'0' + (c & 7);
                            } else if is_right_quote {
                                out.push(b'\\');
                                is_right_quote = false;
                            }
                            if ilim <= i + 1 {
                                break;
                            }
                            end_esc!(escaping);
                            out.push(c);
                            i += 1;
                            c = arg[i];
                        }
                        action = 2;
                    }
                }
            }

            if action == 0
                && (is_right_quote
                    || (((backslash_escapes && !shell) || elide) && these_too.contains(&c)))
            {
                action = 1;
            }
            if action == 1 {
                start_esc!(escaping);
            }
            end_esc!(escaping);
            out.push(c);
            if !compat {
                all_compat = false;
            }
            i += 1;
        }

        // gnulib は `'` を見つけると書き込みをやめて走査だけを続け、C 形式にできなければ書き直す。
        // 書き直しでは `pending_shell_escape_end` を戻さないので、走査の終わりの状態から始まる
        if shell && !elide && encountered_single_quote && !all_compat && !rescanned {
            rescanned = true;
            if pending_shell_escape_end {
                out.truncate(start_len);
                continue 'process_input;
            }
        }
        break;
    }

    if out.len() == start_len && shell && elide {
        return Err(ForceOuter);
    }

    // `'` を含み、ほかに C 形式と共通でない文字が無ければ C 形式 ("...") にする
    // (gnulib は一度走査してから書き直すが、結果は同じ)
    if shell && !elide && encountered_single_quote && all_compat {
        out.truncate(start_len - 1);
        return restyled_inner(out, arg, QuotingStyle::C, these_too, false, utf8);
    }

    if !elide {
        out.extend_from_slice(quote_string);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(s: &[u8], style: QuotingStyle) -> String {
        String::from_utf8(quotearg(s, style, false)).unwrap()
    }

    #[test]
    fn styles() {
        use QuotingStyle::*;
        assert_eq!(q(b"a b", Literal), "a b");
        assert_eq!(q(b"ab", Shell), "ab");
        assert_eq!(q(b"a b", Shell), "'a b'");
        assert_eq!(q(b"", Shell), "''");
        assert_eq!(q(b"ab", ShellAlways), "'ab'");
        assert_eq!(q(b"it's", ShellAlways), "\"it's\"");
        assert_eq!(q(b"it's\n", ShellAlways), "'it'\\''s\n'");
        assert_eq!(q(b"a\nb", ShellEscape), "'a'$'\\n''b'");
        assert_eq!(q(b"a\nb", Shell), "'a\nb'");
        assert_eq!(q(b"ab", ShellEscapeAlways), "'ab'");
        assert_eq!(q(b"a\"b\\", C), "\"a\\\"b\\\\\"");
        assert_eq!(q(b"ab", CMaybe), "ab");
        assert_eq!(q(b"a b", CMaybe), "a b");
        assert_eq!(q(b"a\"b", CMaybe), "\"a\\\"b\"");
        assert_eq!(q(b"a\x01 b", Escape), "a\\001 b");
        assert_eq!(q(b"a'b", Locale), "'a\\'b'");
        assert_eq!(q(b"a\"b", CLocale), "\"a\\\"b\"");
        assert_eq!(q(b"\xff", ShellEscapeAlways), "''$'\\377'");
        assert_eq!(q(b"a\x001", C), "\"a\\0001\"");
    }

    #[test]
    fn gnulib_rescan_quirk() {
        use QuotingStyle::*;
        // エスケープで終わる `'` を含む名前は、書き直しが `$'...'` の途中の状態から始まる
        assert_eq!(q(b"x'y\n", ShellEscapeAlways), "'''x'\\''y'$'\\n'");
        assert_eq!(q(b"x'y\n", ShellEscape), "'''x'\\''y'$'\\n'");
        assert_eq!(q(b"\nx'y\n", ShellEscapeAlways), "'\\n''x'\\''y'$'\\n'");
        assert_eq!(q(b"\n'", ShellEscapeAlways), "''$'\\n'\\'''");
        assert_eq!(q(b"'\x01", ShellEscapeAlways), "''\\'''$'\\001'");
        assert_eq!(q(b"\x01'\x01", ShellEscapeAlways), "'\\001'\\'''$'\\001'");
        assert_eq!(q(b"a b'c\t", ShellEscapeAlways), "'''a b'\\''c'$'\\t'");
        // 終わりがエスケープでなければ癖は出ない
        assert_eq!(q(b"a'b\x01c", ShellEscapeAlways), "'a'\\''b'$'\\001''c'");
        // `shell-always` はエスケープしないので出ない
        assert_eq!(q(b"x'y\n", ShellAlways), "'x'\\''y\n'");
        // ls の `quote_these_too` があっても同じ
        let mut out = Vec::new();
        quotearg_buffer(&mut out, b"x'y\n", ShellEscapeAlways, b":", false);
        assert_eq!(out, b"'''x'\\''y'$'\\n'");
    }

    #[test]
    fn utf8() {
        let q8 = |s: &str, style| String::from_utf8(quotearg(s.as_bytes(), style, true)).unwrap();
        assert_eq!(q8("é", QuotingStyle::ShellEscape), "é");
        assert_eq!(
            q8("a\u{2019}b", QuotingStyle::Locale),
            "\u{2018}a\\\u{2019}b\u{2019}"
        );
        assert_eq!(
            String::from_utf8(quotearg(b"\xc3", QuotingStyle::C, true)).unwrap(),
            "\"\\303\""
        );
    }

    /// 普通の名前の近道は、1 文字ずつ調べる処理と同じ結果になる。
    #[test]
    fn plain_shortcut() {
        for c in 1..=255u8 {
            for name in [vec![c], vec![b'a', c], vec![c, b'a'], vec![b'-', c, b'9']] {
                for &(_, style) in QUOTING_STYLE_ARGS {
                    for these_too in [&b""[..], b":", b" *=>@|"] {
                        for utf8 in [false, true] {
                            let (mut fast, mut slow) = (Vec::new(), Vec::new());
                            quotearg_buffer(&mut fast, &name, style, these_too, utf8);
                            restyled(&mut slow, &name, style, these_too, false, utf8);
                            assert_eq!(fast, slow);
                            if is_plain(&name) && !style.always_quotes() {
                                assert_eq!(slow, name);
                            }
                        }
                    }
                }
            }
        }
        assert!(!is_plain(b""));
        assert_eq!(quotearg(b"", QuotingStyle::ShellEscape, true), b"''");
    }
}
