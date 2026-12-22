//! 10 進の数値を 80 ビットの浮動小数点数にする高速な経路 (`-g` 用)。
//!
//! 有効数字が 38 桁以下 (`u128` に入る) で、10 の指数の絶対値が 27 以下 (5^27 が `u64` に入る)
//! なら、128 ビットの整数の乗除算だけで正確に丸められる。メモリを確保しないので、
//! スレッドを並べても `malloc` で競合しない。それ以外は `f80::strtold` に任せる。

use fsh_common::ctype::field_sep;
use fsh_common::f80::{Kind, F80};

/// 指数の絶対値の上限。
const MAX_POW: usize = 27;

/// 5 の累乗。
const POW5: [u64; MAX_POW + 1] = {
    let mut t = [1u64; MAX_POW + 1];
    let mut i = 1;
    while i <= MAX_POW {
        t[i] = t[i - 1] * 5;
        i += 1;
    }
    t
};

/// `s` の先頭の 10 進の数値を `strtold` と同じ値で読む。範囲外の値・16 進数・`inf`・`nan`・
/// 数値でない文字列などは `None` (`strtold` で読み直すこと)。
pub fn parse(s: &[u8]) -> Option<F80> {
    let at = |i: usize| s.get(i).copied().unwrap_or(0);
    let mut i = s.iter().take_while(|&&c| field_sep(c)).count();
    let neg = at(i) == b'-';
    if neg || at(i) == b'+' {
        i += 1;
    }
    let first = i;
    let mut w: u128 = 0;
    // 先頭の 0 を除いた桁数 (38 桁までなら w はあふれない)
    let mut digits = 0;
    let mut push = |c: u8| {
        digits += usize::from(digits != 0 || c != b'0');
        w = w.wrapping_mul(10).wrapping_add(u128::from(c - b'0'));
        digits <= 38
    };
    while at(i).is_ascii_digit() {
        if !push(at(i)) {
            return None;
        }
        i += 1;
    }
    let mut count = i - first;
    if count == 1 && at(first) == b'0' && matches!(at(i), b'x' | b'X') {
        return None;
    }
    let mut exp: i64 = 0;
    if at(i) == b'.' {
        i += 1;
        let start = i;
        while at(i).is_ascii_digit() {
            if !push(at(i)) {
                return None;
            }
            i += 1;
        }
        count += i - start;
        exp = -((i - start) as i64);
    }
    if count == 0 {
        return None;
    }
    if matches!(at(i), b'e' | b'E') {
        i += 1;
        let eneg = at(i) == b'-';
        if eneg || at(i) == b'+' {
            i += 1;
        }
        // 数字が無ければ指数ではない (数値は `e` の前まで)
        let mut e: i64 = 0;
        while at(i).is_ascii_digit() {
            e = e * 10 + i64::from(at(i) - b'0');
            if e > 10_000 {
                return None;
            }
            i += 1;
        }
        exp += if eneg { -e } else { e };
    }
    convert(neg, w, exp)
}

/// `±w × 10^exp` を最も近い値 (中間なら偶数) に丸める。
fn convert(neg: bool, w: u128, exp: i64) -> Option<F80> {
    if w == 0 {
        return Some(F80 {
            neg,
            kind: Kind::Zero,
        });
    }
    let pow = POW5.get(usize::try_from(exp.unsigned_abs()).ok()?)?;
    // 値 = (n + 端数) × 2^e。sticky は端数が 0 でないこと
    let (n, sticky, mut e) = if exp >= 0 {
        (w.checked_mul(u128::from(*pow))?, false, exp as i32)
    } else {
        // 割られる数の最上位のビットを立てるので、商は 65 ビット以上になる
        let shift = w.leading_zeros();
        let (n, d) = (w << shift, u128::from(*pow));
        (n / d, n % d != 0, exp as i32 - shift as i32)
    };
    let bits = 128 - n.leading_zeros();
    let mant = if bits <= 64 {
        e -= 64 - bits as i32;
        (n as u64) << (64 - bits)
    } else {
        let shift = bits - 64;
        e += shift as i32;
        let m = (n >> shift) as u64;
        let rem = n & ((1 << shift) - 1);
        let half = 1 << (shift - 1);
        let up = rem > half || (rem == half && (sticky || m & 1 != 0));
        match m.checked_add(u64::from(up)) {
            Some(m) => m,
            None => {
                e += 1;
                1 << 63
            }
        }
    };
    Some(F80 {
        neg,
        kind: Kind::Finite { mant, exp: e },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fsh_common::f80::strtold;

    /// `strtold` と同じ値になることを確かめる。高速な経路で読めたかを返す。
    fn same(s: &str) -> bool {
        let slow = strtold(s.as_bytes());
        match parse(s.as_bytes()) {
            Some(v) => {
                assert_ne!(slow.len, 0, "{s}");
                assert_eq!((v.neg, v.kind), (slow.value.neg, slow.value.kind), "{s}");
                true
            }
            None => false,
        }
    }

    #[test]
    fn syntax() {
        for s in [
            "0",
            "-0",
            "+0.0",
            "1",
            "1.",
            ".5",
            "-.5",
            "0.1",
            "1e-1",
            "1E+2",
            "1e",
            "1e+",
            "1ex",
            "1.5.2",
            "1.5abc",
            " \t7",
            "\n1",
            "00001",
            "0.000",
            "0e99",
            "9999999999999999999",
            "18446744073709551615e0",
            "1e27",
            "1e-27",
            "0.0000000000000000000000001",
        ] {
            let fast = same(s);
            assert!(fast, "{s}");
        }
        for s in [
            "",
            "-",
            ".",
            "-.",
            "e5",
            "x",
            "0x10",
            "0X1p3",
            "inf",
            "nan",
            "1e28",
            "1e-28",
            "1e99999999999999999999",
            "123456789012345678901234567890123456789",
            "\u{b}1",
            "- 1",
        ] {
            assert!(!same(s), "{s}");
        }
    }

    #[test]
    fn rounding_matches_strtold() {
        // xorshift の乱数で桁数と指数を変える
        let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for _ in 0..20_000 {
            let w = next() % 10u64.pow((next() % 20) as u32);
            let e = (next() % 55) as i64 - 27;
            assert!(same(&format!("{w}e{e}")), "{w}e{e}");
            // 38 桁まで (指数が正であふれるときは strtold に任せる)
            let w = u128::from(next()) << 62 | u128::from(next() >> 2);
            let w = w % 10u128.pow((next() % 39) as u32);
            let fast = same(&format!("{w}e{e}"));
            assert!(fast || e > 0, "{w}e{e}");
        }
        // ちょうど中間になる値 (2^64 を超える奇数 × 2 の累乗など) と、桁上がり
        for s in [
            "36893488147419103233",
            "18446744073709551617",
            "3689348814741910323.5e1",
            "9223372036854775807.5",
            "922337203685477580.75e1",
            "4611686018427387904.25",
            "9999999999999999999e27",
            "9999999999999999999e-27",
            "2147483648.5e10",
        ] {
            same(s);
        }
        for w in [
            (1u64 << 63) - 1,
            1 << 63,
            (1 << 63) + 1,
            5u64.pow(27),
            5u64.pow(26) + 2,
        ] {
            for e in -27..=27 {
                same(&format!("{w}e{e}"));
            }
        }
    }
}
