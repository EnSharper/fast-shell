//! 転送量と速度の表示 (gnulib の `human_readable` と glibc の `printf` の `%g`・`%.0f`)。
//!
//! dd が使う書式 (`human_autoscale | human_round_to_nearest | human_space_before_unit |
//! human_SI | human_B`、必要なら `human_base_1024`) だけを再現する。整数で正確に計算できない
//! 場合 (速度の計算) は、GNU と同じく `long double` (x86 の 80 ビット) で計算する
//! (`fsh_common::f80`)。小数点はロケールによらず `.` (C・UTF-8 ロケールの GNU と同じ)。

use fsh_common::f80::printf::{Formatter, Spec};
use fsh_common::f80::{Kind, F80};

/// SI 接頭辞の文字 (gnulib の `power_letter`。添字 0 は使わない)。
const POWER_LETTER: &[u8; 11] = b"\0KMGTPEZYRQ";
/// 指数の上限 (`sizeof power_letter - 1`)。
const EXPONENT_MAX: u32 = 10;

/// `n` (単位は `from_block_size`) を自動で単位を選んで表示する
/// (`human_readable (n, buf, opts, from_block_size, to_block_size)`)。
///
/// `base_1024` が真なら 1024 の累乗 (`KiB` 等)、偽なら 1000 の累乗 (`kB` 等)。
pub fn human_readable(n: u64, base_1024: bool, from_block_size: u64, to_block_size: u64) -> String {
    let base: u64 = if base_1024 { 1024 } else { 1000 };
    // 整数で計算できるか (gnulib と同じ条件)
    let int_parts = if to_block_size <= from_block_size {
        if from_block_size % to_block_size == 0 {
            let multiplier = from_block_size / to_block_size;
            n.checked_mul(multiplier).map(|amt| (amt, 0, 0))
        } else {
            None
        }
    } else if from_block_size != 0 && to_block_size % from_block_size == 0 {
        let divisor = to_block_size / from_block_size;
        let r10 = (n % divisor) * 10;
        let r2 = (r10 % divisor) * 2;
        let amt = n / divisor;
        let tenths = (r10 / divisor) as u32;
        let rounding = if r2 < divisor {
            u32::from(0 < r2)
        } else {
            2 + u32::from(divisor < r2)
        };
        Some((amt, tenths, rounding))
    } else {
        None
    };

    let (number, exponent) = match int_parts {
        Some((amt, tenths, rounding)) => integer_form(amt, tenths, rounding, base),
        None => float_form(n, base_1024, from_block_size, to_block_size),
    };

    let mut out = number;
    out.push(' ');
    if exponent != 0 {
        out.push(if !base_1024 && exponent == 1 {
            'k'
        } else {
            char::from(POWER_LETTER[exponent as usize])
        });
        if base_1024 {
            out.push('i');
        }
    }
    out.push('B');
    out
}

/// 整数で計算する場合 (`use_integer_arithmetic`)。数値の文字列と指数を返す。
fn integer_form(mut amt: u64, mut tenths: u32, mut rounding: u32, base: u64) -> (String, u32) {
    let mut exponent = 0;
    let mut frac: Option<u32> = None;
    if base <= amt {
        loop {
            let r10 = ((amt % base) as u32) * 10 + tenths;
            let r2 = (r10 % base as u32) * 2 + (rounding >> 1);
            amt /= base;
            tenths = r10 / base as u32;
            rounding = if r2 < base as u32 {
                u32::from(r2 + rounding != 0)
            } else {
                2 + u32::from((base as u32) < r2 + rounding)
            };
            exponent += 1;
            if !(base <= amt && exponent < EXPONENT_MAX) {
                break;
            }
        }
        if amt < 10 {
            // 最近接への丸め
            if 2 < rounding + (tenths & 1) {
                tenths += 1;
                rounding = 0;
                if tenths == 10 {
                    amt += 1;
                    tenths = 0;
                }
            }
            if amt < 10 {
                frac = Some(tenths);
                tenths = 0;
                rounding = 0;
            }
        }
    }
    if 5 < tenths + u32::from(0 < rounding + (amt & 1) as u32) {
        amt += 1;
        if amt == base && exponent < EXPONENT_MAX {
            exponent += 1;
            frac = Some(0);
            amt = 1;
        }
    }
    let mut s = amt.to_string();
    if let Some(t) = frac {
        s.push('.');
        s.push(char::from(b'0' + t as u8));
    }
    (s, exponent)
}

