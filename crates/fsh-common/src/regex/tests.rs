use super::compile::Inst;
use super::parse::{MAX_DEPTH, MAX_NEST};
use super::*;

const E: Syntax = Syntax::EMACS;
const P: Syntax = Syntax::POSIX_BASIC_LENIENT;

/// EMACS 構文 (tac) で後ろから探した最初の一致。
fn search(pat: &str, hay: &[u8], utf8: bool) -> Option<(usize, usize)> {
    Regex::new(pat.as_bytes(), E, utf8)
        .unwrap()
        .search_backward(hay)
        .unwrap()
}

/// EMACS 構文のエラー。
fn err_e(pat: &str) -> Error {
    Regex::new(pat.as_bytes(), E, false).unwrap_err()
}

/// POSIX 基本構文 (csplit・nl) の 1 行の照合 (C ロケール)。
fn m(pat: &str, hay: &[u8]) -> bool {
    Regex::new(pat.as_bytes(), P, false)
        .unwrap()
        .is_match(hay)
        .unwrap()
}

/// POSIX 基本構文の 1 行の照合 (UTF-8)。
fn mu(pat: &str, hay: &[u8]) -> bool {
    Regex::new(pat.as_bytes(), P, true)
        .unwrap()
        .is_match(hay)
        .unwrap()
}

/// POSIX 基本構文のエラー。
fn err(pat: &str) -> Error {
    Regex::new(pat.as_bytes(), P, false).unwrap_err()
}

// ---- EMACS 構文 (tac) ----
#[test]
fn emacs_literals_and_operators() {
    assert_eq!(search("a", b"xaxa", false), Some((3, 4)));
    assert_eq!(search("a+", b"aaab", false), Some((2, 3)));
    assert_eq!(search("ba*", b"baab", false), Some((3, 4)));
    assert_eq!(search("a|b", b"a|bx", false), Some((0, 3)));
    assert_eq!(search("a\\|b", b"xaby", false), Some((2, 3)));
    assert_eq!(search("a\\+", b"a+aa", false), Some((0, 2)));
    assert_eq!(search("*a", b"x*ax", false), Some((1, 3)));
    assert_eq!(search("a\\{2\\}", b"a{2}", false), Some((0, 4)));
    assert_eq!(search("\\(ab\\)*c", b"ababcx", false), Some((4, 5)));
    assert_eq!(search("x\\(ab\\)*c", b"xababcx", false), Some((0, 6)));
    // 最長一致
    assert_eq!(search("a\\|ab", b"ab", false), Some((0, 2)));
}

#[test]
fn emacs_anchors() {
    assert_eq!(search("^a", b"ab\naa", false), Some((3, 4)));
    assert_eq!(search("a^", b"a^", false), Some((0, 2)));
    assert_eq!(search("a$", b"ab\nab", false), None);
    assert_eq!(search("b$", b"ab\nab", false), Some((4, 5)));
    assert_eq!(search("a$b", b"a$b", false), Some((0, 3)));
    assert_eq!(search("^*", b"a*", false), None);
    assert_eq!(search("^*", b"a\n*", false), Some((2, 3)));
    assert_eq!(search("\\(^a\\)", b"ba", false), None);
    assert_eq!(search("x\\|^a", b"ba\na", false), Some((3, 4)));
}

