//! エラーメッセージ等でファイル名を表示するときのクォート処理。
//!
//! GNU coreutils (gnulib の quotearg) の `shell-escape` 形式に合わせ、
//! シェルにそのまま貼り付けられる形でファイル名を表示する。処理は [`crate::quotearg`] で行い、
//! gnulib の癖 (`'` を含みエスケープで終わる名前の先頭の余分な `''` 等) も同じになる。
//!
//! - `a b` → `'a b'`
//! - `it's` → `"it's"`
//! - 改行を含む `a⏎b` → `'a'$'\n''b'`

use std::ffi::OsStr;

use crate::osstr;
use crate::quotearg::{quotearg, quotearg_buffer, QuotingStyle};

/// クォートの方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// 必要な場合だけクォートする (gnulib の `quotef`)。`:` もクォート対象にする。
    IfNeeded,
    /// 常にクォートする (gnulib の `quoteaf`)。
    Always,
}

/// `name` をシェル形式でクォートする。`IfNeeded` は gnulib の `quotef` (`shell-escape` で `:` も
/// 引用の対象)、`Always` は `quoteaf` (`shell-escape-always`)。
///
/// `utf8` が真なら UTF-8 として印字可能な非 ASCII 文字はそのまま残す。
/// 偽 (C ロケール) なら 0x80 以上のバイトはすべて `$'\ooo'` でエスケープする。
/// 戻り値は常に有効な UTF-8 になる。
pub fn shell_quote(name: &[u8], style: Style, utf8: bool) -> String {
    let mut out = Vec::with_capacity(name.len() + 2);
    match style {
        Style::IfNeeded => quotearg_buffer(&mut out, name, QuotingStyle::ShellEscape, b":", utf8),
        Style::Always => {
            quotearg_buffer(&mut out, name, QuotingStyle::ShellEscapeAlways, b"", utf8)
        }
    }
    into_string(out)
}

/// [`shell_quote`] の `OsStr` 版。
pub fn shell_quote_os(name: &OsStr, style: Style, utf8: bool) -> String {
    shell_quote(&osstr::to_bytes(name), style, utf8)
}

/// ロケールに応じた引用符で囲む (gnulib の `quote`)。UTF-8 では ‘…’、それ以外は '…'。
pub fn locale_quote(s: &str, utf8: bool) -> String {
    locale_quote_bytes(s.as_bytes(), utf8)
}

/// [`locale_quote`] のバイト列版 (`locale` 方式)。制御文字等は C 言語形式 (`\n`, `\377`) で、
/// `\` と閉じ引用符と同じ文字 (C ロケールでは `'`) はバックスラッシュでエスケープする。
pub fn locale_quote_bytes(s: &[u8], utf8: bool) -> String {
    into_string(quotearg(s, QuotingStyle::Locale, utf8))
}

/// 引用した結果 (表示できない文字はエスケープしているので UTF-8 として正しい) を `String` にする。
fn into_string(v: Vec<u8>) -> String {
    String::from_utf8(v).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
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
