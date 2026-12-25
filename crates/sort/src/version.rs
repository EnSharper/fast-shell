//! `-V` の比較用の値。

use fsh_common::filevercmp::without_suffix;

/// `verrevcmp` (gnulib) の文字の順位: `~` < 終わり・数字 < 英字 < その他。
const RANK: [u8; 256] = {
    let mut rank = [END_RANK; 256];
    let mut next = END_RANK + 1;
    // 英字、その他の順に、文字コードの順で番号を付ける
    let mut others = false;
    loop {
        let mut c = 0;
        while c < 256 {
            let b = c as u8;
            if b != b'~' && !b.is_ascii_digit() && b.is_ascii_alphabetic() != others {
                rank[c] = next;
                next += 1;
            }
            c += 1;
        }
        if others {
            break;
        }
        others = true;
    }
    rank[b'~' as usize] = 0;
    rank
};

/// 終わりと数字の順位。
const END_RANK: u8 = 1;

/// 上位のビットから詰める 64 ビットの値。
struct Packer {
    code: u64,
    left: u32,
}

impl Packer {
    /// `v` (幅 `bits`) を詰める。いっぱいになったら `None`。
    fn put(&mut self, v: u64, bits: u32) -> Option<()> {
        let n = bits.min(self.left);
        self.code = self.code << n | v >> (bits - n);
        self.left -= n;
        (self.left > 0).then_some(())
    }
}

/// `filevercmp` の順序を保つ値 (小さければ前か等しい。等しければ比べ直す)。
///
/// 拡張子を除いた部分を、数字でない文字は順位 (8 ビット)、数字の並びは先頭の 0 を除いた
/// 桁数 (5 ビット) と各桁 (4 ビット) にして詰める。`filevercmp` は終わりを「数字の並びが 0」
/// と同じに扱うので、終わりより後ろは 0 桁の数字が続くものとして詰める。
pub fn version_prefix(s: &[u8]) -> u64 {
    let class = match s {
        [] => return 0,
        b"." => 1,
        b".." => 2,
        [b'.', ..] => 3,
        _ => 4,
    };
    let mut out = Packer { code: 0, left: 64 };
    // 詰め終わると None になる
    let _ = out
        .put(class, 3)
        .and_then(|()| pack_version(without_suffix(s), &mut out));
    out.code
}

/// 拡張子を除いた部分の途中 (数字の並びの途中でない位置) から詰めた値。先頭からその位置までが同じ
/// バイト列の行の間では、`filevercmp` の順序を保つ (小さければ前か等しい)。
pub fn version_word(s: &[u8]) -> u64 {
    let mut out = Packer { code: 0, left: 64 };
    let _ = pack_version(s, &mut out);
    out.code
}

fn pack_version(s: &[u8], out: &mut Packer) -> Option<()> {
    /// 5 ビットで表す桁数の上限。これ以上の桁数はすべて等しい値にする。
    const MAX_DIGITS: usize = 31;
    let mut rest = s;
    loop {
        while let [c, tail @ ..] = rest {
            if c.is_ascii_digit() {
                break;
            }
            out.put(u64::from(RANK[usize::from(*c)]), 8)?;
            rest = tail;
        }
        out.put(u64::from(END_RANK), 8)?;
        let zeros = rest.iter().take_while(|&&c| c == b'0').count();
        rest = &rest[zeros..];
        let n = rest.iter().take_while(|c| c.is_ascii_digit()).count();
        let digits;
        (digits, rest) = rest.split_at(n);
        out.put(n.min(MAX_DIGITS) as u64, 5)?;
        for &c in digits {
            let digit = if n < MAX_DIGITS { c - b'0' } else { 0 };
            out.put(u64::from(digit), 4)?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fsh_common::filevercmp::filevercmp;
    use std::cmp::Ordering;

    #[test]
    fn suffix() {
        for (s, want) in [
            ("a.tar.gz", "a"),
            ("a-1.2.tar.gz", "a-1.2"),
            ("a.1.c", "a.1"),
            (".a.b", ".a"),
            ("a.", "a."),
            ("a..c", "a."),
            ("a.b.~1~", "a"),
            ("a.b-c", "a.b-c"),
            ("", ""),
            (".", "."),
        ] {
            assert_eq!(without_suffix(s.as_bytes()), want.as_bytes(), "{s}");
        }
    }

    #[test]
    fn prefix_is_monotone() {
        let pieces: [&[u8]; 16] = [
            b"",
            b"a",
            b"Z",
            b"~",
            b"0",
            b"00",
            b"1",
            b"9",
            b"10",
            b".",
            b"-",
            b"\0",
            b"\xff",
            b".c",
            b".~1~",
            b"1234567890123456789012345678901234567890",
        ];
        let mut names = Vec::new();
        for a in pieces {
            for b in pieces {
                for c in pieces {
                    names.push([a, b, c].concat());
                }
            }
        }
        // 値で並べ替えた後に並べ替え直しても順序が変わらない (値が等しい組の中だけで入れ替わる)
        names.sort_by(|a, b| filevercmp(a, b));
        let codes: Vec<u64> = names.iter().map(|s| version_prefix(s)).collect();
        for (i, w) in names.windows(2).enumerate() {
            assert!(codes[i] <= codes[i + 1], "{w:?}");
            if filevercmp(&w[0], &w[1]) == Ordering::Equal {
                assert_eq!(codes[i], codes[i + 1], "{w:?}");
            }
        }
    }

    #[test]
    fn word_after_common_prefix_is_monotone() {
        use fsh_common::filevercmp::common_version_prefix;
        // 末尾は、値の 64 ビットに入り切る長さの前後を含む (英字 1 文字と数字 1 桁の大きさは違う)
        let mut tails: Vec<Vec<u8>> = Vec::new();
        for n in 0..14 {
            for unit in ["b", "7", "0", "b1", "-"] {
                for end in ["", "a", "1", "2", "~", ".", ".c", ".1", "\0"] {
                    tails.push([unit.repeat(n).as_bytes(), end.as_bytes()].concat());
                }
            }
        }
        for digits in [30, 31, 32, 33] {
            tails.push(vec![b'9'; digits]);
            tails.push([&vec![b'9'; digits - 1][..], b"8"].concat());
        }
        for head in ["x-", "lib1.2.", "a.b"] {
            let mut names: Vec<Vec<u8>> = tails
                .iter()
                .map(|t| [head.as_bytes(), t].concat())
                .collect();
            names.sort_by(|a, b| filevercmp(a, b));
            for (i, a) in names.iter().enumerate().step_by(3) {
                for b in &names[i..] {
                    let (x, y) = (without_suffix(a), without_suffix(b));
                    let same = common_version_prefix(x, y);
                    let (x, y) = (version_word(&x[same..]), version_word(&y[same..]));
                    assert!(x <= y, "{a:?} {b:?}");
                    if filevercmp(a, b) == Ordering::Equal {
                        assert_eq!(x, y, "{a:?} {b:?}");
                    }
                }
            }
        }
    }
}
