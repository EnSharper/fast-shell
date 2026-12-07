//! ブロックサイズの解析と大きさの表示 (gnulib の `human.c` の `human_options`・`human_readable`)。
//!
//! 整数で正確に計算できない場合は、GNU と同じく `long double` (x86 の 80 ビット) で計算する
//! (`fsh_common::f80`)。小数点はロケールによらず `.`、桁区切り (`human_group_digits`) は
//! 区切り文字を空として扱う (C・C.UTF-8 ロケールの GNU と同じ。README の「GNU との差異」を参照)。

use fsh_common::argmatch::argmatch;
use fsh_common::f80::printf::{Formatter, Spec};
use fsh_common::f80::F80;
use fsh_common::xstrtol::{xstrtoumax_base, Status};

/// 端数の切り上げ (`human_ceiling`。0 なので値としては「指定なし」と同じ)。
pub const CEILING: u32 = 0;
/// 最近接への丸め (`human_round_to_nearest`)。
pub const ROUND_TO_NEAREST: u32 = 1;
/// 切り捨て (`human_floor`)。
pub const FLOOR: u32 = 2;
/// 桁区切り (`human_group_digits`)。
pub const GROUP_DIGITS: u32 = 4;
/// `.0` を付けない (`human_suppress_point_zero`)。
pub const SUPPRESS_POINT_ZERO: u32 = 8;
/// 単位を自動で選ぶ (`human_autoscale`)。
pub const AUTOSCALE: u32 = 16;
/// 1024 の累乗 (`human_base_1024`)。
pub const BASE_1024: u32 = 32;
/// 数値と単位の間に空白を入れる (`human_space_before_unit`)。
pub const SPACE_BEFORE_UNIT: u32 = 64;
/// SI 接頭辞を付ける (`human_SI`)。
pub const SI: u32 = 128;
/// `B` (1024 の累乗なら `iB`) を付ける (`human_B`)。
pub const B: u32 = 256;

/// SI 接頭辞の文字 (gnulib の `power_letter`。添字 0 は使わない)。
const POWER_LETTER: &[u8; 11] = b"\0KMGTPEZYRQ";
/// 指数の上限 (`sizeof power_letter - 1`)。
const EXPONENT_MAX: u32 = 10;

/// 既定のブロックサイズ (`default_block_size`)。`POSIXLY_CORRECT` があれば 512。
pub fn default_block_size(posixly_correct: bool) -> u64 {
    if posixly_correct {
        512
    } else {
        1024
    }
}

/// `human_options` の結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockSpec {
    /// `human_readable` の書式 (上の定数の組み合わせ)。
    pub opts: u32,
    /// 出力の単位 (バイト)。
    pub block_size: u64,
    /// 解析の状態 ([`Status::Ok`] 以外なら `-B` では誤り)。
    pub status: Status,
}