#[test]
fn emacs_backrefs() {
    assert_eq!(search("\\(a\\)\\1", b"xaay", false), Some((1, 3)));
    assert_eq!(search("\\(a*\\)b\\1", b"aabaa", false), Some((2, 3)));
    assert_eq!(search("x\\(a*\\)b\\1", b"xaabaa", false), Some((0, 6)));
    assert_eq!(err_e("\\1"), Error::Subreg);
    assert_eq!(err_e("\\(\\1\\)"), Error::Subreg);
    // 分け方が指数個ある繰り返しでも短時間で終わる (以前は事実上止まっていた)
    let a30 = [b'a'; 30];
    assert_eq!(search("\\(a*\\)*b\\1", &a30, false), None);
    assert_eq!(search("\\(\\(a*\\)*\\)*\\1x", &a30, false), None);
    assert_eq!(search("\\(a*\\)*\\(a*\\)*\\(a*\\)*b\\1", &a30, false), None);
    assert_eq!(
        search("\\(a*\\)\\(a*\\)\\(a*\\)x\\1\\2\\3", &a30, false),
        None
    );
    let mut a30b = a30.to_vec();
    a30b.push(b'b');
    assert_eq!(search("\\(a*\\)*b\\1", &a30b, false), Some((30, 31)));
    // 状態の数が上限を超えたら、glibc の re_search の -2 にならってエラーにする
    let mut re = Regex::new(b"\\(a*\\)\\(a*\\)x\\1\\2y", E, false).unwrap();
    re.state_limit = Some(1000);
    let mut hay = vec![b'a'; 100];
    hay.extend_from_slice(b"xby");
    assert_eq!(re.search_backward(&hay), Err(SearchError));
    re.state_limit = None;
    assert_eq!(re.search_backward(&hay), Ok(None));
    // 前の開始位置から引き継いだ状態は上限を超えたら捨てるので、開始位置ごとの状態が
    // 上限に収まればエラーにならない
    let mut re = Regex::new(b"\\(a*\\)x\\1y", E, false).unwrap();
    re.state_limit = Some(50);
    let hay = b"aaaaxaby\n".repeat(200);
    assert_eq!(re.search_backward(&hay), Ok(None));
    let mut hay = b"aaxaay\n".to_vec();
    hay.extend_from_slice(&b"aaaaxaby\n".repeat(200));
    assert_eq!(re.search_backward(&hay), Ok(Some((0, 6))));
    // 一致しない開始位置ごとにバッファの末尾まで照合しない (2 乗の時間にならない)。
    // e で始まる同じ語が続かない単語列の先頭にだけ一致がある
    let mut hay = b"eab xeabeab\n".to_vec();
    let letters = b"abcdfghijklmnopqrstuvwxyz";
    for i in 0..20_000usize {
        hay.push(b'e');
        let mut n = i;
        loop {
            hay.push(letters[n % letters.len()]);
            n /= letters.len();
            if n == 0 {
                break;
            }
        }
        hay.push(if i % 10 == 9 { b'\n' } else { b' ' });
    }
    let re = Regex::new(b"\\(e[a-z]*\\) [a-z]*\\1\\1", E, false).unwrap();
    assert_eq!(re.search_backward(&hay), Ok(Some((0, 11))));
    // 空の反復でグループを空として確定させ、後方参照を空として一致させる (glibc と同じ)
    assert_eq!(search("\\(a*\\)*\\1", b"ab", false), Some((1, 1)));
    assert_eq!(err_e("\\(a\\)\\|\\1"), Error::Subreg);
    assert!(Regex::new(b"\\(a\\)\\|b\\1", E, false).is_err());
    assert!(Regex::new(b"\\(\\(a\\)\\|b\\)\\2", E, false).is_ok());
}

#[test]
fn emacs_brackets() {
    assert_eq!(search("[]a]", b"x]", false), Some((1, 2)));
    assert_eq!(search("[^a]", b"\naa", false), Some((0, 1)));
    assert_eq!(search("[a-]", b"-x", false), Some((0, 1)));
    assert_eq!(search("[[:]", b":x", false), Some((0, 1)));
    assert_eq!(search("[[.a.]-c]", b"bx", false), Some((0, 1)));
    assert_eq!(search("[z-a]", b"za", false), None);
    assert_eq!(err_e("[[.ab.]]"), Error::Collate);
    assert_eq!(err_e("[[=a=]-c]"), Error::Range);
    assert_eq!(err_e("[a-c-e]"), Error::Range);
    assert_eq!(err_e("[]"), Error::Brack);
    assert_eq!(err_e("[^]"), Error::Brack);
    assert_eq!(err_e("[a"), Error::Brack);
    assert_eq!(err_e("["), Error::BadPat);
    assert_eq!(err_e("[^"), Error::BadPat);
    assert_eq!(err_e("a["), Error::BadPat);
}

