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

// ---- 前向きの照合 (expr・ptx。期待値は glibc の re_match・re_search で確かめたもの) ----

/// `re_match` の一致の長さとグループの範囲 (POSIX 基本構文、C ロケール、`newline_anchor` 0)。
fn rm(pat: &str, hay: &[u8], start: usize) -> Option<Vec<Option<(usize, usize)>>> {
    let mut re = Regex::new(pat.as_bytes(), P, false).unwrap();
    re.set_newline_anchor(false);
    let caps = re.captures_at(hay, start).unwrap()?;
    let end = re.match_at(hay, start).unwrap();
    assert_eq!(
        end,
        Some(caps.whole().1),
        "match_at と captures_at の終端が異なる"
    );
    Some((0..=caps.group_count()).map(|i| caps.get(i)).collect())
}

/// `re_search` の一致とグループの範囲。
fn rs(re: &Regex, hay: &[u8], start: usize, range: usize) -> Option<Vec<Option<(usize, usize)>>> {
    let caps = re.search_forward_captures(hay, start, range).unwrap()?;
    let found = re.search_forward(hay, start, range).unwrap();
    assert_eq!(
        found,
        Some(caps.whole()),
        "search_forward と captures の範囲が異なる"
    );
    Some((0..=caps.group_count()).map(|i| caps.get(i)).collect())
}

#[test]
fn match_at_groups() {
    assert_eq!(
        rm("\\(a*\\)*", b"ab", 0),
        Some(vec![Some((0, 1)), Some((0, 1))])
    );
    assert_eq!(
        rm("\\(a\\|ab\\)\\(c\\|bcd\\)\\(d*\\)", b"abcd", 0),
        Some(vec![Some((0, 4)), Some((0, 1)), Some((1, 4)), Some((4, 4))])
    );
    // 繰り返したグループは最後の反復の値
    assert_eq!(
        rm("\\(a\\)*\\(b\\)", b"aab", 0),
        Some(vec![Some((0, 3)), Some((1, 2)), Some((2, 3))])
    );
    assert_eq!(
        rm("\\(x\\)\\{2,3\\}", b"xxxx", 0),
        Some(vec![Some((0, 3)), Some((2, 3))])
    );
    // 空の省略できる反復は前の反復の値を残す (glibc の opt_subexp)
    assert_eq!(
        rm("\\(x*\\)\\{2,3\\}", b"xxxx", 0),
        Some(vec![Some((0, 4)), Some((0, 4))])
    );
    assert_eq!(
        rm("\\(\\w\\{0,2\\}\\)\\{0,2\\}", b"ax\xff", 0),
        Some(vec![Some((0, 2)), Some((2, 2))])
    );
    // 一致に加わらなかったグループ
    assert_eq!(rm("\\(a\\)\\|b", b"b", 0), Some(vec![Some((0, 1)), None]));
    assert_eq!(rm("\\(^\\)*", b"", 0), Some(vec![Some((0, 0)), None]));
    assert_eq!(
        rm("\\B\\|\\(\\)", b"", 0),
        Some(vec![Some((0, 0)), Some((0, 0))])
    );
    assert_eq!(
        rm("\\([0-9]*\\)", b"123abc", 0),
        Some(vec![Some((0, 3)), Some((0, 3))])
    );
    // 先頭に固定する
    assert_eq!(rm("b", b"ab", 0), None);
    assert_eq!(rm("b", b"ab", 1), Some(vec![Some((1, 2))]));
    assert_eq!(rm("", b"ab", 2), Some(vec![Some((2, 2))]));
    assert_eq!(rm("", b"ab", 3), None);
    // 後方参照
    assert_eq!(
        rm("\\(a*\\)b\\1", b"xaabaa", 1),
        Some(vec![Some((1, 6)), Some((1, 3))])
    );
    assert_eq!(rm("\\(a*\\)b\\1", b"xaabaa", 0), None);
}

