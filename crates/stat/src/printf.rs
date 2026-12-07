//! 書式の指定子の出力 (stat.c の `make_format`・`out_string`・`out_int`・`out_uint`・
//! `out_uint_o`・`out_uint_x`・`out_minus_zero`・`out_epoch_sec` と、それが使う C の `printf`)。
//!
//! GNU は `%` からの接頭辞 (フラグ・幅・精度) のうち、指定子ごとに許すフラグだけを残し、
//! 変換文字を付け直して `printf` に渡す。ここでは接頭辞を解析して同じ結果を直接作る。
//!
//! - 桁区切りのフラグ `'` は受け付けるが、C・POSIX・C.UTF-8 ロケールと同じく区切りを入れない。
//! - 小数点は常に `.` (C ロケールの `localeconv ()->decimal_point`)。
//! - 幅か精度が `INT_MAX` を超える場合、glibc の `printf` は `EOVERFLOW` で何も出力しないため、
//!   同じく何も出力しない。

/// `printf` のフラグとして接頭辞に書ける文字 (stat.c の `printf_flags`)。
const PRINTF_FLAGS: &[u8] = b"'-+ #0I";

/// 符号付き整数 (`out_int`) で残すフラグ。
pub const INT_FLAGS: &[u8] = b"'-+ 0";
/// 符号無し整数 (`out_uint`) で残すフラグ。
pub const UINT_FLAGS: &[u8] = b"'-0";
/// 8 進数・16 進数 (`out_uint_o`・`out_uint_x`) で残すフラグ。
pub const RADIX_FLAGS: &[u8] = b"-#0";
/// 文字列 (`out_string`) で残すフラグ。
pub const STRING_FLAGS: &[u8] = b"-";

/// `int` の最大値。幅・精度がこれを超えると glibc の `printf` は失敗する。
const INT_MAX: u64 = i32::MAX as u64;

/// 解析した接頭辞 (`make_format` で残したフラグと、幅・精度)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Spec {
    pub minus: bool,
    pub plus: bool,
    pub space: bool,
    pub zero: bool,
    pub alt: bool,
    pub width: u64,
    pub precision: Option<u64>,
}

impl Spec {
    /// `%` で始まる接頭辞を解析し、`allowed` に無いフラグを除く (`make_format`)。
    ///
    /// 幅か精度が `INT_MAX` を超えれば `None` (`printf` が失敗して何も出力しない)。
    pub fn parse(prefix: &[u8], allowed: &[u8]) -> Option<Spec> {
        let mut spec = Spec::default();
        let mut i = 1;
        while let Some(&c) = prefix.get(i) {
            if !PRINTF_FLAGS.contains(&c) {
                break;
            }
            if allowed.contains(&c) {
                match c {
                    b'-' => spec.minus = true,
                    b'+' => spec.plus = true,
                    b' ' => spec.space = true,
                    b'0' => spec.zero = true,
                    b'#' => spec.alt = true,
                    _ => {}
                }
            }
            i += 1;
        }
        let (width, rest) = digits(&prefix[i..]);
        spec.width = width;
        if let Some((b'.', rest)) = rest.split_first() {
            spec.precision = Some(digits(rest).0);
        }
        if spec.width > INT_MAX || spec.precision.is_some_and(|p| p > INT_MAX) {
            return None;
        }
        Some(spec)
    }
}

/// 先頭の数字の並びの値 (上限で飽和する) と残り。
fn digits(s: &[u8]) -> (u64, &[u8]) {
    let n = s.iter().take_while(|c| c.is_ascii_digit()).count();
    let value = s[..n].iter().fold(0u64, |acc, &c| {
        acc.saturating_mul(10).saturating_add(u64::from(c - b'0'))
    });
    (value, &s[n..])
}

/// `strtol` で数字の並びを読み、`INT_MAX` で頭打ちにする (out_epoch_sec の幅・精度)。
fn int_digits(s: &[u8]) -> i64 {
    digits(s).0.min(INT_MAX) as i64
}

/// `body` (符号・`0x`・数字) を幅に合わせて出力し、出力したバイト数を返す。
///
/// `zero_pad` が真なら符号と `0x` の後ろを `0` で埋める。
fn pad_number(out: &mut Vec<u8>, spec: &Spec, sign: &[u8], digits: &[u8], zero_pad: bool) -> i64 {
    let len = (sign.len() + digits.len()) as u64;
    let fill = spec.width.saturating_sub(len) as usize;
    if spec.minus {
        out.extend_from_slice(sign);
        out.extend_from_slice(digits);
        out.resize(out.len() + fill, b' ');
    } else if zero_pad {
        out.extend_from_slice(sign);
        out.resize(out.len() + fill, b'0');
        out.extend_from_slice(digits);
    } else {
        out.resize(out.len() + fill, b' ');
        out.extend_from_slice(sign);
        out.extend_from_slice(digits);
    }
    (len + fill as u64) as i64
}