/// `long double` で計算する場合。数値の文字列と指数を返す。
fn float_form(n: u64, base_1024: bool, from_block_size: u64, to_block_size: u64) -> (String, u32) {
    let base = F80::from_u64(if base_1024 { 1024 } else { 1000 });
    let mut damt =
        F80::from_u64(n) * (F80::from_u64(from_block_size) / F80::from_u64(to_block_size));
    let mut e = F80::from_u64(1);
    let mut exponent = 0;
    loop {
        e = e * base;
        exponent += 1;
        if !(le(e * base, damt) && exponent < EXPONENT_MAX) {
            break;
        }
    }
    damt = damt / e;

    let mut buf = format_f80(damt, Spec::fixed(Some(1), None));
    // 小数点と小数 1 桁 (2 文字) を除いて、整数部が 2 桁 (1024 の累乗) / 3 桁を超えるなら
    // 小数部を落とす
    let nonintegerlen = 2;
    if 1 + nonintegerlen + usize::from(!base_1024) < buf.len() {
        let ten = F80::from_u64(10);
        buf = format_f80((damt * ten) / ten, Spec::fixed(Some(0), None));
    }
    (buf, exponent)
}

/// `a <= b`。
fn le(a: F80, b: F80) -> bool {
    matches!(
        a.partial_cmp(b),
        Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
    )
}

fn format_f80(v: F80, spec: Spec) -> String {
    let mut out = Vec::new();
    Formatter::new(spec).format(v, &mut out);
    String::from_utf8_lossy(&out).into_owned()
}

/// `double` を `long double` にする (常に正確)。負の値・非正規化数・無限大は扱わない
/// (経過時間にしか使わない)。
fn f64_to_f80(x: f64) -> F80 {
    let bits = x.to_bits();
    let e = ((bits >> 52) & 0x7ff) as i32;
    if e == 0 || x.is_sign_negative() || !x.is_finite() {
        return F80 {
            neg: false,
            kind: Kind::Zero,
        };
    }
    let m = (bits & ((1 << 52) - 1)) | (1 << 52);
    F80 {
        neg: false,
        kind: Kind::Finite {
            mant: m << 11,
            exp: e - 1075 - 11,
        },
    }
}

/// `printf ("%g", x)`。
pub fn format_g(x: f64) -> String {
    format_f80(f64_to_f80(x), Spec::general())
}

/// `printf ("%.0f", x)`。
pub fn format_0f(x: f64) -> String {
    format_f80(f64_to_f80(x), Spec::fixed(Some(0), None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(human_readable(0, false, 1, 1), "0 B");
        assert_eq!(human_readable(999, false, 1, 1), "999 B");
        assert_eq!(human_readable(1000, false, 1, 1), "1.0 kB");
        assert_eq!(human_readable(1000, true, 1, 1), "1000 B");
        assert_eq!(human_readable(1024, true, 1, 1), "1.0 KiB");
        assert_eq!(human_readable(1048576, false, 1, 1), "1.0 MB");
        assert_eq!(human_readable(1048576, true, 1, 1), "1.0 MiB");
        assert_eq!(human_readable(12345678, false, 1, 1), "12 MB");
        assert_eq!(human_readable(1_073_741_824, false, 1, 1), "1.1 GB");
        assert_eq!(human_readable(1_073_741_824, true, 1, 1), "1.0 GiB");
        assert_eq!(human_readable(999_999, false, 1, 1), "1.0 MB");
        assert_eq!(human_readable(u64::MAX, true, 1, 1), "16 EiB");
    }

    #[test]
    fn rates() {
        // 0 バイトは浮動小数点の経路で 0.0 kB になる
        assert_eq!(human_readable(0, false, 1_000_000_000, 21523), "0.0 kB");
        assert_eq!(human_readable(12, false, 1_000_000_000, 38923), "308 kB");
        // 1 秒ちょうどは整数の経路
        assert_eq!(
            human_readable(512, false, 1_000_000_000, 1_000_000_000),
            "512 B"
        );
        // glibc の long double で計算した gnulib の結果
        let cases: &[(u64, u64, &str)] = &[
            (6882, 15625000, "440 kB"),
            (2131173002397, 64805990109, "32.9 GB"),
            (114966, 1977111303953, "0.1 kB"),
            (1630247386109471, 681945, "2.4 EB"),
            (2218085795073384990, 3053745998352641, "726 GB"),
            (6619776294933, 4000000000, "1.7 TB"),
            (11635849243705779, 241413161361575886, "48.2 MB"),
        ];
        for &(n, delta, want) in cases {
            assert_eq!(
                human_readable(n, false, 1_000_000_000, delta),
                want,
                "{n} {delta}"
            );
        }
    }

    #[test]
    fn g_format() {
        assert_eq!(format_g(2.1523e-05), "2.1523e-05");
        assert_eq!(format_g(0.5), "0.5");
        assert_eq!(format_g(1.0), "1");
        assert_eq!(format_g(123.456789), "123.457");
        assert_eq!(format_0f(1.5), "2");
        assert_eq!(format_0f(2.5), "2");
        assert_eq!(format_g(0.0), "0");
    }
}
