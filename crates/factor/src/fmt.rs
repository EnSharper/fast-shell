//! 整数の 10 進表記 (2 桁ずつの表を使う)。

/// "00" から "99" までの 2 桁の表。
static DIGITS2: [u8; 200] = {
    let mut t = [0u8; 200];
    let mut i = 0;
    while i < 100 {
        t[2 * i] = b'0' + (i / 10) as u8;
        t[2 * i + 1] = b'0' + (i % 10) as u8;
        i += 1;
    }
    t
};

/// `v` を `buf` の末尾から書き、書き始めの位置を返す。
#[inline]
fn write_u64(buf: &mut [u8; 20], mut v: u64) -> usize {
    let mut pos = 20;
    while v >= 100 {
        let d = (v % 100) as usize;
        v /= 100;
        pos -= 2;
        buf[pos..pos + 2].copy_from_slice(&DIGITS2[2 * d..2 * d + 2]);
    }
    if v >= 10 {
        let d = v as usize;
        pos -= 2;
        buf[pos..pos + 2].copy_from_slice(&DIGITS2[2 * d..2 * d + 2]);
    } else {
        pos -= 1;
        buf[pos] = b'0' + v as u8;
    }
    pos
}

/// `v` の 10 進表記を `out` に加える。
#[inline]
pub fn push_u64(out: &mut Vec<u8>, v: u64) {
    let mut buf = [0u8; 20];
    let pos = write_u64(&mut buf, v);
    out.extend_from_slice(&buf[pos..]);
}

/// `v` (< 10^19) を 0 で埋めた 19 桁で `out` に加える。
pub fn push_u64_padded19(out: &mut Vec<u8>, v: u64) {
    let mut buf = [0u8; 20];
    let pos = write_u64(&mut buf, v);
    out.extend(std::iter::repeat_n(b'0', 19 - (20 - pos)));
    out.extend_from_slice(&buf[pos..]);
}

/// 空白に続けて `v` の 10 進表記を `out` に加える。
#[inline]
pub fn push_space_u128(out: &mut Vec<u8>, v: u128) {
    if v < 100 {
        // よく現れる小さな素因数
        let d = v as usize;
        if d < 10 {
            out.extend_from_slice(&[b' ', b'0' + d as u8]);
        } else {
            out.extend_from_slice(&[b' ', DIGITS2[2 * d], DIGITS2[2 * d + 1]]);
        }
        return;
    }
    if v < 10_000_000_000_000_000_000 {
        // 19 桁以下なので buf の先頭に空白を置く余地がある
        let mut buf = [0u8; 20];
        let pos = write_u64(&mut buf, v as u64);
        buf[pos - 1] = b' ';
        out.extend_from_slice(&buf[pos - 1..]);
        return;
    }
    out.push(b' ');
    push_u128(out, v);
}

/// `v` の 10 進表記を `out` に加える。
#[inline]
pub fn push_u128(out: &mut Vec<u8>, v: u128) {
    if let Ok(v) = u64::try_from(v) {
        push_u64(out, v);
        return;
    }
    const P19: u128 = 10_000_000_000_000_000_000;
    let lo = (v % P19) as u64;
    let rest = v / P19;
    if let Ok(mid) = u64::try_from(rest) {
        push_u64(out, mid);
    } else {
        push_u64(out, (rest / P19) as u64);
        push_u64_padded19(out, (rest % P19) as u64);
    }
    push_u64_padded19(out, lo);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format() {
        for v in [
            0u128,
            1,
            9,
            10,
            99,
            100,
            12345,
            u128::from(u64::MAX),
            u128::from(u64::MAX) + 1,
            10_000_000_000_000_000_000,
            100_000_000_000_000_000_000_000_000_000_000_000_000,
            u128::MAX,
        ] {
            let mut out = Vec::new();
            push_u128(&mut out, v);
            assert_eq!(String::from_utf8(out).unwrap(), v.to_string());
            let mut out = Vec::new();
            push_space_u128(&mut out, v);
            assert_eq!(String::from_utf8(out).unwrap(), format!(" {v}"));
        }
    }
}