#[test]
fn newline_anchor() {
    // expr (newline_anchor 0): `^` `$` は対象の先頭・末尾だけ、`.` は改行にも一致する
    assert_eq!(
        rm("^\\(.*\\)$", b"ab\ncd", 0),
        Some(vec![Some((0, 5)), Some((0, 5))])
    );
    assert_eq!(rm("a$", b"a\nb", 0), None);
    let mut re = Regex::new(b"^c", P, false).unwrap();
    assert_eq!(re.search_forward(b"ab\ncd", 1, 9), Ok(Some((3, 4))));
    re.set_newline_anchor(false);
    assert_eq!(re.search_forward(b"ab\ncd", 1, 9), Ok(None));
    assert_eq!(re.search_forward(b"cd", 0, 9), Ok(Some((0, 1))));
    let mut re = Regex::new(b"b$", E, false).unwrap();
    assert_eq!(re.match_at(b"ab\nc", 1), Ok(Some(2)));
    re.set_newline_anchor(false);
    assert_eq!(re.match_at(b"ab\nc", 1), Ok(None));
    // `.` は EMACS 構文では改行に一致しない
    assert_eq!(re.match_at(b"ab\nc", 3), Ok(None));
}

#[test]
fn search_forward_leftmost_longest() {
    let re = Regex::new(b"\\(.\\+\\)\\{0,2\\}[a-c]", P, false).unwrap();
    assert_eq!(
        rs(&re, b"AxaA", 0, 6),
        Some(vec![Some((0, 3)), Some((1, 2))])
    );
    let re = Regex::new(b"\\(\\|[ab]\\)\\{0,2\\}", P, false).unwrap();
    assert_eq!(rs(&re, b"a", 0, 4), Some(vec![Some((0, 1)), Some((1, 1))]));
    // 最も左の開始位置で最長
    let re = Regex::new(b"ab*\\|b*c", E, false).unwrap();
    assert_eq!(re.search_forward(b"xbbcabb", 0, 7), Ok(Some((1, 4))));
    // 開始位置の範囲
    let re = Regex::new(b"cd", P, false).unwrap();
    assert_eq!(re.search_forward(b"abxcd", 0, 2), Ok(None));
    assert_eq!(re.search_forward(b"abxcd", 0, 3), Ok(Some((3, 5))));
    assert_eq!(re.search_forward(b"abxcd", 4, 3), Ok(None));
    assert_eq!(re.search_forward(b"abxcd", 6, 3), Ok(None));
    // 後方参照
    let re = Regex::new(b"\\(a*\\)b\\1", P, false).unwrap();
    assert_eq!(
        rs(&re, b"xaabaab", 0, 9),
        Some(vec![Some((1, 6)), Some((1, 3))])
    );
    let re = Regex::new(b"\\(.\\)\\1", P, false).unwrap();
    assert_eq!(re.search_forward(b"abcddx", 0, 9), Ok(Some((3, 5))));
    assert_eq!(re.search_forward(b"abcd", 0, 9), Ok(None));
    // ptx の既定の文の終わり (EMACS 構文)
    let re = Regex::new(b"[.?!][]\"')}]*\\($\\|\t\\|  \\)[ \t\n]*", E, false).unwrap();
    assert_eq!(re.search_forward(b"a b. c.  d", 0, 10), Ok(Some((6, 9))));
    assert_eq!(re.search_forward(b"a b.\nc", 0, 6), Ok(Some((3, 5))));
    assert_eq!(re.search_forward(b"a b.c", 0, 5), Ok(None));
}

#[test]
fn forward_utf8() {
    // 文字単位の方式では文字の途中から始めない
    let re = Regex::new(".".as_bytes(), P, true).unwrap();
    assert_eq!(re.match_at("é".as_bytes(), 1), Ok(None));
    let re = Regex::new("[é]".as_bytes(), P, true).unwrap();
    assert_eq!(re.search_forward("xéé".as_bytes(), 2, 5), Ok(Some((3, 5))));
    let re = Regex::new("\\(.\\)\\(.\\)".as_bytes(), P, true).unwrap();
    assert_eq!(
        rs(&re, "éa".as_bytes(), 0, 0),
        Some(vec![Some((0, 3)), Some((0, 2)), Some((2, 3))])
    );
    // バイト単位の方式 (glibc の optimize_utf8) ではどのバイトからも始められる
    let re = Regex::new(b"a*", P, true).unwrap();
    assert_eq!(re.search_forward("éb".as_bytes(), 1, 5), Ok(Some((1, 1))));
}

