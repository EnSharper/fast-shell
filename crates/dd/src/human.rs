//! 転送量と速度の表示 (gnulib の `human_readable` と glibc の `printf` の `%g`・`%.0f`)。
//!
//! 大きさの表示は [`fsh_common::human`] を dd の書式 (`human_autoscale |
//! human_round_to_nearest | human_space_before_unit | human_SI | human_B`、必要なら
//! `human_base_1024`) で使う。小数点はロケールによらず `.` (C・UTF-8 ロケールの GNU と同じ)。

use fsh_common::f80::printf::{Formatter, Spec};
use fsh_common::f80::{Kind, F80};
use fsh_common::human::{AUTOSCALE, B, BASE_1024, ROUND_TO_NEAREST, SI, SPACE_BEFORE_UNIT};

/// `n` (単位は `from_block_size`) を自動で単位を選んで表示する
/// (`human_readable (n, buf, opts, from_block_size, to_block_size)`)。
///
/// `base_1024` が真なら 1024 の累乗 (`KiB` 等)、偽なら 1000 の累乗 (`kB` 等)。
pub fn human_readable(n: u64, base_1024: bool, from_block_size: u64, to_block_size: u64) -> String {
    let mut opts = AUTOSCALE | ROUND_TO_NEAREST | SPACE_BEFORE_UNIT | SI | B;
    if base_1024 {
        opts |= BASE_1024;
    }
    fsh_common::human::human_readable(n, opts, from_block_size, to_block_size)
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
