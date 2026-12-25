//! gnulib の `filevercmp.c` (バージョン番号の比較。sort の `-V`、ls の `-v`・`--sort=version`)。

use std::cmp::Ordering;

/// gnulib の `filenvercmp`: `a` と `b` をバージョン番号として比べる (長さを指定するので NUL も
/// 普通の文字として扱う)。
pub fn filevercmp(a: &[u8], b: &[u8]) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Less,
        (false, true) => return Ordering::Greater,
        _ => {}
    }
    if a[0] == b'.' {
        if b[0] != b'.' {
            return Ordering::Less;
        }
        let adot = a.len() == 1;
        let bdot = b.len() == 1;
        if adot || bdot {
            return bdot.cmp(&adot);
        }
        let adotdot = a[1] == b'.' && a.len() == 2;
        let bdotdot = b[1] == b'.' && b.len() == 2;
        if adotdot || bdotdot {
            return bdotdot.cmp(&adotdot);
        }
    } else if b[0] == b'.' {
        return Ordering::Greater;
    }
    let (pa, pb) = (without_suffix(a), without_suffix(b));
    let one_pass_only = pa.len() == a.len() && pb.len() == b.len();
    let result = verrevcmp(pa, pb);
    if result != Ordering::Equal || one_pass_only {
        result
    } else {
        verrevcmp(a, b)
    }
}

/// 拡張子 (`(\.[A-Za-z~][A-Za-z0-9~]*)*$`) を除いた部分 (gnulib の `file_prefixlen`)。
///
/// gnulib は先頭から全体を読むが、後ろから拡張子を 1 つずつ除くと、読むのは拡張子の長さだけで済む。
pub fn without_suffix(s: &[u8]) -> &[u8] {
    let mut end = s.len();
    // 先頭の文字は拡張子に含めない
    while let Some(dot) = s[..end]
        .iter()
        .rposition(|&c| !(c.is_ascii_alphanumeric() || c == b'~'))
    {
        let starts = s[..end]
            .get(dot + 1)
            .is_some_and(|&c| c.is_ascii_alphabetic() || c == b'~');
        if dot == 0 || s[dot] != b'.' || !starts {
            break;
        }
        end = dot;
    }
    &s[..end]
}

/// `a` と `b` の先頭のうち、`verrevcmp` の結果に影響しない共通の部分の長さ (共通の部分の終わりが数字の
/// 並びの途中なら、並びの先頭まで戻す)。
pub fn common_version_prefix(a: &[u8], b: &[u8]) -> usize {
    const N: usize = 8;
    let (x, y) = (a.chunks_exact(N), b.chunks_exact(N));
    let done = N * x.zip(y).take_while(|(x, y)| x == y).count();
    let rest = a[done..].iter().zip(&b[done..]);
    let same = done + rest.take_while(|(x, y)| x == y).count();
    let digits = a[..same].iter().rev().take_while(|c| c.is_ascii_digit());
    same - digits.count()
}

/// gnulib の `order`。
fn order(s: &[u8], pos: usize) -> i32 {
    if pos == s.len() {
        return -1;
    }
    let c = s[pos];
    if c.is_ascii_digit() {
        0
    } else if c.is_ascii_alphabetic() {
        i32::from(c)
    } else if c == b'~' {
        -2
    } else {
        i32::from(c) + 256
    }
}