#[test]
fn toupper_translation() {
    let re = Regex::new_toupper(b"[a-c]\\+", P, false).unwrap();
    assert_eq!(re.search_forward(b"xyzBAd", 0, 9), Ok(Some((3, 5))));
    let re = Regex::new_toupper(b"[[:lower:]]*", P, false).unwrap();
    assert_eq!(re.match_at(b"aBc1", 0), Ok(Some(3)));
    // 後方参照も大文字にして比べる
    let re = Regex::new_toupper(b"\\(b\\)\\1", E, false).unwrap();
    assert_eq!(re.match_at(b"bB", 0), Ok(Some(2)));
    // エスケープした英小文字は変換しないので、どの文字にも一致しない
    let re = Regex::new_toupper(b"\\a", E, false).unwrap();
    assert_eq!(re.search_forward(b"aA", 0, 2), Ok(None));
    // UTF-8 では glibc と同じく文字単位の方式になる
    let re = Regex::new_toupper(b"x*", E, true).unwrap();
    assert_eq!(re.search_forward("éb".as_bytes(), 1, 5), Ok(Some((2, 2))));
    // 変換しない場合
    let re = Regex::new(b"[a-c]\\+", P, false).unwrap();
    assert_eq!(re.search_forward(b"xyzBAd", 0, 9), Ok(None));
}

#[test]
fn forward_state_limit() {
    // 状態の数が上限を超えたら、glibc の -2 にならってエラーにする
    let mut re = Regex::new(b"\\(a*\\)\\(a*\\)x\\1\\2y", E, false).unwrap();
    re.state_limit = Some(1000);
    let mut hay = vec![b'a'; 100];
    hay.extend_from_slice(b"xby");
    assert_eq!(re.match_at(&hay, 0), Err(SearchError));
    assert_eq!(re.search_forward(&hay, 0, hay.len()), Err(SearchError));
    re.state_limit = None;
    assert_eq!(re.match_at(&hay, 0), Ok(None));
    assert_eq!(re.search_forward(&hay, 0, hay.len()), Ok(None));
    // グループの範囲を求める探索も同じ上限を使う
    let mut re = Regex::new(b"\\(a*\\)*\\(a*\\)*b", P, false).unwrap();
    let mut hay = vec![b'a'; 100];
    hay.push(b'b');
    assert!(re.captures_at(&hay, 0).unwrap().is_some());
    re.state_limit = Some(10);
    assert_eq!(re.captures_at(&hay, 0), Err(SearchError));
    assert_eq!(re.match_at(&hay, 0), Ok(Some(101)));
}

#[test]
fn captures_on_long_input_without_backrefs() {
    // 命令の多いパターン・長い対象でも、後方参照が無ければ状態の数の上限に当たらない
    let cases: [(&[u8], usize); 3] = [
        (b"\\([ab]*\\)\\{1,20\\}$", 30_000),
        (b"\\([ab]*\\)\\{1,5\\}$", 130_000),
        (b"\\(a\\|b\\)*\\(a\\|b\\)*\\(a\\|b\\)*$", 1_000_000),
    ];
    for (pat, len) in cases {
        let mut re = Regex::new(pat, P, false).unwrap();
        re.set_newline_anchor(false);
        let hay = b"ab".repeat(len / 2);
        let caps = re.captures_at(&hay, 0).unwrap().unwrap();
        assert_eq!(caps.whole(), (0, hay.len()));
        assert!(caps.get(1).is_some());
    }
    // 両方の枝が一致に届く分岐の多い長い一致 (調べ残した経路のスタックが大きくなる)
    let re = Regex::new(b"\\(\\(a\\|\\)*\\(b\\|\\)*\\)*$", P, false).unwrap();
    let hay = b"ab".repeat(50_000);
    let caps = re.captures_at(&hay, 0).unwrap().unwrap();
    assert_eq!(
        (1..=3).map(|i| caps.get(i)).collect::<Vec<_>>(),
        [
            Some((99_998, 100_000)),
            Some((99_998, 99_999)),
            Some((99_999, 100_000))
        ]
    );
    // glibc で確かめた値
    let mut re = Regex::new(b"\\([ab]*\\)\\{1,5\\}$", P, false).unwrap();
    re.set_newline_anchor(false);
    let hay = b"ab".repeat(1000);
    let caps = re.captures_at(&hay, 0).unwrap().unwrap();
    assert_eq!(caps.get(1), Some((2000, 2000)));
    let re = Regex::new(b"\\(a\\|b\\)*\\(a\\|b\\)*$", P, false).unwrap();
    let caps = re.captures_at(&hay, 0).unwrap().unwrap();
    assert_eq!((caps.get(1), caps.get(2)), (Some((1999, 2000)), None));
}