/// 精度 (最小の桁数) を適用した数字の並び。値が 0 で精度が 0 なら空。
fn with_precision(mut s: Vec<u8>, precision: Option<u64>, zero: bool) -> Vec<u8> {
    match precision {
        Some(0) if zero => Vec::new(),
        Some(p) if (s.len() as u64) < p => {
            let mut v = vec![b'0'; p as usize - s.len()];
            v.append(&mut s);
            v
        }
        _ => s,
    }
}

/// 整数の変換 (`%d`・`%u`・`%o`・`%x`) を出力し、出力したバイト数を返す (失敗は -1)。
fn integer(
    out: &mut Vec<u8>,
    prefix: &[u8],
    allowed: &[u8],
    neg: bool,
    abs: u64,
    radix: u32,
) -> i64 {
    let Some(spec) = Spec::parse(prefix, allowed) else {
        return -1;
    };
    let raw = match radix {
        8 => format!("{abs:o}"),
        16 => format!("{abs:x}"),
        _ => abs.to_string(),
    };
    let mut digits = with_precision(raw.into_bytes(), spec.precision, abs == 0);
    let mut sign: Vec<u8> = Vec::new();
    if neg {
        sign.push(b'-');
    } else if spec.plus {
        sign.push(b'+');
    } else if spec.space {
        sign.push(b' ');
    }
    if spec.alt {
        if radix == 8 && digits.first() != Some(&b'0') {
            digits.insert(0, b'0');
        } else if radix == 16 && abs != 0 {
            sign.extend_from_slice(b"0x");
        }
    }
    let zero_pad = spec.zero && spec.precision.is_none();
    pad_number(out, &spec, &sign, &digits, zero_pad)
}

/// `out_int`: 符号付きの 10 進数。
pub fn out_int(out: &mut Vec<u8>, prefix: &[u8], v: i64) -> i64 {
    integer(out, prefix, INT_FLAGS, v < 0, v.unsigned_abs(), 10)
}

/// `out_uint`: 符号無しの 10 進数。
pub fn out_uint(out: &mut Vec<u8>, prefix: &[u8], v: u64) -> i64 {
    integer(out, prefix, UINT_FLAGS, false, v, 10)
}

/// `out_uint_o`: 8 進数。
pub fn out_uint_o(out: &mut Vec<u8>, prefix: &[u8], v: u64) {
    integer(out, prefix, RADIX_FLAGS, false, v, 8);
}

/// `out_uint_x`: 16 進数 (小文字)。
pub fn out_uint_x(out: &mut Vec<u8>, prefix: &[u8], v: u64) {
    integer(out, prefix, RADIX_FLAGS, false, v, 16);
}

/// `out_string`: 文字列 (精度はバイト数で切り詰める)。
pub fn out_string(out: &mut Vec<u8>, prefix: &[u8], s: &[u8]) {
    let Some(spec) = Spec::parse(prefix, STRING_FLAGS) else {
        return;
    };
    let s = match spec.precision {
        Some(p) if (p as usize) < s.len() => &s[..p as usize],
        _ => s,
    };
    pad_number(out, &spec, b"", s, false);
}

/// `out_minus_zero`: `printf ("%.0f", -0.25)` (`-0`) を出力し、バイト数を返す。
fn out_minus_zero(out: &mut Vec<u8>, prefix: &[u8]) -> i64 {
    let Some(spec) = Spec::parse(prefix, INT_FLAGS) else {
        return -1;
    };
    // 浮動小数点数の `0` フラグは精度があっても効く (ここでは精度は常に 0)
    pad_number(out, &spec, b"-", b"0", spec.zero)
}