/// gnulib の `verrevcmp`。
fn verrevcmp(s1: &[u8], s2: &[u8]) -> Ordering {
    let (l1, l2) = (s1.len(), s2.len());
    let start = common_version_prefix(s1, s2);
    let (mut p1, mut p2) = (start, start);
    while p1 < l1 || p2 < l2 {
        let mut first_diff = 0i32;
        while (p1 < l1 && !s1[p1].is_ascii_digit()) || (p2 < l2 && !s2[p2].is_ascii_digit()) {
            let c1 = order(s1, p1);
            let c2 = order(s2, p2);
            if c1 != c2 {
                return c1.cmp(&c2);
            }
            p1 += 1;
            p2 += 1;
        }
        while p1 < l1 && s1[p1] == b'0' {
            p1 += 1;
        }
        while p2 < l2 && s2[p2] == b'0' {
            p2 += 1;
        }
        while p1 < l1 && p2 < l2 && s1[p1].is_ascii_digit() && s2[p2].is_ascii_digit() {
            if first_diff == 0 {
                first_diff = i32::from(s1[p1]) - i32::from(s2[p2]);
            }
            p1 += 1;
            p2 += 1;
        }
        if p1 < l1 && s1[p1].is_ascii_digit() {
            return Ordering::Greater;
        }
        if p2 < l2 && s2[p2].is_ascii_digit() {
            return Ordering::Less;
        }
        if first_diff != 0 {
            return first_diff.cmp(&0);
        }
    }
    Ordering::Equal
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version() {
        let v = |a: &str, b: &str| filevercmp(a.as_bytes(), b.as_bytes());
        assert_eq!(v("a1", "a10"), Ordering::Less);
        assert_eq!(v("a2", "a10"), Ordering::Less);
        assert_eq!(v("1.0~rc1", "1.0"), Ordering::Less);
        assert_eq!(v(".", ".."), Ordering::Less);
        assert_eq!(v("a.tar.gz", "a.tar"), Ordering::Greater);
    }

    /// 共通する先頭を飛ばさない `verrevcmp` (gnulib の C のコードをそのまま写したもの)。
    fn plain_verrevcmp(a: &[u8], b: &[u8]) -> Ordering {
        let digit = |s: &[u8], i: usize| s.get(i).is_some_and(u8::is_ascii_digit);
        let (mut i, mut j) = (0, 0);
        while i < a.len() || j < b.len() {
            while (i < a.len() && !digit(a, i)) || (j < b.len() && !digit(b, j)) {
                let (x, y) = (order(a, i), order(b, j));
                if x != y {
                    return x.cmp(&y);
                }
                i += 1;
                j += 1;
            }
            let number = |s: &[u8], at: &mut usize| {
                let from = *at;
                while digit(s, *at) {
                    *at += 1;
                }
                let zeros = s[from..*at].iter().take_while(|&&c| c == b'0').count();
                s[from + zeros..*at].to_vec()
            };
            let (x, y) = (number(a, &mut i), number(b, &mut j));
            let o = x.len().cmp(&y.len()).then_with(|| x.cmp(&y));
            if o != Ordering::Equal {
                return o;
            }
        }
        Ordering::Equal
    }

    /// 共通する先頭の後ろに付ける部分。数字の並び・拡張子・`~`・`.` の途中で分かれる組ができる。
    fn tails() -> Vec<Vec<u8>> {
        let pieces: [&[u8]; 15] = [
            b"", b"0", b"00", b"1", b"10", b"9", b"a", b"~", b".", b"-", b".c", b".1", b".~1~",
            b"\0", b"\xff",
        ];
        let mut out = Vec::new();
        for a in pieces {
            for b in pieces {
                out.push([a, b].concat());
            }
        }
        out
    }

    #[test]
    fn skipping_common_prefix_keeps_the_result() {
        // 8 バイトずつ比べる境界の前後の長さで、数字・英字・拡張子の途中で終わる共通の先頭
        let heads: [&[u8]; 11] = [
            b"",
            b"1",
            b"abcdefg",
            b"abcdefgh",
            b"abcdef12",
            b"abcdef120",
            b"abc00000",
            b"0000000000000000",
            b"a.tar.g",
            b"a-1.2.b~",
            b"abcdefg.abcdefg.1",
        ];
        let tails = tails();
        for head in heads {
            for a in &tails {
                for b in &tails {
                    let (a, b) = ([head, a].concat(), [head, b].concat());
                    assert_eq!(verrevcmp(&a, &b), plain_verrevcmp(&a, &b), "{a:?} {b:?}");
                    let n = common_version_prefix(&a, &b);
                    assert_eq!(a[..n], b[..n]);
                    assert!(n == 0 || !a[n - 1].is_ascii_digit(), "{a:?} {b:?} {n}");
                }
            }
        }
    }

    #[test]
    fn filevercmp_is_a_total_preorder() {
        let tails = tails();
        for head in ["", ".", "a.b", "x-1.2.3456"] {
            let mut names: Vec<Vec<u8>> = tails
                .iter()
                .map(|t| [head.as_bytes(), t].concat())
                .collect();
            names.sort_by(|a, b| filevercmp(a, b));
            // 隣だけでなくすべての組で順序が合えば、推移律と反対称性を満たす
            for (i, a) in names.iter().enumerate() {
                for b in &names[i..] {
                    let o = filevercmp(a, b);
                    assert_ne!(o, Ordering::Greater, "{a:?} {b:?}");
                    assert_eq!(filevercmp(b, a), o.reverse(), "{a:?} {b:?}");
                }
            }
        }
    }

    #[test]
    fn common_prefix_goes_back_to_the_start_of_digits() {
        for (a, b, want) in [
            ("", "", 0),
            ("a", "", 0),
            ("a12", "a12", 1),
            ("a12", "a123", 1),
            ("a12b", "a12c", 1),
            ("a12bc", "a12bd", 4),
            ("12345678", "12345679", 0),
            ("abcdefgh1", "abcdefgh2", 8),
            ("a.tar.gz", "a.tar.gz~", 8),
        ] {
            let got = common_version_prefix(a.as_bytes(), b.as_bytes());
            assert_eq!(got, want, "{a} {b}");
        }
    }
}
