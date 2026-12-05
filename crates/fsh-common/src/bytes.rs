//! バイト列の高速な走査処理。

/// 一度に比較するバイト数。固定長配列 (`[u8; 64]`) として扱うことで、
/// コンパイラの自動ベクトル化 (SSE2 / AVX2 / NEON 等) が確実に効く。
/// 32 では十分にベクトル化されないことを計測で確認している。
const LANES: usize = 64;

/// `u8` のカウンタが溢れない最大のブロック (各レーン最大 255 回加算)。
const BLOCK: usize = LANES * 255;

/// `hay` に含まれる `needle` の個数を数える (`wc -l` の行数カウント等)。
pub fn count_byte(hay: &[u8], needle: u8) -> u64 {
    count_if(hay, |b| b == needle)
}

/// `hay` のうち `pred` を満たすバイトの個数を数える。
///
/// `pred` は単純な比較 (`b == x`, `(b as i8) >= -64` 等) を想定している。
/// レーンごとの `u8` カウンタに加算してからまとめて合計することで、
/// ループ全体が自動ベクトル化される。
#[inline(always)]
pub fn count_if<F: Fn(u8) -> bool + Copy>(hay: &[u8], pred: F) -> u64 {
    let mut total = 0u64;
    let mut blocks = hay.chunks_exact(BLOCK);
    for block in &mut blocks {
        total += count_block(block, pred);
    }
    total + count_block(blocks.remainder(), pred)
}

/// `BLOCK` バイト以下のブロック内で `pred` を満たすバイトを数える。
#[inline(always)]
fn count_block<F: Fn(u8) -> bool + Copy>(block: &[u8], pred: F) -> u64 {
    debug_assert!(block.len() <= BLOCK);
    let mut acc = [0u8; LANES];
    let mut chunks = block.chunks_exact(LANES);
    for chunk in &mut chunks {
        let chunk: &[u8; LANES] = chunk.try_into().expect("chunks_exact の長さは LANES");
        for (a, &b) in acc.iter_mut().zip(chunk) {
            *a = a.wrapping_add(u8::from(pred(b)));
        }
    }
    let tail = chunks.remainder().iter().filter(|&&b| pred(b)).count() as u64;
    acc.iter().map(|&x| u64::from(x)).sum::<u64>() + tail
}

#[cfg(test)]
mod tests {
    use super::*;

    fn naive(hay: &[u8], needle: u8) -> u64 {
        hay.iter().filter(|&&b| b == needle).count() as u64
    }

    #[test]
    fn empty() {
        assert_eq!(count_byte(b"", b'\n'), 0);
    }

    #[test]
    fn small() {
        assert_eq!(count_byte(b"a\nb\n\nc", b'\n'), 3);
        assert_eq!(count_byte(b"no newline", b'\n'), 0);
    }

    #[test]
    fn matches_naive_on_various_lengths() {
        // ブロック境界・レーン境界をまたぐ長さを網羅する
        let data: Vec<u8> = (0..BLOCK * 3 + 77)
            .map(|i| if i % 7 == 0 { b'\n' } else { (i % 251) as u8 })
            .collect();
        for len in [
            0,
            1,
            31,
            32,
            33,
            255,
            BLOCK - 1,
            BLOCK,
            BLOCK + 1,
            data.len(),
        ] {
            let hay = &data[..len];
            assert_eq!(count_byte(hay, b'\n'), naive(hay, b'\n'), "len={len}");
        }
    }

    #[test]
    fn count_if_predicate() {
        // UTF-8 の文字の先頭バイト (継続バイト以外) を数える
        let s = "aé日😀";
        assert_eq!(count_if(s.as_bytes(), |b| (b as i8) >= -64), 4);
    }

    #[test]
    fn all_matches_does_not_overflow_lanes() {
        let hay = vec![b'\n'; BLOCK * 2 + 5];
        assert_eq!(count_byte(&hay, b'\n'), hay.len() as u64);
    }
}
