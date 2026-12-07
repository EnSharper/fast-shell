//! `--exclude`・`--exclude-from` のパターン (gnulib の `exclude.c` を `EXCLUDE_WILDCARDS` だけで
//! 使った場合)。
//!
//! - ワイルドカード (`?`・`*`・`[`) を含むパターンは `fnmatch` で、含まないパターンは
//!   `\` を取り除いた文字列との完全一致で照合する (gnulib のパターンの区画とハッシュの区画)。
//! - 名前全体のほか、`/` の後ろから始まる末尾の部分 (`a/b/c` なら `b/c`・`c`) とも照合する
//!   (`EXCLUDE_ANCHORED` が無い場合)。
//! - `fnmatch` ([`fsh_common::fnmatch`]) にはフラグを渡さない (`FNM_PATHNAME`・`FNM_PERIOD` が
//!   無いので `*` は `/` や先頭の `.` にも一致する。`\` は次の文字をそのまま表す)。

use std::collections::HashSet;

use fsh_common::ctype::is_space;
use fsh_common::fnmatch::Pattern;

/// 除外するパターンの集まり (gnulib の `struct exclude`)。
#[derive(Debug, Default)]
pub struct Exclude {
    /// ワイルドカードを含むパターン。
    patterns: Vec<Pattern>,
    /// ワイルドカードを含まないパターン (`\` を取り除いたもの)。
    literals: HashSet<Vec<u8>>,
    utf8: bool,
    posix: bool,
}

impl Exclude {
    /// 空の集まり。`utf8` はロケールが UTF-8 か (`fnmatch` の照合の単位)、`posix` は
    /// `POSIXLY_CORRECT` が設定されているか (`[^...]` を否定としない)。
    pub fn new(utf8: bool, posix: bool) -> Self {
        Exclude {
            utf8,
            posix,
            ..Exclude::default()
        }
    }

    /// パターンが 1 つも無いか。
    pub fn is_empty(&self) -> bool {
        self.patterns.is_empty() && self.literals.is_empty()
    }

    /// パターンを加える (`add_exclude (ex, pattern, EXCLUDE_WILDCARDS)`)。C の文字列として
    /// NUL より前だけを使う。
    pub fn add(&mut self, pattern: &[u8]) {
        let pattern = until_nul(pattern);
        if has_wildcards(pattern) {
            self.patterns
                .push(Pattern::new(pattern, 0, self.utf8, self.posix));
        } else {
            self.literals.insert(unescape(pattern));
        }
    }

    /// ファイルの内容 (`add_exclude_fp` が読んだもの) の各行をパターンとして加える。行末の
    /// 空白を除き、空の行は無視する。
    pub fn add_lines(&mut self, data: &[u8]) {
        for line in data.split(|&c| c == b'\n') {
            let mut end = line.len();
            while end > 0 && is_space(line[end - 1]) {
                end -= 1;
            }
            if end > 0 {
                self.add(&line[..end]);
            }
        }
    }

    /// `f` が除外されるか (`excluded_file_name`)。
    pub fn excluded(&self, f: &[u8]) -> bool {
        if self.is_empty() {
            return false;
        }
        let f = until_nul(f);
        if !self.literals.is_empty() && self.literal_matches(f) {
            return true;
        }
        self.patterns.iter().any(|p| Self::pattern_matches(p, f))
    }

    /// ハッシュの区画の照合 (`file_name_matches`)。`/` の直後から始まる部分すべてと比べる。
    fn literal_matches(&self, mut f: &[u8]) -> bool {
        loop {
            if self.literals.contains(f) {
                return true;
            }
            match f.iter().position(|&c| c == b'/') {
                Some(i) => f = &f[i + 1..],
                None => return false,
            }
        }
    }

    /// パターンの区画の照合 (`exclude_fnmatch`)。`/` の直後 (次も `/` の場合を除く) から始まる
    /// 部分とも比べる。
    fn pattern_matches(pattern: &Pattern, f: &[u8]) -> bool {
        if pattern.matches(f) {
            return true;
        }
        // 末尾の `/` の後の空の部分とも比べる (gnulib と同じ)
        (0..f.len())
            .any(|i| f[i] == b'/' && f.get(i + 1) != Some(&b'/') && pattern.matches(&f[i + 1..]))
    }
}

fn until_nul(s: &[u8]) -> &[u8] {
    match s.iter().position(|&c| c == 0) {
        Some(n) => &s[..n],
        None => s,
    }
}

/// `fnmatch_pattern_has_wildcards (str, EXCLUDE_WILDCARDS)`。
fn has_wildcards(s: &[u8]) -> bool {
    let mut i = 0;
    while i < s.len() {
        match s[i] {
            b'\\' => {
                i += 1;
                if i < s.len() {
                    i += 1;
                }
            }
            b'?' | b'*' | b'[' => return true,
            _ => i += 1,
        }
    }
    false
}

/// `unescape_pattern`: 次に文字のある `\` を取り除く。
fn unescape(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'\\' && i + 1 < s.len() {
            i += 1;
        }
        out.push(s[i]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclude_suffixes() {
        let mut ex = Exclude::new(false, false);
        ex.add(b"b*");
        assert!(ex.excluded(b"a/bc"));
        assert!(ex.excluded(b"bc/d"));
        assert!(!ex.excluded(b"a/c"));
        let mut ex = Exclude::new(false, false);
        ex.add(b"c\\d");
        assert!(ex.excluded(b"x/cd"));
        assert!(!ex.excluded(b"x/c\\d"));
        let mut ex = Exclude::new(false, false);
        ex.add_lines(b"  \nfoo  \n\nbar");
        assert!(ex.excluded(b"x/foo"));
        assert!(ex.excluded(b"bar"));
        assert!(!ex.excluded(b"x/foo  "));
    }
}