/// gnulib の `human_options (spec, &opts, &block_size)`。
///
/// `spec` が `None` なら環境変数 `BLOCK_SIZE`・`BLOCKSIZE` を順に見る (`getenv` は引数で渡す)。
/// どれも無ければ既定のブロックサイズ。解析に失敗しても `block_size` は gnulib と同じ値
/// (不正な接尾辞の前までの値、あふれたら最大値、数字が無ければ既定値) になる。
pub fn human_options(
    spec: Option<&[u8]>,
    getenv: &dyn Fn(&str) -> Option<Vec<u8>>,
    posixly_correct: bool,
) -> BlockSpec {
    let env;
    let spec = match spec {
        Some(s) => Some(s),
        None => {
            env = getenv("BLOCK_SIZE").or_else(|| getenv("BLOCKSIZE"));
            env.as_deref()
        }
    };
    // `output_block_size` は 0 で始まる (解析できなければ 0 のまま)
    let mut block_size = 0;
    let mut opts = 0;
    let mut status = Status::Ok;
    match spec {
        None => block_size = default_block_size(posixly_correct),
        Some(mut spec) => {
            if spec.first() == Some(&b'\'') {
                opts |= GROUP_DIGITS;
                spec = &spec[1..];
            }
            let choices = [
                ("human-readable", AUTOSCALE | SI | BASE_1024),
                ("si", AUTOSCALE | SI),
            ];
            // C 文字列として見る (NUL より前)
            let cstr = match spec.iter().position(|&c| c == 0) {
                Some(n) => &spec[..n],
                None => spec,
            };
            if let Ok(o) = argmatch(cstr, &choices) {
                opts |= o;
                block_size = 1;
            } else {
                let r = xstrtoumax_base(cstr, 0, Some("eEgGkKmMpPtTyYzZ0"));
                if r.status != Status::Invalid {
                    block_size = r.value;
                }
                if r.status != Status::Ok {
                    opts = 0;
                    status = r.status;
                } else {
                    // 数字が無く接尾辞だけなら (`K`・`MB` 等)、単位の文字を付けて表示する
                    let ptr = r.end;
                    let digit_before = cstr[..ptr].iter().any(u8::is_ascii_digit);
                    if !digit_before {
                        opts |= SI;
                        if cstr[ptr - 1] == b'B' {
                            opts |= B;
                        }
                        if cstr[ptr - 1] != b'B' || (ptr >= 2 && cstr[ptr - 2] == b'i') {
                            opts |= BASE_1024;
                        }
                    }
                }
            }
        }
    }
    if block_size == 0 {
        block_size = default_block_size(posixly_correct);
        status = Status::Invalid;
    }
    BlockSpec {
        opts,
        block_size,
        status,
    }
}

/// gnulib の `human_readable (n, buf, opts, from_block_size, to_block_size)`。
///
/// `n` は `from_block_size` 単位の値。`to_block_size` 単位 (自動の単位では 1) で表示する。
pub fn human_readable(n: u64, opts: u32, from_block_size: u64, to_block_size: u64) -> String {
    let base: u64 = if opts & BASE_1024 != 0 { 1024 } else { 1000 };

    // 整数で正確に計算できるか (gnulib と同じ条件)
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

    let (mut out, exponent) = match int_parts {
        Some((amt, tenths, rounding)) => integer_form(amt, tenths, rounding, base, opts),
        None => float_form(n, opts, from_block_size, to_block_size),
    };

    if opts & SI != 0 {
        let exponent = match exponent {
            Some(e) => e,
            None => {
                let mut e = 0;
                let mut power: u64 = 1;
                while power < to_block_size {
                    e += 1;
                    if e == EXPONENT_MAX {
                        break;
                    }
                    power = power.wrapping_mul(base);
                }
                e
            }
        };
        if (exponent != 0 || opts & B != 0) && opts & SPACE_BEFORE_UNIT != 0 {
            out.push(' ');
        }
        if exponent != 0 {
            out.push(if opts & BASE_1024 == 0 && exponent == 1 {
                'k'
            } else {
                char::from(POWER_LETTER[exponent as usize])
            });
        }
        if opts & B != 0 {
            if opts & BASE_1024 != 0 && exponent != 0 {
                out.push('i');
            }
            out.push('B');
        }
    }
    out
}