#[test]
fn emacs_errors() {
    assert_eq!(err_e("\\("), Error::Paren);
    assert_eq!(err_e("a\\)"), Error::RParen);
    assert_eq!(err_e("a\\"), Error::Escape);
    assert_eq!(err_e("\\(a"), Error::Paren);
}

#[test]
fn emacs_utf8_modes() {
    let hay = "xé\u{e9}".as_bytes();
    // バイト単位の方式: `.` は正しい文字にだけ一致する
    assert_eq!(search(".", b"a\xff", true), Some((0, 1)));
    assert_eq!(search(".", hay, true), Some((3, 5)));
    // 文字単位の方式: 文字の途中からは始めない
    assert_eq!(search("\\w", hay, true), Some((3, 5)));
    assert_eq!(search("[^a]", b"b\xff", true), Some((0, 1)));
    assert_eq!(search("\\w", b"\xc3\xa9", false), None);
    // 角括弧式の中の不正なバイトは捨て、バイト単位の方式のまま (文字の途中も開始位置になる)
    let re = Regex::new(b"[\xff]*", E, true).unwrap();
    assert_eq!(re.search_backward("aé".as_bytes()), Ok(Some((2, 2))));
}

// ---- POSIX 基本構文 (csplit) ----

#[test]
fn csplit_literals_and_operators() {
    assert!(m("a", b"xax"));
    assert!(!m("a", b"xyz"));
    assert!(m("", b""));
    assert!(m("a+", b"a+"));
    assert!(!m("a+", b"aa"));
    assert!(m("ba\\+c", b"baac"));
    assert!(!m("ba\\+c", b"bc"));
    assert!(m("ba\\?c", b"bc"));
    assert!(m("*a", b"x*a"));
    assert!(m("\\(*a\\)", b"*a"));
    assert!(m("a**", b"x"));
    assert!(m("a|b", b"a|b"));
    assert!(m("a\\|b", b"xb"));
    assert!(m("x\\(ab\\)*c", b"xababc"));
}

#[test]
fn csplit_intervals() {
    assert!(m("^a\\{2\\}$", b"aa"));
    assert!(!m("^a\\{2\\}$", b"aaa"));
    assert!(m("^a\\{2,\\}$", b"aaaa"));
    assert!(m("^a\\{,2\\}$", b""));
    assert!(!m("^a\\{,2\\}$", b"aaa"));
    assert!(m("^a\\{1,3\\}b$", b"aaab"));
    assert!(!m("^a\\{1,3\\}b$", b"aaaab"));
    assert!(m("^xa\\{0\\}b$", b"xb"));
    assert!(m("\\{1\\}", b"{1}"));
    assert!(m("^*\\{2\\}", b"**"));
    assert!(m("^a*\\{2\\}$", b"aaa"));
    assert_eq!(err("a\\{"), Error::Brace);
    assert_eq!(err("a\\{1"), Error::Brace);
    assert_eq!(err("a\\{1,"), Error::Brace);
    assert_eq!(err("a\\{\\}"), Error::BadBr);
    assert_eq!(err("a\\{x\\}"), Error::BadBr);
    assert_eq!(err("a\\{2,1\\}"), Error::BadBr);
    assert_eq!(err("a\\{1,2,3\\}"), Error::BadBr);
    assert_eq!(err("a\\{32768\\}"), Error::Size);
    assert!(Regex::new(b"a\\{32767\\}", P, false).is_ok());
}

#[test]
fn csplit_anchors() {
    assert!(m("^a", b"ab"));
    assert!(!m("^a", b"ba"));
    assert!(m("a^", b"a^"));
    assert!(m("b$", b"ab"));
    assert!(m("a$b", b"a$b"));
    assert!(m("^*", b"*a"));
    assert!(!m("^*", b"a*"));
    assert!(!m("\\(^a\\)", b"ba"));
    assert!(m("x\\|^a", b"ab"));
    assert!(m("\\`a\\'", b"a"));
    assert!(m("\\<b", b"a b"));
    assert!(!m("\\<b", b"ab"));
}

