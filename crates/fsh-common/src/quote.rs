//! エラーメッセージ等でファイル名を表示するときのクォート処理。
//!
//! GNU coreutils (gnulib の quotearg) の `shell-escape` 形式に合わせ、
//! シェルにそのまま貼り付けられる形でファイル名を表示する。
//!
//! - `a b` → `'a b'`
//! - `it's` → `"it's"`
//! - 改行を含む `a⏎b` → `'a'$'\n''b'`

use std::ffi::OsStr;

use crate::osstr;

/// クォートの方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// 必要な場合だけクォートする (gnulib の `quotef`)。`:` もクォート対象にする。
    IfNeeded,
    /// 常にクォートする (gnulib の `quoteaf`)。
    Always,
}

/// `name` をシェル形式でクォートする。
///
/// `utf8` が真なら UTF-8 として印字可能な非 ASCII 文字はそのまま残す。
/// 偽 (C ロケール) なら 0x80 以上のバイトはすべて `$'\ooo'` でエスケープする。
/// 戻り値は常に有効な UTF-8 になる。
pub fn shell_quote(name: &[u8], style: Style, utf8: bool) -> String {
    let units = split_units(name, utf8);
    let needs_quote = name.is_empty()
        || units.iter().enumerate().any(|(i, u)| match *u {
            Unit::Escape(_) => true,
            Unit::Text(t) => match t {
                [b'#' | b'~'] => i == 0,
                [b':'] => style == Style::IfNeeded,
                [c] => is_shell_special(*c),
                _ => false,
            },
        });
    if !needs_quote && style == Style::IfNeeded {
        return units_to_string(&units);
    }

    let has_single_quote = name.contains(&b'\'');
    let double_quote_ok = units.iter().all(|u| match *u {
        Unit::Escape(_) => false,
        Unit::Text(t) => !matches!(t, [b'!' | b'$' | b'"' | b'\\' | b'`']),
    });
    if has_single_quote && double_quote_ok {
        let mut out = String::with_capacity(name.len() + 2);
        out.push('"');
        out.push_str(&units_to_string(&units));
        out.push('"');
        return out;
    }

    // シングルクォートで囲み、制御文字等は '$'\n'' 形式 (一度閉じてエスケープ) で埋め込む
    #[derive(PartialEq)]
    enum State {
        InQuote,
        InEscape,
    }
    let mut out = String::with_capacity(name.len() + 2);
    out.push('\'');
    let mut state = State::InQuote;
    for u in &units {
        match *u {
            Unit::Escape(b) => {
                if state == State::InQuote {
                    out.push_str("'$'");
                }
                push_escape(&mut out, b);
                state = State::InEscape;
            }
            Unit::Text(t) => {
                if state == State::InEscape {
                    out.push_str("''");
                }
                if t == b"'" {
                    out.push_str("'\\''");
                } else {
                    // Text は検証済みの UTF-8 (または ASCII)
                    out.push_str(std::str::from_utf8(t).unwrap_or(""));
                }
                state = State::InQuote;
            }
        }
    }
    out.push('\'');
    out
}

/// [`shell_quote`] の `OsStr` 版。
pub fn shell_quote_os(name: &OsStr, style: Style, utf8: bool) -> String {
    shell_quote(&osstr::to_bytes(name), style, utf8)
}

/// ロケールに応じた引用符で囲む (gnulib の `quote`)。UTF-8 では ‘…’、それ以外は '…'。
pub fn locale_quote(s: &str, utf8: bool) -> String {
    locale_quote_bytes(s.as_bytes(), utf8)
}