/// 整数で計算する場合 (`use_integer_arithmetic`)。数値の文字列と指数 (自動の単位でなければ
/// `None`) を返す。
fn integer_form(
    mut amt: u64,
    mut tenths: u32,
    mut rounding: u32,
    base: u64,
    opts: u32,
) -> (String, Option<u32>) {
    let inexact_style = opts & (ROUND_TO_NEAREST | FLOOR | CEILING);
    let mut exponent = None;
    let mut frac: Option<u32> = None;
    if opts & AUTOSCALE != 0 {
        let mut e = 0;
        if base <= amt {
            let b = base as u32;
            loop {
                let r10 = ((amt % base) as u32) * 10 + tenths;
                let r2 = (r10 % b) * 2 + (rounding >> 1);
                amt /= base;
                tenths = r10 / b;
                rounding = if r2 < b {
                    u32::from(r2 + rounding != 0)
                } else {
                    2 + u32::from(b < r2 + rounding)
                };
                e += 1;
                if !(base <= amt && e < EXPONENT_MAX) {
                    break;
                }
            }
            if amt < 10 {
                let up = if inexact_style == ROUND_TO_NEAREST {
                    2 < rounding + (tenths & 1)
                } else {
                    inexact_style == CEILING && 0 < rounding
                };
                if up {
                    tenths += 1;
                    rounding = 0;
                    if tenths == 10 {
                        amt += 1;
                        tenths = 0;
                    }
                }
                if amt < 10 && (tenths != 0 || opts & SUPPRESS_POINT_ZERO == 0) {
                    frac = Some(tenths);
                    tenths = 0;
                    rounding = 0;
                }
            }
        }
        exponent = Some(e);
    }
    let up = if inexact_style == ROUND_TO_NEAREST {
        5 < tenths + u32::from(0 < rounding + (amt & 1) as u32)
    } else {
        inexact_style == CEILING && 0 < tenths + rounding
    };
    if up {
        amt += 1;
        if let Some(e) = exponent.as_mut() {
            if amt == base && *e < EXPONENT_MAX {
                *e += 1;
                if opts & SUPPRESS_POINT_ZERO == 0 {
                    frac = Some(0);
                }
                amt = 1;
            }
        }
    }
    let mut s = amt.to_string();
    if let Some(t) = frac {
        s.push('.');
        s.push(char::from(b'0' + t as u8));
    }
    (s, exponent)
}

/// `long double` で計算する場合。数値の文字列と指数 (自動の単位でなければ `None`) を返す。
fn float_form(
    n: u64,
    opts: u32,
    from_block_size: u64,
    to_block_size: u64,
) -> (String, Option<u32>) {
    let inexact_style = opts & (ROUND_TO_NEAREST | FLOOR | CEILING);
    let damt = F80::from_u64(n) * (F80::from_u64(from_block_size) / F80::from_u64(to_block_size));
    if opts & AUTOSCALE == 0 {
        let s = format_f80(adjust_value(inexact_style, damt), 0);
        return (s, None);
    }
    let base = F80::from_u64(if opts & BASE_1024 != 0 { 1024 } else { 1000 });
    let mut e = F80::from_u64(1);
    let mut exponent = 0;
    loop {
        e = e * base;
        exponent += 1;
        if !(le(e * base, damt) && exponent < EXPONENT_MAX) {
            break;
        }
    }
    let damt = damt / e;
    let mut buf = format_f80(adjust_value(inexact_style, damt), 1);
    // 小数点と小数 1 桁 (2 文字) を除いて、整数部が 2 桁 (1024 の累乗) / 3 桁を超えるなら
    // 小数部を落とす
    let nonintegerlen = 2;
    if 1 + nonintegerlen + usize::from(opts & BASE_1024 == 0) < buf.len()
        || (opts & SUPPRESS_POINT_ZERO != 0 && buf.ends_with('0'))
    {
        let ten = F80::from_u64(10);
        buf = format_f80(adjust_value(inexact_style, damt * ten) / ten, 0);
    }
    (buf, Some(exponent))
}

/// gnulib の `adjust_value`: 最近接への丸めでなければ、簡単にできる範囲で整数に切り上げ・切り捨てる。
fn adjust_value(inexact_style: u32, value: F80) -> F80 {
    if inexact_style != ROUND_TO_NEAREST && value.lt(F80::from_u64(u64::MAX)) {
        let u = value.trunc_u64().unwrap_or(0);
        let fu = F80::from_u64(u);
        if inexact_style == CEILING && !fu.num_eq(value) {
            return fu + F80::from_u64(1);
        }
        return fu;
    }
    value
}

/// `a <= b`。
fn le(a: F80, b: F80) -> bool {
    matches!(
        a.partial_cmp(b),
        Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
    )
}