#[test]
fn csplit_backrefs() {
    assert!(m("\\(a\\)\\1", b"xaay"));
    assert!(!m("\\(a\\)\\1", b"xay"));
    assert!(m("^\\(.*\\)\\1$", b"abcabc"));
    assert!(!m("^\\(.*\\)\\1$", b"abcab"));
    assert_eq!(err("\\1"), Error::Subreg);
    let a30 = [b'a'; 30];
    assert!(!m("\\(a*\\)*b\\1", &a30));
}

#[test]
fn csplit_brackets() {
    assert!(m("[]a]", b"x]"));
    assert!(m("[[:digit:]]", b"a1"));
    assert!(!m("[[:digit:]]", b"ab"));
    assert!(m("[^[:alpha:]]", b"ab1"));
    assert!(m("[[:alpha:]_]", b"_"));
    assert!(!m("[z-a]", b"za"));
    assert_eq!(err("[[:foo:]]"), Error::Ctype);
    assert_eq!(err("[[:alpha:]-z]"), Error::Range);
    assert_eq!(err("[a-[:alpha:]]"), Error::Range);
    assert_eq!(err("[[.ab.]]"), Error::Collate);
    assert_eq!(err("[a"), Error::Brack);
    assert_eq!(err("["), Error::BadPat);
    assert!(mu("[[:alpha:]]", "é".as_bytes()));
    assert!(!m("[[:alpha:]]", "é".as_bytes()));
}

#[test]
fn csplit_period() {
    assert!(m("a.b", b"axb"));
    assert!(!m("a.b", b"a\0b"));
    // 改行を含むバッファ (`search_backward`) では `.` が改行に一致する
    let re = Regex::new(b"a.b", P, false).unwrap();
    assert_eq!(re.search_backward(b"a\nb"), Ok(Some((0, 3))));
    assert!(mu("a.b", "aéb".as_bytes()));
    assert!(!mu("a.b", b"a\xffb"));
    assert!(m("a.b", b"a\xffb"));
}

/// DFA と Pike VM の結果が一致する。
#[test]
fn csplit_dfa_matches_pike() {
    let pats = [
        "a$",
        "^$",
        "^a",
        "a\\'",
        "\\`a",
        "x\\|^a",
        "b$\\|c",
        "[ab]*c\\{2\\}",
        "^\\(ab\\)*$",
        "a.c",
        "\\(a\\|b\\)*a\\(a\\|b\\)\\{12\\}",
        "",
        "$",
    ];
    let mut seed = 12345u32;
    let mut hays = vec![Vec::new()];
    for _ in 0..300 {
        let len = (seed % 20) as usize;
        let mut h = Vec::new();
        for _ in 0..len {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            h.push(b"abcx\0"[(seed >> 16) as usize % 5]);
        }
        hays.push(h);
    }
    for pat in pats {
        let re = Regex::new(pat.as_bytes(), P, false).unwrap();
        let dfa = re.dfa.as_ref().expect(pat);
        for h in &hays {
            let want = re.pike.borrow_mut().search(&re, h);
            assert_eq!(dfa.borrow_mut().search(&re, h), Some(want), "{pat} {h:?}");
        }
    }
}

#[test]
fn csplit_errors() {
    assert_eq!(err("\\("), Error::Paren);
    assert_eq!(err("a\\)"), Error::RParen);
    assert_eq!(err("a\\"), Error::Escape);
}

// ---- POSIX 基本構文 (nl) ----

