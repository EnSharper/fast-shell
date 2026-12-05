//! オプションの引数を候補の一覧と照合する (gnulib の `argmatch` / `XARGMATCH` 相当)。
//!
//! `tail --follow=HOW` や `wc --total=WHEN` のように、決まった語のどれかを取る引数を解釈する。
//!
//! - 完全一致があればそれを選ぶ。無ければ一意な前方一致を受け付ける (`--follow=n` → `name`)。
//! - 前方一致する候補が複数あっても、値がすべて同じ (同じ意味の別名) なら最初の候補を選ぶ。
//! - 照合できなければ、GNU と同じ文面のエラーメッセージを [`UsageError`] で返す。
//!   呼び出し側は [`crate::getopt::report_usage_error`] で表示して終了コード 1 で終了する
//!   (coreutils の `ARGMATCH_DIE` は `usage (EXIT_FAILURE)`)。
//!
//! ```
//! use fsh_common::argmatch::xargmatch;
//!
//! #[derive(Clone, Copy, Debug, PartialEq)]
//! enum When {
//!     Always,
//!     Never,
//! }
//! const WHEN: &[(&str, When)] = &[
//!     ("always", When::Always),
//!     ("yes", When::Always),
//!     ("never", When::Never),
//!     ("no", When::Never),
//! ];
//!
//! assert_eq!(xargmatch("--color", b"al", WHEN, false), Ok(When::Always));
//! assert_eq!(
//!     xargmatch("--color", b"x", WHEN, false).unwrap_err().0,
//!     "invalid argument 'x' for '--color'\n\
//!      Valid arguments are:\n  - 'always', 'yes'\n  - 'never', 'no'"
//! );
//! ```

use crate::getopt::UsageError;
use crate::quote::{locale_quote, locale_quote_bytes};

/// 照合に失敗した理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchError {
    /// どの候補にも一致しない (gnulib の戻り値 -1)。
    Invalid,
    /// 値の異なる複数の候補に前方一致する (gnulib の戻り値 -2)。
    Ambiguous,
}

/// gnulib の `argmatch`。完全一致か一意な前方一致の候補の値を返す。
///
/// 前方一致する候補が複数あっても、値がすべて最初の候補と等しければ曖昧にしない。
/// 空の `arg` はすべての候補に前方一致する。
pub fn argmatch<T: Copy + PartialEq>(arg: &[u8], choices: &[(&str, T)]) -> Result<T, MatchError> {
    let mut found: Option<T> = None;
    let mut ambiguous = false;
    for &(name, value) in choices {
        let name = name.as_bytes();
        if !name.starts_with(arg) {
            continue;
        }
        if name.len() == arg.len() {
            return Ok(value);
        }
        match found {
            None => found = Some(value),
            Some(first) if first != value => ambiguous = true,
            Some(_) => {}
        }
    }
    match found {
        _ if ambiguous => Err(MatchError::Ambiguous),
        Some(value) => Ok(value),
        None => Err(MatchError::Invalid),
    }
}

/// gnulib の `argmatch_exact`。完全一致する候補の値を返す。
pub fn argmatch_exact<T: Copy>(arg: &[u8], choices: &[(&str, T)]) -> Option<T> {
    choices
        .iter()
        .find(|(name, _)| name.as_bytes() == arg)
        .map(|&(_, value)| value)
}

/// gnulib の `XARGMATCH`。照合できなければ GNU と同じエラーメッセージを返す。
///
/// `context` はオプション名 (`"--follow"`)、`utf8` は引用符の選択に使う。
pub fn xargmatch<T: Copy + PartialEq>(
    context: &str,
    arg: &[u8],
    choices: &[(&str, T)],
    utf8: bool,
) -> Result<T, UsageError> {
    argmatch(arg, choices).map_err(|err| failure(context, arg, err, choices, utf8))
}

/// gnulib の `XARGMATCH_EXACT`。省略形を受け付けない [`xargmatch`]。
pub fn xargmatch_exact<T: Copy + PartialEq>(
    context: &str,
    arg: &[u8],
    choices: &[(&str, T)],
    utf8: bool,
) -> Result<T, UsageError> {
    argmatch_exact(arg, choices)
        .ok_or_else(|| failure(context, arg, MatchError::Invalid, choices, utf8))
}

fn failure<T: PartialEq>(
    context: &str,
    arg: &[u8],
    err: MatchError,
    choices: &[(&str, T)],
    utf8: bool,
) -> UsageError {
    UsageError(format!(
        "{}\n{}",
        invalid_message(context, arg, err, utf8),
        valid_arguments(choices, utf8)
    ))
}

/// gnulib の `argmatch_invalid` の文面 (`invalid argument 'x' for '--follow'`)。
pub fn invalid_message(context: &str, arg: &[u8], err: MatchError, utf8: bool) -> String {
    let kind = match err {
        MatchError::Invalid => "invalid",
        MatchError::Ambiguous => "ambiguous",
    };
    format!(
        "{kind} argument {} for {}",
        locale_quote_bytes(arg, utf8),
        locale_quote(context, utf8)
    )
}