/// [`locale_quote`] のバイト列版。制御文字等は C 言語形式 (`\n`, `\377`) で、
/// `\` と (C ロケールでは) `'` はバックスラッシュでエスケープする (gnulib と同じ)。
pub fn locale_quote_bytes(s: &[u8], utf8: bool) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push_str(if utf8 { "\u{2018}" } else { "'" });
    for unit in split_units(s, utf8) {
        match unit {
            Unit::Text(b"\\") => out.push_str("\\\\"),
            // 閉じ引用符と同じ文字はエスケープする
            Unit::Text(b"'") if !utf8 => out.push_str("\\'"),
            Unit::Text(t) if utf8 && t == "\u{2019}".as_bytes() => out.push_str("\\\u{2019}"),
            Unit::Text(t) => out.push_str(std::str::from_utf8(t).unwrap_or("")),
            Unit::Escape(b) => push_escape(&mut out, b),
        }
    }
    out.push_str(if utf8 { "\u{2019}" } else { "'" });
    out
}

/// クォート処理の単位。そのまま出力できる文字か、エスケープが必要な 1 バイトか。
enum Unit<'a> {
    Text(&'a [u8]),
    Escape(u8),
}

fn split_units(name: &[u8], utf8: bool) -> Vec<Unit<'_>> {
    let mut units = Vec::with_capacity(name.len());
    let mut i = 0;
    while i < name.len() {
        let b = name[i];
        if b < 0x80 {
            if (0x20..0x7f).contains(&b) {
                units.push(Unit::Text(&name[i..i + 1]));
            } else {
                units.push(Unit::Escape(b));
            }
            i += 1;
            continue;
        }
        if utf8 {
            if let Some((len, c)) = decode_utf8(&name[i..]) {
                if is_printable_non_ascii(c) {
                    units.push(Unit::Text(&name[i..i + len]));
                } else {
                    units.extend(name[i..i + len].iter().map(|&b| Unit::Escape(b)));
                }
                i += len;
                continue;
            }
        }
        units.push(Unit::Escape(b));
        i += 1;
    }
    units
}