#[test]
fn nl_literals_and_operators() {
    assert!(m("a", b"xax"));
    assert!(!m("a", b"xyz"));
    assert!(m("", b""));
    assert!(m("ab*c", b"xacx"));
    assert!(m("ab*c", b"abbbc"));
    assert!(!m("ab*c", b"abd"));
    // + と ? はリテラル、\+ と \? が演算子
    assert!(m("a+", b"a+"));
    assert!(!m("a+", b"aa"));
    assert!(m("^a\\+$", b"aaa"));
    assert!(m("^ab\\?c$", b"ac"));
    assert!(!m("^ab\\?c$", b"abbc"));
    // | はリテラル、\| が選択
    assert!(m("a|b", b"a|b"));
    assert!(!m("a|b", b"a"));
    assert!(m("x\\|y", b"y"));
    // 式の先頭の繰り返しはリテラル
    assert!(m("*a", b"*a"));
    assert!(!m("*a", b"a"));
    assert!(m("\\(*a\\)", b"*a"));
    assert!(m("a\\|*b", b"*b"));
    assert!(m("\\{1\\}a", b"{1}a"));
    assert!(m("a**", b"x"));
    assert!(m("x[ab]*y", b"zxababy"));
    assert!(!m("x[ab]*y", b"zxabcy"));
}

#[test]
fn nl_intervals() {
    assert!(m("^a\\{2\\}$", b"aa"));
    assert!(!m("^a\\{2\\}$", b"aaa"));
    assert!(m("^a\\{2,\\}$", b"aaaa"));
    assert!(m("^a\\{,2\\}$", b""));
    assert!(!m("^a\\{1,2\\}$", b"aaa"));
    assert!(m("^xa\\{0\\}y$", b"xy"));
    assert!(m("^a\\{1\\}\\{2\\}$", b"aa"));
    assert!(!m("^a\\{1\\}\\{2\\}$", b"a"));
    assert!(m("^\\(ab\\)\\{2\\}$", b"abab"));
    assert_eq!(err("a\\{2,1\\}"), Error::BadBr);
    assert_eq!(err("a\\{x\\}"), Error::BadBr);
    assert_eq!(err("a\\{\\}"), Error::BadBr);
    assert_eq!(err("a\\{1,2,3\\}"), Error::BadBr);
    assert_eq!(err("a\\{1"), Error::Brace);
    assert_eq!(err("a\\{1,"), Error::Brace);
    assert_eq!(err("a\\{99999\\}"), Error::Size);
    assert_eq!(err("a\\{32768\\}"), Error::Size);
}

#[test]
fn nl_anchors() {
    assert!(m("^a", b"ab"));
    assert!(!m("^a", b"ba"));
    assert!(m("a^", b"a^"));
    assert!(m("a$", b"ba"));
    assert!(!m("a$", b"ab"));
    assert!(m("a$b", b"a$b"));
    assert!(m("^*", b"*b"));
    assert!(!m("^*", b"a*"));
    assert!(m("\\(^a\\)", b"ab"));
    assert!(!m("\\(^a\\)", b"ba"));
    assert!(m("\\(a$\\)", b"ba"));
    assert!(m("x\\|^a", b"ab"));
    assert!(m("^$", b""));
    assert!(!m("^$", b"a"));
    assert!(m("\\<foo\\>", b"a foo b"));
    assert!(!m("\\<foo\\>", b"afoo"));
    assert!(m("\\bfoo", b"foo"));
    assert!(m("\\Boo", b"foo"));
    assert!(m("\\`a", b"ab"));
    assert!(m("b\\'", b"ab"));
}

#[test]
fn nl_backrefs() {
    assert!(m("\\(a\\)\\1", b"xaay"));
    assert!(!m("\\(a\\)\\1", b"xay"));
    assert!(m("^\\(.*\\)\\1$", b"abcabc"));
    assert!(!m("^\\(.*\\)\\1$", b"abcab"));
    assert_eq!(err("\\1"), Error::Subreg);
    assert_eq!(err("\\(a\\)\\2"), Error::Subreg);
    assert_eq!(err("\\(\\1\\)"), Error::Subreg);
    assert_eq!(err("\\(a\\)\\|\\1"), Error::Subreg);
}