#[test]
fn toupper_utf8_does_not_start_mid_char() {
    let re = Regex::new_toupper(b"", P, true).unwrap();
    assert_eq!(re.search_forward("é".as_bytes(), 1, 5), Ok(Some((2, 2))));
    assert_eq!(re.match_at("é".as_bytes(), 1), Ok(None));
    let caps = re.search_forward_captures("é".as_bytes(), 1, 5).unwrap();
    assert_eq!(caps.map(|c| c.whole()), Some((2, 2)));
    let re = Regex::new_toupper(b"\xa9", P, true).unwrap();
    assert_eq!(re.search_forward("éé".as_bytes(), 0, 5), Ok(None));
    assert_eq!(re.search_forward_captures("éé".as_bytes(), 0, 5), Ok(None));
}

/// DFA を使わない (Pike VM だけの) 前向きの探索の結果。
fn search_pike(pat: &[u8], hay: &[u8], start: usize, range: usize) -> Option<(usize, usize)> {
    let mut re = Regex::new(pat, E, false).unwrap();
    re.anchored_dfa = None;
    re.search_forward(hay, start, range).unwrap()
}

#[test]
fn forward_dfa_falls_back_to_pike() {
    // 一致しない開始位置ごとに遠くまで読む: 読んだ量が上限を超えたら Pike VM に任せる
    let pat = b"a[^x]*b";
    let mut hay = vec![b'a'; 3000];
    hay.extend_from_slice(b"xab");
    let re = Regex::new(pat, E, false).unwrap();
    assert!(re.anchored_dfa.is_some());
    assert_eq!(
        re.search_forward(&hay, 0, hay.len()),
        Ok(Some((3001, 3003)))
    );
    assert_eq!(search_pike(pat, &hay, 0, hay.len()), Some((3001, 3003)));
    hay.truncate(3001);
    assert_eq!(re.search_forward(&hay, 0, hay.len()), Ok(None));
    assert_eq!(re.search_forward(&hay, 0, 10), Ok(None));
    // 状態が多すぎて作り直しが続いた後も同じ結果になる
    let pat = [&b"[ab]*a"[..], &b"[ab]".repeat(20), b"c"].concat();
    let pat = &pat[..];
    let re = Regex::new(pat, E, false).unwrap();
    let mut x = 12345u32;
    for _ in 0..80 {
        let hay: Vec<u8> = (0..10_000)
            .map(|_| {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
                match x >> 16 & 4095 {
                    0 => b'c',
                    1 => b'x',
                    k if k % 2 == 0 => b'a',
                    _ => b'b',
                }
            })
            .collect();
        assert_eq!(
            re.search_forward(&hay, 0, hay.len()).unwrap(),
            search_pike(pat, &hay, 0, hay.len())
        );
        assert_eq!(
            re.match_at(&hay, 0).unwrap(),
            search_pike(pat, &hay, 0, 0).map(|(_, e)| e)
        );
    }
    let dfa = re.anchored_dfa.as_ref().unwrap().borrow();
    assert!(
        dfa.resets() >= super::dfa::DFA_MAX_ANCHORED_RESETS,
        "{}",
        dfa.resets()
    );
}