/// `out_epoch_sec`: エポックからの秒数を `printf` の `%f` のように出力する。
///
/// 精度 (`%.3Y`) は小数部の桁数 (`.` だけなら 9)、幅は小数部を含めた全体の幅になる。
/// GNU の幅の扱い (整数部の幅を計算し直し、残りを小数部の後ろの空白で埋める) をそのまま移植する。
pub fn out_epoch_sec(out: &mut Vec<u8>, prefix: &[u8], sec: i64, nsec: i64) {
    let mut sec = sec;
    let mut sec_prefix: Vec<u8> = prefix.to_vec();
    let mut width: i64 = 0;
    let mut precision: i64 = 0;
    if let Some(dot) = prefix.iter().position(|&c| c == b'.') {
        sec_prefix.truncate(dot);
        let after = &prefix[dot + 1..];
        precision = if after.first().is_some_and(u8::is_ascii_digit) {
            int_digits(after)
        } else {
            9
        };
        if precision != 0 && prefix[dot - 1].is_ascii_digit() {
            // 小数点の前の数字の並び (先頭の `0` フラグも含む) を幅として読む
            let mut p = dot - 1;
            while prefix[p - 1].is_ascii_digit() {
                p -= 1;
            }
            width = int_digits(&prefix[p..dot]);
            if 1 < width {
                p += usize::from(prefix[p] == b'0');
                sec_prefix = prefix[..p].to_vec();
                // 小数点の幅 (1) を除く
                let w_d = width - 1;
                if 1 < w_d {
                    let w = w_d - precision;
                    if 1 < w {
                        let mut frac_left_adjust = false;
                        let mut dst = Vec::with_capacity(p + 10);
                        for &c in &prefix[..p] {
                            if c == b'-' {
                                frac_left_adjust = true;
                            } else {
                                dst.push(c);
                            }
                        }
                        if !frac_left_adjust {
                            dst.extend_from_slice(w.to_string().as_bytes());
                        }
                        sec_prefix = dst;
                    }
                }
            }
        }
    }

    let divisor = 10i64.pow(9u32.saturating_sub(precision.clamp(0, 9) as u32));
    let mut frac_sec = nsec / divisor;
    let mut minus_zero = false;
    if sec < 0 && nsec != 0 {
        let frac_sec_modulus = 1_000_000_000 / divisor;
        frac_sec = frac_sec_modulus - frac_sec - i64::from(nsec % divisor != 0);
        sec += i64::from(frac_sec != 0);
        minus_zero = sec == 0;
    }
    let int_len = if minus_zero {
        out_minus_zero(out, &sec_prefix)
    } else {
        out_int(out, &sec_prefix, sec)
    };

    if precision != 0 {
        let prec = precision.min(9);
        let trailing_prec = precision - prec;
        let ilen = int_len.max(0);
        let trailing_width = if ilen < width && 1 < width - ilen {
            width - ilen - 1 - prec
        } else {
            0
        };
        out.push(b'.');
        out.extend_from_slice(format!("{frac_sec:0w$}", w = prec as usize).as_bytes());
        // printf ("%-*.*d", trailing_width, trailing_prec, 0): 負の幅も左寄せになる
        let zeros = trailing_prec as usize;
        out.resize(out.len() + zeros, b'0');
        let fill = (trailing_width.unsigned_abs() as usize).saturating_sub(zeros);
        out.resize(out.len() + fill, b' ');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(f: impl FnOnce(&mut Vec<u8>)) -> String {
        let mut v = Vec::new();
        f(&mut v);
        String::from_utf8(v).unwrap()
    }

    #[test]
    fn integers() {
        assert_eq!(
            s(|o| {
                out_int(o, b"%", -5);
            }),
            "-5"
        );
        assert_eq!(
            s(|o| {
                out_int(o, b"%05", -5);
            }),
            "-0005"
        );
        assert_eq!(
            s(|o| {
                out_int(o, b"%-5", 5);
            }),
            "5    "
        );
        assert_eq!(
            s(|o| {
                out_int(o, b"%+5", 5);
            }),
            "   +5"
        );
        assert_eq!(
            s(|o| {
                out_int(o, b"% .3", 5);
            }),
            " 005"
        );
        assert_eq!(
            s(|o| {
                out_int(o, b"%.0", 0);
            }),
            ""
        );
        assert_eq!(
            s(|o| {
                out_int(o, b"%#05", 5);
            }),
            "00005"
        );
        assert_eq!(
            s(|o| {
                out_uint(o, b"%+ 5", 5);
            }),
            "    5"
        );
        assert_eq!(s(|o| out_uint_o(o, b"%#", 0o644)), "0644");
        assert_eq!(s(|o| out_uint_o(o, b"%#", 0)), "0");
        assert_eq!(s(|o| out_uint_o(o, b"%#.0", 0)), "0");
        assert_eq!(s(|o| out_uint_x(o, b"%#08", 0xab)), "0x0000ab");
        assert_eq!(s(|o| out_uint_x(o, b"%#", 0)), "0");
        assert_eq!(s(|o| out_string(o, b"%-6.2", b"abcd")), "ab    ");
        assert_eq!(s(|o| out_string(o, b"%06", b"ab")), "    ab");
    }

    #[test]
    fn epoch() {
        let e = |p: &str, sec, nsec| s(|o| out_epoch_sec(o, p.as_bytes(), sec, nsec));
        assert_eq!(e("%", 1_700_000_000, 123_456_789), "1700000000");
        assert_eq!(e("%.", 1, 123_456_789), "1.123456789");
        assert_eq!(e("%.3", 1, 123_456_789), "1.123");
        assert_eq!(e("%.12", 1, 123_456_789), "1.123456789000");
        assert_eq!(e("%10.3", 1, 5_000_000), "     1.005");
        assert_eq!(e("%-10.3", 1, 5_000_000), "1.005     ");
        assert_eq!(e("%010.3", 1, 5_000_000), "000001.005");
        assert_eq!(e("%.3", -1, 500_000_000), "-0.500");
        assert_eq!(e("%.1", -2, 1), "-1.9");
        assert_eq!(e("%.0", 7, 900_000_000), "7");
    }
}