#[test]
fn nl_empty_iteration_fixes_group() {
    // glibc は空の反復を 1 回だけ認め、そのときのグループの値 (空) を確定させる
    assert!(m("^\\(a*\\)*\\1x$", b"x"));
    assert!(m("\\(a*\\)*\\1x", b"x"));
    assert!(m("^\\(b*\\)*a\\1$", b"a"));
    assert!(m("^\\(a\\|\\)*\\1b", b"b"));
    assert!(m("^\\(a\\|\\)*\\1b", b"ab"));
    assert!(mu("^\\(a\\|\\)*\\1b", b"ab"));
}

#[test]
fn nl_backrefs_do_not_explode() {
    let a24 = vec![b'a'; 24];
    assert!(!m("\\(a*\\)*b\\1", &a24));
    assert!(!m("\\(a*\\)*\\(a*\\)*b\\1", &a24));
    let a2000 = vec![b'a'; 2000];
    assert!(!m("\\(a*\\)\\(a*\\)\\(a*\\)x\\1\\2\\3", &a2000));
    let mut hay = vec![b'a'; 30];
    hay.push(b'b');
    hay.extend_from_slice(&[b'a'; 10]);
    assert!(m("\\(a*\\)*b\\1", &hay));
}

#[test]
fn nl_approximation_keeps_long_backrefs() {
    // 近似の照合が 2 バイト以上の後方参照の一致を落とさない
    assert!(m("\\(ab\\)x\\1$", b"abxab"));
    assert!(!m("\\(ab\\)x\\1$", b"abxac"));
    assert!(m("\\(.*\\)x\\1$", b"abxab"));
    assert!(m("\\(.*\\)x\\1$", b"bbaxbba"));
    assert!(m("^\\([ab]*\\)x\\1$", b"abbabaxabbaba"));
    assert!(!m("^\\([ab]*\\)x\\1$", b"abbabaxabbab"));
    assert!(mu("\\(.*\\)x\\1$", "éaxéa".as_bytes()));
}

#[test]
fn nl_backrefs_on_long_lines() {
    // 開始位置ごとに状態を作り直さず、長い行でも上限に届かない (GNU は正常に処理する)
    let words = [
        "alpha", "beta", "gamma", "delta", "foo", "bar", "lorem", "ipsum",
    ];
    let line = |n: usize, last: &str| {
        let mut v = Vec::new();
        let mut i = 0;
        while v.len() < n {
            v.extend_from_slice(words[i].as_bytes());
            v.push(b' ');
            i = (i * 5 + 3) % words.len();
        }
        v.extend_from_slice(last.as_bytes());
        v
    };
    for n in [5_000, 1_000_000] {
        assert!(!m("\\(a\\|b\\).*\\1$", &line(n, "foo")), "{n}");
        assert!(m("\\(a\\|b\\).*\\1$", &line(n, "delta")), "{n}");
    }
}

#[test]
fn deep_nesting() {
    // 呼び出したスレッドのスタックには収まらない深い入れ子も受け付ける (大きなスタックの
    // スレッドで構文解析する。GNU と同じ 1 万段以上はリリースビルドで確認済み。デバッグビルドの
    // テストの時間を抑えるため、ここでは 2000 段にする)
    let n = 2_000;
    let nest = format!("{}a{}", "\\(".repeat(n), "\\)".repeat(n));
    assert!(m(&nest, b"xa"));
    assert!(!m(&nest, b"x"));
    let nest_star = format!("{}a{}", "\\(".repeat(n), "\\)*".repeat(n));
    assert!(m(&nest_star, b""));
    // 上限を超えるとエラー (GNU は 2 万段で異常終了する)
    assert_eq!(err(&"\\(".repeat(MAX_NEST + 1)), Error::Size);
    let group_stars = format!("\\(a\\){}", "*".repeat(MAX_DEPTH));
    assert_eq!(err(&group_stars), Error::Size);
    let group_stars = format!("\\(a\\){}", "*".repeat(5_000));
    assert!(m(&group_stars, b"aa"));
}