/// U+10FFFF を超える並び (U+7FFFFFFF まで) は、glibc と同じく 1 文字として扱う
/// (glibc 2.39 の C.UTF-8 の `re_match` で確かめた結果)。
#[test]
fn beyond_unicode() {
    let end = |pat: &[u8], hay: &[u8]| {
        let re = Regex::new(pat, Syntax::POSIX_BASIC_LENIENT, true).unwrap();
        re.match_at(hay, 0).unwrap()
    };
    let chars: [&[u8]; 6] = [
        b"\xf4\x90\x80\x80",
        b"\xf7\xbf\xbf\xbf",
        b"\xf8\x88\x80\x80\x80",
        b"\xfb\xbf\xbf\xbf\xbf",
        b"\xfc\x84\x80\x80\x80\x80",
        b"\xfd\xbf\xbf\xbf\xbf\xbf",
    ];
    for c in chars {
        let n = Some(c.len());
        for pat in [&b"."[..], b"[^a]", b"[^[:alpha:]]", b"\\W", b"\\S"] {
            assert_eq!(end(pat, c), n, "{pat:?} {c:x?}");
        }
        for class in ["alpha", "print", "graph", "punct", "cntrl", "space"] {
            let pat = format!("[[:{class}:]]");
            assert_eq!(end(pat.as_bytes(), c), None, "{pat} {c:x?}");
        }
        // パターンの中でも 1 文字 (角括弧式の要素と、繰り返しの対象)
        assert_eq!(end(&[b"[", c, b"]"].concat(), c), n);
        assert_eq!(end(&[c, b"*"].concat(), &c.repeat(3)), Some(3 * c.len()));
        // 文字の途中からは一致しない (`\w` 等を含むパターンは文字単位で照合する)
        let re = Regex::new(b"[^a]b", Syntax::POSIX_BASIC_LENIENT, true).unwrap();
        let hay = [c, b"b"].concat();
        assert_eq!(re.match_at(&hay, 1).unwrap(), None);
        assert_eq!(
            re.search_forward(&hay, 0, hay.len()).unwrap(),
            Some((0, hay.len()))
        );
        // 直前・直後の文字による単語の境界
        let hay = [c, b"x", c].concat();
        let re = Regex::new(b"\\bx\\b", Syntax::POSIX_BASIC_LENIENT, true).unwrap();
        assert_eq!(
            re.search_forward(&hay, 0, hay.len()).unwrap(),
            Some((c.len(), c.len() + 1))
        );
    }
    // サロゲートと冗長な表現は不正なバイト
    for bad in [
        &b"\xed\xa0\x80"[..],
        b"\xf0\x8f\xbf\xbf",
        b"\xf8\x87\xbf\xbf\xbf",
    ] {
        assert_eq!(end(b"[^a]", bad), None, "{bad:x?}");
        assert_eq!(end(b"\\W", bad), None, "{bad:x?}");
    }
}

/// [`Regex::search_backward`] は、各開始位置を後ろから Pike VM で照合した結果と同じ
/// (固定の文字列・必ず含まれる文字列・DFA による近道の確認)。
#[test]
fn search_backward_shortcuts() {
    let patterns = [
        "a",
        "ab",
        "aab",
        "b\n",
        "a*b",
        "a.*b",
        "a.*ab",
        "ab.*",
        "[ab]ab*",
        "a+ab",
        "ab\\|b",
        "a*",
        "\\(ab\\)*",
        "\\(ab\\)*\nab",
        "^ab",
        "ab$",
        "^ab$",
        "^$",
        "a^",
        "\\bab",
        "ab\\b",
        "\\`ab",
        "ab\\'",
        "é",
        "aé",
        "[é]b",
        ".b",
        "[^a]b",
        "x.*ab",
    ];
    let atoms = ["a", "b", "ab", "\n", "é", "x", "\u{3042}"];
    let mut seed = 1u32;
    for pat in patterns {
        for utf8 in [false, true] {
            let re = Regex::new(pat.as_bytes(), E, utf8).unwrap();
            for _ in 0..200 {
                let mut hay = String::new();
                for _ in 0..12 {
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    // 最後の 1 つは何も加えない
                    hay.push_str(atoms.get((seed >> 16) as usize % 8).unwrap_or(&""));
                }
                let hay = hay.as_bytes();
                let expected = (0..hay.len()).rev().find_map(|s| {
                    if re.mode == Mode::Utf8Chars && !is_char_boundary(hay, s) {
                        return None;
                    }
                    let end = re.pike.borrow_mut().run(&re, hay, s)?;
                    Some((s, end))
                });
                assert_eq!(
                    re.search_backward(hay),
                    Ok(expected),
                    "{pat:?} {utf8} {hay:?}"
                );
            }
        }
    }
}