/// `printf ("%.<precision>Lf", v)`。
fn format_f80(v: F80, precision: usize) -> String {
    let mut out = Vec::new();
    Formatter::new(Spec::fixed(Some(precision), None)).format(v, &mut out);
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_env(_: &str) -> Option<Vec<u8>> {
        None
    }

    fn opts(spec: &str) -> BlockSpec {
        human_options(Some(spec.as_bytes()), &no_env, false)
    }

    #[test]
    fn options() {
        let h = AUTOSCALE | SI | BASE_1024;
        assert_eq!((opts("human").opts, opts("human").block_size), (h, 1));
        assert_eq!(opts("si").opts, AUTOSCALE | SI);
        assert_eq!(opts("'si").opts, GROUP_DIGITS | AUTOSCALE | SI);
        assert_eq!((opts("1K").opts, opts("1K").block_size), (0, 1024));
        assert_eq!(
            (opts("K").opts, opts("K").block_size),
            (SI | BASE_1024, 1024)
        );
        assert_eq!((opts("KB").opts, opts("KB").block_size), (SI | B, 1000));
        assert_eq!(
            (opts("KiB").opts, opts("KiB").block_size),
            (SI | B | BASE_1024, 1024)
        );
        assert_eq!(opts("0x10").block_size, 16);
        assert_eq!(opts("010").block_size, 8);
        let r = opts("10X");
        assert_eq!(
            (r.opts, r.block_size, r.status),
            (0, 10, Status::InvalidSuffixChar)
        );
        let r = opts("x");
        assert_eq!((r.block_size, r.status), (1024, Status::Invalid));
        let r = opts("0");
        assert_eq!((r.block_size, r.status), (1024, Status::Invalid));
        let r = opts("99999999999999999999");
        assert_eq!((r.block_size, r.status), (u64::MAX, Status::Overflow));
        let r = human_options(None, &no_env, true);
        assert_eq!((r.opts, r.block_size, r.status), (0, 512, Status::Ok));
        let env = |name: &str| (name == "BLOCKSIZE").then(|| b"M".to_vec());
        let r = human_options(None, &env, false);
        assert_eq!((r.opts, r.block_size), (SI | BASE_1024, 1 << 20));
    }

    #[test]
    fn readable() {
        let h = AUTOSCALE | SI | BASE_1024;
        assert_eq!(human_readable(1024, h, 1, 1), "1.0K");
        assert_eq!(human_readable(0, h, 1024, 1), "0");
        assert_eq!(human_readable(264212084, h, 1024, 1), "252G");
        assert_eq!(human_readable(46744280, h, 1024, 1), "45G");
        assert_eq!(human_readable(1023, h, 1, 1), "1023");
        assert_eq!(human_readable(1025, h, 1, 1), "1.1K");
        assert_eq!(human_readable(1000, AUTOSCALE | SI, 1, 1), "1.0k");
        // 切り上げ
        assert_eq!(human_readable(1500, 0, 1, 1024), "2");
        assert_eq!(human_readable(9984, 0, 1024, 1024), "9984");
        assert_eq!(human_readable(2, SI | BASE_1024, 4096, 1024), "8K");
        // 浮動小数点の経路 (4096 / 1000 は割り切れない)
        assert_eq!(human_readable(1, 0, 4096, 1000), "5");
        assert_eq!(human_readable(1000, SI | B, 4096, 1000), "4096kB");
        // ヘッダー
        let hdr = SUPPRESS_POINT_ZERO | AUTOSCALE | SI | BASE_1024;
        assert_eq!(human_readable(1024, hdr, 1, 1), "1K");
        assert_eq!(human_readable(1 << 20, hdr, 1, 1), "1M");
        assert_eq!(
            human_readable(1000, SUPPRESS_POINT_ZERO | AUTOSCALE | SI | B, 1, 1),
            "1kB"
        );
        assert_eq!(
            human_readable(10, SUPPRESS_POINT_ZERO | AUTOSCALE | SI | B, 1, 1),
            "10B"
        );
    }
}
