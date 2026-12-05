//! 整数だけの列の高速な生成 (GNU seq の `seq_fast`)。
//!
//! 開始・終了の値を任意の長さの 10 進数字の文字列のまま扱い、文字列に増分 (1〜200) を
//! 足しながら出力する。浮動小数点数の計算や書式化を経ないので、桁数に制限が無く速い。

use std::io;

use crate::output::Output;

/// 先頭の 0 を取り除く (すべて 0 なら 1 つ残す)。
fn trim_leading_zeros(s: &[u8]) -> &[u8] {
    let n = s.iter().take_while(|&&c| c == b'0').count();
    if n == s.len() && n > 0 {
        &s[n - 1..]
    } else {
        &s[n..]
    }
}

/// 数字の列どうしの大小 (先頭の 0 は取り除いてあること)。
fn cmp(a: &[u8], b: &[u8]) -> std::cmp::Ordering {
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

/// 数字の列 `num` に `step` を足す。
#[inline]
fn add(num: &mut Vec<u8>, step: u64) {
    // よくある場合: 最後の桁だけが変わる
    if let Some(last) = num.last_mut() {
        if step <= u64::from(b'9' - *last) {
            *last += step as u8;
            return;
        }
    }
    let mut carry = step;
    for d in num.iter_mut().rev() {
        if carry == 0 {
            return;
        }
        let t = u64::from(*d - b'0') + carry;
        *d = b'0' + (t % 10) as u8;
        carry = t / 10;
    }
    if carry != 0 {
        let head = carry.to_string();
        num.splice(0..0, head.bytes());
    }
}

/// `a` から `b` (`None` なら無限大) までの整数を `step` ごとに出力する。
///
/// `a > b` なら何もせずに `Ok(false)` を返す (GNU と同じく、呼び出し側が汎用の処理に進む)。
/// 出力したら `Ok(true)`。`a`・`b` は 1 桁以上の 10 進数字の列。
pub fn seq_fast(
    a: &[u8],
    b: Option<&[u8]>,
    step: u64,
    sep: u8,
    out: &mut Output,
) -> io::Result<bool> {
    let a = trim_leading_zeros(a);
    let b = b.map(trim_leading_zeros);
    if b.is_some_and(|b| cmp(a, b).is_gt()) {
        return Ok(false);
    }
    let mut num = a.to_vec();
    out.buf.extend_from_slice(&num);
    loop {
        if step == 1 && num.len() >= 3 && num.ends_with(b"99") {
            // 次から下 2 桁が 00〜99 の 100 個ずつまとめて出力する
            add(&mut num, 1);
            if !past(&num, b) {
                blocks(&mut num, b, sep, out)?;
                // num は出力していない次の値
                if past(&num, b) {
                    break;
                }
                out.buf.push(sep);
                out.buf.extend_from_slice(&num);
                out.maybe_flush()?;
            }
            continue;
        }
        if step != 1 {
            if let Some(count) = b.and_then(|b| remaining(&num, b, step)) {
                // 残りの個数がわかれば、終わりとの比較を省く
                for _ in 0..count {
                    add(&mut num, step);
                    out.buf.push(sep);
                    out.buf.extend_from_slice(&num);
                    out.maybe_flush()?;
                }
                break;
            }
        }
        add(&mut num, step);
        if past(&num, b) {
            break;
        }
        out.buf.push(sep);
        out.buf.extend_from_slice(&num);
        out.maybe_flush()?;
    }
    out.buf.push(b'\n');
    Ok(true)
}

/// `num` (`b` 以下) の後に `step` ずつ足して `b` を超えない値の個数 (`u128` に収まる場合)。
fn remaining(num: &[u8], b: &[u8], step: u64) -> Option<u128> {
    let parse = |s: &[u8]| -> Option<u128> {
        if s.len() > 38 {
            return None;
        }
        Some(s.iter().fold(0u128, |v, &d| v * 10 + u128::from(d - b'0')))
    };
    Some((parse(b)? - parse(num)?) / u128::from(step))
}

/// `num` が終わり `b` を超えたか。
#[inline]
fn past(num: &[u8], b: Option<&[u8]>) -> bool {
    b.is_some_and(|b| num.len() >= b.len() && cmp(num, b).is_gt())
}

/// 下 2 桁が 00 の `num` (`b` 以下) から、100 個の値 (`区切り 値` の並び) を
/// まとめて出力することを繰り返す。`num` は出力していない次の値になる。
///
/// 100 個の行のひな形を作っておき、上位の桁が変わった分だけを書き換えて使い回す。
/// 区切りと数字を 1 つずつ書き込む場合より速い。
fn blocks(num: &mut Vec<u8>, b: Option<&[u8]>, sep: u8, out: &mut Output) -> io::Result<()> {
    let mut block: Vec<u8> = Vec::new();
    let mut block_len = 0;
    loop {
        let len = num.len();
        let prefix_len = len - 2;
        // この 100 個の最後 (下 2 桁が 99) が b 以下か
        let fits = match b {
            None => true,
            Some(b) => {
                len < b.len()
                    || (len == b.len()
                        && match num[..prefix_len].cmp(&b[..prefix_len]) {
                            std::cmp::Ordering::Less => true,
                            std::cmp::Ordering::Equal => b[prefix_len..] == *b"99",
                            std::cmp::Ordering::Greater => false,
                        })
            }
        };
        if !fits {
            return Ok(());
        }
        let line = len + 1;
        if block_len != len {
            // ひな形を作り直す (桁数が変わった)
            block.clear();
            for k in 0..100u8 {
                block.push(sep);
                block.extend_from_slice(&num[..prefix_len]);
                block.push(b'0' + k / 10);
                block.push(b'0' + k % 10);
            }
            block_len = len;
        } else {
            // 前の 100 個から変わった上位の桁だけを書き換える
            let changed = changed_from(num, prefix_len);
            for row in block.chunks_exact_mut(line) {
                row[1 + changed..1 + prefix_len].copy_from_slice(&num[changed..prefix_len]);
            }
        }
        out.buf.extend_from_slice(&block);
        out.maybe_flush()?;
        // 次の 100 個へ (上位の桁に 1 を足す。999..99 の次は桁数が増え、ひな形を作り直す)
        increment_prefix(num, prefix_len);
    }
}

/// 上位の桁 (`num[..prefix_len]`) のうち、直前の 1 の加算で変わった最初の位置。
/// 加算の直後なので、末尾から見て最初の 0 でない桁までが変わっている。
fn changed_from(num: &[u8], prefix_len: usize) -> usize {
    num[..prefix_len]
        .iter()
        .rposition(|&d| d != b'0')
        .unwrap_or(0)
}

/// `num` の上位の桁 (`num[..prefix_len]`) に 1 を足す (下 2 桁は 00 のまま)。
fn increment_prefix(num: &mut Vec<u8>, prefix_len: usize) {
    for d in num[..prefix_len].iter_mut().rev() {
        if *d == b'9' {
            *d = b'0';
        } else {
            *d += 1;
            return;
        }
    }
    num.insert(0, b'1');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_zeros() {
        assert_eq!(trim_leading_zeros(b"007"), b"7");
        assert_eq!(trim_leading_zeros(b"000"), b"0");
        assert_eq!(trim_leading_zeros(b"10"), b"10");
    }

    #[test]
    fn remaining_count() {
        assert_eq!(remaining(b"1", b"10", 3), Some(3));
        assert_eq!(remaining(b"5", b"5", 7), Some(0));
        assert_eq!(remaining(&[b'1'; 39], &[b'2'; 39], 1), None);
    }

    #[test]
    fn adds_with_carry() {
        let mut n = b"99".to_vec();
        add(&mut n, 1);
        assert_eq!(n, b"100");
        let mut n = b"9".to_vec();
        add(&mut n, 200);
        assert_eq!(n, b"209");
        let mut n = b"999".to_vec();
        add(&mut n, 200);
        assert_eq!(n, b"1199");
        let mut n = b"5".to_vec();
        add(&mut n, 3);
        assert_eq!(n, b"8");
    }
}