#[test]
fn stacked_postfix_operators_are_merged() {
    // 本体にグループの無い重ねた繰り返しは 1 つにまとめる (構文木が深くならない)
    let stars = format!("a{}", "*".repeat(MAX_DEPTH + 1));
    assert!(m(&stars, b"x"));
    assert!(Regex::new(b"a**\\{2\\}", P, false).is_ok());
    for (pat, yes, no) in [
        ("^a\\+*$", &b"aaa"[..], &b"b"[..]),
        ("^xa\\+\\{3\\}$", b"xaaa", b"xaa"),
        ("^xa*\\{2\\}$", b"x", b"xb"),
        ("^xa\\?*$", b"xaaaa", b"xb"),
        ("^xa\\?\\+$", b"xaa", b"xab"),
        ("^x\\{2,\\}*y$", b"y", b"xy"),
    ] {
        assert!(m(pat, yes), "{pat}");
        assert!(!m(pat, no), "{pat}");
    }
    // 上限のある繰り返しの後ろはまとめない
    assert!(!m("^\\(a\\{2,3\\}\\)*$", b"a"));
    assert!(!m("^a\\{2,3\\}*$", b"a"));
    assert!(m("^a\\{2,3\\}*$", b"aaaaa"));
}

#[test]
fn large_interval_programs() {
    // GNU が受け付ける約 600 万命令のパターン
    let re = Regex::new(b"a\\{20000\\}\\{210\\}", P, false).unwrap();
    assert!(!re.is_match(b"aaa").unwrap());
    assert_eq!(err("a\\{30000\\}\\{300\\}"), Error::Size);
    assert!(std::mem::size_of::<Inst>() <= 24);
}

#[test]
fn nl_brackets() {
    assert!(m("[]a]", b"x]"));
    assert!(m("[^a]", b"ab"));
    assert!(!m("[^a]", b"aa"));
    assert!(m("[a-]", b"-x"));
    assert!(m("[[.a.]-c]", b"b"));
    assert!(!m("[z-a]", b"za"));
    assert!(m("[[:digit:]]", b"x5"));
    assert!(!m("[[:digit:]]", b"xy"));
    assert!(m("^[[:alpha:][:space:]]*$", b"ab c"));
    assert!(m("[[=a=]b]", b"a"));
    assert!(!m("[[:alpha:]]", b"\xc3\xa9"));
    assert_eq!(err("[[.ab.]]"), Error::Collate);
    assert_eq!(err("[[:foo:]]"), Error::Ctype);
    assert_eq!(err("[[=a=]-c]"), Error::Range);
    assert_eq!(err("[[:alpha:]-z]"), Error::Range);
    assert_eq!(err("[a-c-e]"), Error::Range);
    assert_eq!(err("[]"), Error::Brack);
    assert_eq!(err("[a"), Error::Brack);
    assert_eq!(err("[[:alpha:]"), Error::Brack);
    assert_eq!(err("["), Error::BadPat);
    assert_eq!(err("[^"), Error::BadPat);
}

#[test]
fn nl_dot_and_nul() {
    assert!(!m(".", b"\0"));
    assert!(m(".", b"\0a"));
    assert!(m("[^a]", b"\0"));
    assert!(m("^.$", b"\xff"));
    assert!(!mu("^.$", b"\xff"));
    assert!(mu("^.$", "é".as_bytes()));
    assert!(!m("^.$", "é".as_bytes()));
}

#[test]
fn nl_utf8_classes() {
    assert!(mu("^[[:alpha:]]$", "é".as_bytes()));
    assert!(mu("^\\w$", "é".as_bytes()));
    assert!(!mu("[^a]", b"\xff"));
    assert!(mu("^[é]$", "é".as_bytes()));
    assert!(mu("^é*$", "éé".as_bytes()));
    assert_eq!(
        Regex::new("[a-é]".as_bytes(), P, true).unwrap_err(),
        Error::Collate
    );
}

#[test]
fn nl_errors() {
    assert_eq!(err("\\("), Error::Paren);
    assert_eq!(err("\\(a"), Error::Paren);
    assert_eq!(err("a\\)"), Error::RParen);
    assert_eq!(err("a\\"), Error::Escape);
}