fn units_to_string(units: &[Unit<'_>]) -> String {
    let mut s = String::new();
    for u in units {
        if let Unit::Text(t) = u {
            s.push_str(std::str::from_utf8(t).unwrap_or(""));
        }
    }
    s
}

/// シェルで特別な意味を持つため、クォートが必要な ASCII 文字。
fn is_shell_special(c: u8) -> bool {
    matches!(
        c,
        b' ' | b'!'
            | b'"'
            | b'$'
            | b'&'
            | b'\''
            | b'('
            | b')'
            | b'*'
            | b';'
            | b'<'
            | b'='
            | b'>'
            | b'?'
            | b'['
            | b'\\'
            | b'^'
            | b'`'
            | b'{'
            | b'|'
            | b'}'
    )
}

fn push_escape(out: &mut String, b: u8) {
    match b {
        0x07 => out.push_str("\\a"),
        0x08 => out.push_str("\\b"),
        b'\t' => out.push_str("\\t"),
        b'\n' => out.push_str("\\n"),
        0x0b => out.push_str("\\v"),
        0x0c => out.push_str("\\f"),
        b'\r' => out.push_str("\\r"),
        _ => {
            out.push('\\');
            out.push(char::from(b'0' + (b >> 6)));
            out.push(char::from(b'0' + ((b >> 3) & 7)));
            out.push(char::from(b'0' + (b & 7)));
        }
    }
}

/// 先頭の UTF-8 文字 1 文字を取り出す (不正なら `None`)。
fn decode_utf8(s: &[u8]) -> Option<(usize, char)> {
    let len = match s[0] {
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return None,
    };
    let c = std::str::from_utf8(s.get(..len)?).ok()?.chars().next()?;
    Some((len, c))
}

/// 非 ASCII 文字のうち、そのまま表示してよいもの。
///
/// C1 制御文字・行/段落区切り・非文字 (noncharacter) を除く。未割り当ての
/// コードポイントは (割り当て表を持たないため) 表示してよいものとして扱う。
fn is_printable_non_ascii(c: char) -> bool {
    let cp = u32::from(c);
    !(matches!(cp, 0x80..=0x9f | 0x2028 | 0x2029 | 0xfdd0..=0xfdef) || cp & 0xfffe == 0xfffe)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(name: &[u8]) -> String {
        shell_quote(name, Style::IfNeeded, false)
    }

    #[test]
    fn plain_names_are_not_quoted() {
        for name in ["a.txt", "dir/file", "x#", "x~", "-x", "%+,@_]", "."] {
            assert_eq!(q(name.as_bytes()), name);
        }
    }

    #[test]
    fn special_characters_are_quoted() {
        assert_eq!(q(b"a b"), "'a b'");
        assert_eq!(q(b"#x"), "'#x'");
        assert_eq!(q(b"~"), "'~'");
        assert_eq!(q(b"a:b"), "'a:b'");
        assert_eq!(q(b"x="), "'x='");
        assert_eq!(q(b"$x"), "'$x'");
        assert_eq!(q(b"{"), "'{'");
        assert_eq!(q(b""), "''");
    }

    #[test]
    fn single_quotes() {
        assert_eq!(q(b"it's"), "\"it's\"");
        assert_eq!(q(b"'"), "\"'\"");
        assert_eq!(q(b"a'b c"), "\"a'b c\"");
        assert_eq!(q(b"a'b$"), "'a'\\''b$'");
        assert_eq!(q(b"a'b!"), "'a'\\''b!'");
    }

    #[test]
    fn control_characters_are_escaped() {
        assert_eq!(q(b"n\nl.txt"), "'n'$'\\n''l.txt'");
        assert_eq!(q(b"a\rb"), "'a'$'\\r''b'");
        assert_eq!(q(b"\x01"), "''$'\\001'");
        assert_eq!(q(b"\x1b"), "''$'\\033'");
        assert_eq!(q(b"\x7f"), "''$'\\177'");
        assert_eq!(q(b"a'\nb"), "'a'\\'''$'\\n''b'");
        assert_eq!(q(b"t\tx"), "'t'$'\\t''x'");
    }

    #[test]
    fn non_ascii_depends_on_locale() {
        let e_acute = "é".as_bytes();
        assert_eq!(q(e_acute), "''$'\\303\\251'");
        assert_eq!(shell_quote(e_acute, Style::IfNeeded, true), "é");
        assert_eq!(
            shell_quote(b"\xc3x", Style::IfNeeded, true),
            "''$'\\303''x'"
        );
        assert_eq!(
            shell_quote(b"\xff.txt", Style::IfNeeded, true),
            "''$'\\377''.txt'"
        );
    }

    #[test]
    fn always_style() {
        assert_eq!(shell_quote(b"nope", Style::Always, false), "'nope'");
        assert_eq!(shell_quote(b"a:b", Style::Always, false), "'a:b'");
        assert_eq!(shell_quote(b"it's", Style::Always, false), "\"it's\"");
        assert_eq!(shell_quote(b"", Style::Always, false), "''");
    }

    #[test]
    fn locale_quotes() {
        assert_eq!(locale_quote("x", false), "'x'");
        assert_eq!(locale_quote("x", true), "\u{2018}x\u{2019}");
        // gnulib と同じエスケープ
        assert_eq!(locale_quote_bytes(b"a\nb", false), "'a\\nb'");
        assert_eq!(locale_quote_bytes(b"a\xff", false), "'a\\377'");
        assert_eq!(locale_quote_bytes(b"a'b", false), "'a\\'b'");
        assert_eq!(locale_quote_bytes(b"a\\b", false), "'a\\\\b'");
        assert_eq!(locale_quote_bytes(b"a\tb", true), "\u{2018}a\\tb\u{2019}");
        assert_eq!(locale_quote("日本", true), "\u{2018}日本\u{2019}");
        assert_eq!(
            locale_quote("a\u{2019}b", true),
            "\u{2018}a\\\u{2019}b\u{2019}"
        );
    }

    #[test]
    fn noncharacters_are_escaped() {
        assert_eq!(
            shell_quote("n\u{fffe}".as_bytes(), Style::IfNeeded, true),
            "'n'$'\\357\\277\\276'"
        );
    }
}
