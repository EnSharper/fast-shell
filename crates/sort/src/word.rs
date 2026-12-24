//! 短いバイト列を整数に読み込む処理。
//!
//! 足りない分を 0 で埋めた配列に写してから読むと、書いた直後の部分を大きい単位で読むことになり、
//! 書き込みが終わるまで待たされる (ストアフォワーディングの失敗)。重なる 2 つの読み込みを
//! 組み合わせて、メモリを経由せずに求める。

/// `s` の先頭 8 バイト (足りなければ 0 で埋める) をビッグエンディアンで読んだ値。
#[inline(always)]
pub fn be_word(s: &[u8]) -> u64 {
    if let Some(head) = s.first_chunk::<8>() {
        return u64::from_be_bytes(*head);
    }
    let n = s.len();
    if let (Some(head), Some(tail)) = (s.first_chunk::<4>(), s.last_chunk::<4>()) {
        // 2 つの読み込みは重なる部分では同じ値なので、OR でまとめられる
        return u64::from(u32::from_be_bytes(*head)) << 32
            | u64::from(u32::from_be_bytes(*tail)) << (8 * (8 - n));
    }
    match *s {
        [] => 0,
        [a, ..] => {
            let (mid, last) = (n / 2, n - 1);
            u64::from(a) << 56
                | u64::from(s[mid]) << (8 * (7 - mid))
                | u64::from(s[last]) << (8 * (7 - last))
        }
    }
}

/// `s` の先頭 16 バイト (足りなければ 0 で埋める) を、8 バイトずつビッグエンディアンで読んだ値。
#[inline(always)]
pub fn be_words(s: &[u8]) -> (u64, u64) {
    (be_word(s), s.get(8..).map_or(0, be_word))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_zero_padded() {
        let bytes: Vec<u8> = (1..=20).map(|i| i * 12).collect();
        for n in 0..=bytes.len() {
            let mut buf = [0; 16];
            let k = n.min(16);
            buf[..k].copy_from_slice(&bytes[..k]);
            let v = u128::from_be_bytes(buf);
            assert_eq!(be_words(&bytes[..n]), ((v >> 64) as u64, v as u64), "{n}");
        }
    }
}