// ---- 写しの間で食い違っていた挙動 (GNU 9.4 + glibc 2.39 で確認) ----

#[test]
fn invalid_byte_in_bracket_keeps_byte_mode() {
    // 角括弧式の中の不正なバイトは捨て、バイト単位の方式のまま (文字の途中から一致できる)
    let re = Regex::new(b"[\xff]*\xa9", P, true).unwrap();
    assert!(re.is_match("\u{e9}".as_bytes()).unwrap());
    let re = Regex::new(b"[a\xff]\\{0\\}\xa9", P, true).unwrap();
    assert!(re.is_match("\u{e9}".as_bytes()).unwrap());
    // 否定の角括弧式は文字単位の方式になる
    let re = Regex::new(b"[^\xff]*\xa9", P, true).unwrap();
    assert!(!re.is_match("\u{e9}".as_bytes()).unwrap());
}

#[test]
fn invalid_byte_as_range_end() {
    // 不正なバイトは範囲の端にでき、その値の文字とみなす (`[a-\xff]` は U+00E9 を含む)
    let re = Regex::new(b"[a-\xff]", P, true).unwrap();
    assert!(re.is_match("\u{e9}".as_bytes()).unwrap());
    assert!(!re.is_match("\u{100}".as_bytes()).unwrap());
    assert_eq!(
        Regex::new("[a-\u{e9}]".as_bytes(), P, true).unwrap_err(),
        Error::Collate
    );
}

#[test]
fn utf8_class_predicates() {
    // 上付き数字・分数・丸数字は alpha・alnum・\w に含まない
    for c in ["\u{b2}", "\u{bd}", "\u{2460}"] {
        assert!(!mu("^[[:alpha:]]$", c.as_bytes()), "{c}");
        assert!(!mu("^\\w$", c.as_bytes()), "{c}");
        assert!(mu("^[[:punct:]]$", c.as_bytes()), "{c}");
    }
    // ASCII 以外の 10 進数字は alpha
    assert!(mu("^[[:alpha:]]$", "\u{663}".as_bytes()));
    // タイトルケースは大文字かつ小文字
    assert!(mu("^[[:lower:]]$", "\u{1c5}".as_bytes()));
    assert!(mu("^[[:upper:]]$", "\u{1c5}".as_bytes()));
    // tac の構文でも \w は同じ判定
    let re = Regex::new(b"\\w", E, true).unwrap();
    assert_eq!(re.search_backward("\u{b2}".as_bytes()), Ok(None));
}

#[test]
fn syntax_differences() {
    // EMACS: + ? が演算子、\{ と [: はリテラル、. は改行以外 (NUL を含む)
    assert_eq!(search("[[:alpha:]]", b"x:]", false), Some((1, 3)));
    assert_eq!(search("a.b", b"a\0b", false), Some((0, 3)));
    assert_eq!(search("a.b", b"a\nb", false), None);
    // POSIX: . は NUL 以外 (改行を含む)
    let re = Regex::new(b"a.b", P, false).unwrap();
    assert_eq!(re.search_backward(b"a\nb"), Ok(Some((0, 3))));
    assert!(!m("a.b", b"a\0b"));
    assert!(m("a?", b"a?"));
    assert!(!m("ab?", b"a"));
}

#[test]
fn backrefs_with_dfa_prefilter() {
    // DFA (後方参照を任意のバイト列とみなす) で弾いた後もバックトラックで正しく判定する
    assert!(m("^\\(ab*\\)x\\1$", b"abbxabb"));
    assert!(!m("^\\(ab*\\)x\\1$", b"abbxab"));
    assert!(!m("\\(a\\)\\1z", b"aaaaaaaay"));
    let re = Regex::new(b"\\(.\\)\\1", P, false).unwrap();
    assert!(re.dfa.is_some());
    assert!(re.is_match(b"xyzzy").unwrap());
    assert!(!re.is_match(b"xyzy").unwrap());
}
