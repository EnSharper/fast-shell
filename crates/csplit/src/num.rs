//! 符号付きの数値の解析 (gnulib の `xstrtoimax` と `xdectoimax`)。
//!
//! fsh-common の `xstrtol` は符号なし (`xstrtoumax`) だけなので、csplit が使う符号付きの版を
//! ここに置く (共通化の候補)。

use fsh_common::ctype::is_space;
use fsh_common::xstrtol::{Status, EOVERFLOW_MESSAGE, ERANGE_MESSAGE};

/// gnulib の `xstrtoimax (s, nullptr, 10, &val, "")` (接尾辞を許さない)。
///
/// 値と状態を返す。あふれた場合は `i64::MAX` / `i64::MIN` に飽和する。
pub fn xstrtoimax(s: &[u8]) -> (i64, Status) {
    // C 文字列と同じく NUL で終わるものとして扱う
    let s = match s.iter().position(|&c| c == 0) {
        Some(n) => &s[..n],
        None => s,
    };
    let mut i = 0;
    while i < s.len() && is_space(s[i]) {
        i += 1;
    }
    let negative = s.get(i) == Some(&b'-');
    if matches!(s.get(i), Some(b'+' | b'-')) {
        i += 1;
    }
    let digits_start = i;
    let mut mag: u64 = 0;
    let mut overflow = false;
    while let Some(&c @ b'0'..=b'9') = s.get(i) {
        match mag
            .checked_mul(10)
            .and_then(|v| v.checked_add(u64::from(c - b'0')))
        {
            Some(v) => mag = v,
            None => overflow = true,
        }
        i += 1;
    }
    if i == digits_start {
        return (0, Status::Invalid);
    }
    let value = if negative {
        if overflow || mag > i64::MIN.unsigned_abs() {
            overflow = true;
            i64::MIN
        } else {
            0i64.wrapping_sub_unsigned(mag)
        }
    } else if overflow || mag > i64::MAX as u64 {
        overflow = true;
        i64::MAX
    } else {
        mag as i64
    };
    let status = match (overflow, i < s.len()) {
        (false, false) => Status::Ok,
        (true, false) => Status::Overflow,
        (false, true) => Status::InvalidSuffixChar,
        (true, true) => Status::InvalidSuffixCharWithOverflow,
    };
    (value, status)
}

/// gnulib の `xdectoimax (s, min, max, "", ...)` の判定。
///
/// エラーなら、GNU がメッセージの末尾に付ける `strerror(errno)` の文言 (付けない場合は
/// `None`) を返す。
pub fn xdectoimax(s: &[u8], min: i64, max: i64) -> Result<i64, Option<&'static str>> {
    let (v, status) = xstrtoimax(s);
    match status {
        Status::Ok if min <= v && v <= max => Ok(v),
        Status::Ok => {
            let half = i64::from(i32::MAX / 2);
            if v > half || v < i64::from(i32::MIN / 2) {
                Err(Some(EOVERFLOW_MESSAGE))
            } else {
                Err(Some(ERANGE_MESSAGE))
            }
        }
        Status::Overflow => Err(Some(EOVERFLOW_MESSAGE)),
        _ => Err(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse() {
        assert_eq!(xstrtoimax(b"12"), (12, Status::Ok));
        assert_eq!(xstrtoimax(b" -3"), (-3, Status::Ok));
        assert_eq!(xstrtoimax(b"+3"), (3, Status::Ok));
        assert_eq!(xstrtoimax(b"3x"), (3, Status::InvalidSuffixChar));
        assert_eq!(xstrtoimax(b""), (0, Status::Invalid));
        assert_eq!(xstrtoimax(b"-"), (0, Status::Invalid));
        assert_eq!(xstrtoimax(b"-9223372036854775808"), (i64::MIN, Status::Ok));
        assert_eq!(
            xstrtoimax(b"9223372036854775808"),
            (i64::MAX, Status::Overflow)
        );
        assert_eq!(
            xstrtoimax(b"-99999999999999999999x"),
            (i64::MIN, Status::InvalidSuffixCharWithOverflow)
        );
    }

    #[test]
    fn dec() {
        let max = i64::from(i32::MAX);
        assert_eq!(xdectoimax(b"5", 0, max), Ok(5));
        assert_eq!(xdectoimax(b"-1", 0, max), Err(Some(ERANGE_MESSAGE)));
        assert_eq!(
            xdectoimax(b"-99999999999", 0, max),
            Err(Some(EOVERFLOW_MESSAGE))
        );
        assert_eq!(
            xdectoimax(b"99999999999", 0, max),
            Err(Some(EOVERFLOW_MESSAGE))
        );
        assert_eq!(xdectoimax(b"x", 0, max), Err(None));
    }
}