/// gnulib の `argmatch_valid` の文面 (末尾の改行を除く)。
///
/// 直前の候補と値が同じ候補 (別名) は同じ行に `, 'xxx'` で続ける。
pub fn valid_arguments<T: PartialEq>(choices: &[(&str, T)], utf8: bool) -> String {
    let mut out = String::from("Valid arguments are:");
    let mut last: Option<&T> = None;
    for (name, value) in choices {
        if last == Some(value) {
            out.push_str(", ");
        } else {
            out.push_str("\n  - ");
            last = Some(value);
        }
        out.push_str(&locale_quote(name, utf8));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Color {
        Always,
        Never,
        Auto,
    }

    /// GNU ls の `--color` と同じ並び。
    const COLOR: &[(&str, Color)] = &[
        ("always", Color::Always),
        ("yes", Color::Always),
        ("force", Color::Always),
        ("never", Color::Never),
        ("no", Color::Never),
        ("none", Color::Never),
        ("auto", Color::Auto),
        ("tty", Color::Auto),
        ("if-tty", Color::Auto),
    ];

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Follow {
        Name,
        Descriptor,
    }

    const FOLLOW: &[(&str, Follow)] = &[("descriptor", Follow::Descriptor), ("name", Follow::Name)];

    #[test]
    fn exact_and_abbreviated() {
        assert_eq!(argmatch(b"name", FOLLOW), Ok(Follow::Name));
        assert_eq!(argmatch(b"n", FOLLOW), Ok(Follow::Name));
        assert_eq!(argmatch(b"desc", FOLLOW), Ok(Follow::Descriptor));
        assert_eq!(argmatch(b"x", FOLLOW), Err(MatchError::Invalid));
        assert_eq!(argmatch(b"names", FOLLOW), Err(MatchError::Invalid));
        assert_eq!(argmatch(b"", FOLLOW), Err(MatchError::Ambiguous));
        // 大文字小文字は区別する
        assert_eq!(argmatch(b"Name", FOLLOW), Err(MatchError::Invalid));
    }

    #[test]
    fn synonyms_are_not_ambiguous() {
        // "n" は never / no / none (すべて Never) に一致する
        assert_eq!(argmatch(b"n", COLOR), Ok(Color::Never));
        // 完全一致は他の候補の接頭辞でも優先する ("no" は "none" の接頭辞)
        assert_eq!(argmatch(b"no", COLOR), Ok(Color::Never));
        // "a" は always と auto (値が違う) に一致する
        assert_eq!(argmatch(b"a", COLOR), Err(MatchError::Ambiguous));
        assert_eq!(argmatch(b"", COLOR), Err(MatchError::Ambiguous));
        assert_eq!(argmatch(b"i", COLOR), Ok(Color::Auto));
    }

    #[test]
    fn exact_only() {
        assert_eq!(argmatch_exact(b"name", FOLLOW), Some(Follow::Name));
        assert_eq!(argmatch_exact(b"n", FOLLOW), None);
        assert_eq!(
            xargmatch_exact("--follow", b"n", FOLLOW, false)
                .unwrap_err()
                .0,
            "invalid argument 'n' for '--follow'\n\
             Valid arguments are:\n  - 'descriptor'\n  - 'name'"
        );
    }

    #[test]
    fn messages_match_gnu() {
        // GNU tail 9.4: tail --follow=x
        assert_eq!(
            xargmatch("--follow", b"x", FOLLOW, false).unwrap_err().0,
            "invalid argument 'x' for '--follow'\n\
             Valid arguments are:\n  - 'descriptor'\n  - 'name'"
        );
        // GNU tail 9.4: tail --follow=
        assert_eq!(
            xargmatch("--follow", b"", FOLLOW, false).unwrap_err().0,
            "ambiguous argument '' for '--follow'\n\
             Valid arguments are:\n  - 'descriptor'\n  - 'name'"
        );
        // GNU ls 9.4: ls --color=a (別名は同じ行に並べる)
        assert_eq!(
            xargmatch("--color", b"a", COLOR, false).unwrap_err().0,
            "ambiguous argument 'a' for '--color'\n\
             Valid arguments are:\n  \
             - 'always', 'yes', 'force'\n  \
             - 'never', 'no', 'none'\n  \
             - 'auto', 'tty', 'if-tty'"
        );
    }

    #[test]
    fn synonyms_are_grouped_only_when_adjacent() {
        let choices = [("a", 1), ("b", 2), ("c", 1)];
        assert_eq!(
            valid_arguments(&choices, false),
            "Valid arguments are:\n  - 'a'\n  - 'b'\n  - 'c'"
        );
    }

    #[test]
    fn quoting() {
        assert_eq!(
            xargmatch("--follow", "x\u{2019}\n".as_bytes(), FOLLOW, true)
                .unwrap_err()
                .0,
            "invalid argument \u{2018}x\\\u{2019}\\n\u{2019} for \u{2018}--follow\u{2019}\n\
             Valid arguments are:\n  - \u{2018}descriptor\u{2019}\n  - \u{2018}name\u{2019}"
        );
        assert_eq!(
            invalid_message("--total", b"it's", MatchError::Invalid, false),
            "invalid argument 'it\\'s' for '--total'"
        );
    }
}
