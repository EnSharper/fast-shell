//! 範囲のリスト (`1,3-5,7-`) の解析 (GNU coreutils 9.4 の set-fields.c の `set_fields` を
//! `SETFLD_ALLOW_DASH` で呼んだもの)。cut の list.rs を元にしている (共通化の候補)。

use fsh_common::quote::locale_quote_bytes;

/// 範囲の上端が無い (`N-`) ことを表す値。番兵の値も兼ねる (GNU の `UINTMAX_MAX`)。
pub const OPEN: u64 = u64::MAX;

/// 1 から数えた位置の閉区間 `lo..=hi`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    pub lo: u64,
    pub hi: u64,
}

/// 番兵 (どの位置も選ばない)。
const SENTINEL: Range = Range { lo: OPEN, hi: OPEN };

/// `list` を解析し、昇順で重なりの無い範囲の列を返す。末尾には番兵 (`OPEN..=OPEN`) を付ける。
///
/// 単独の `-` (と `,-` などの端点の無い範囲) はすべてのフィールド (`1-`) を表す。
/// エラーは GNU と同じ文面 (呼び出し側は `Try 'numfmt --help' ...` を続けて表示する)。
pub fn parse(list: &[u8], utf8: bool) -> Result<Vec<Range>, String> {
    let numbered_from_1 = || "fields are numbered from 1".to_owned();
    let mut ranges = Vec::new();
    let mut initial: u64 = 1;
    let mut value: u64 = 0;
    let mut lhs_specified = false;
    let mut rhs_specified = false;
    let mut dash_found = false;
    let mut num_start = 0;
    let mut in_digits = false;

    let mut i = 0;
    // `--field=-` は `--field=1-` と同じ
    if list == b"-" {
        value = 1;
        lhs_specified = true;
        dash_found = true;
        i = 1;
    }
    loop {
        // C の文字列と同じく、末尾を NUL として扱う
        let c = list.get(i).copied().unwrap_or(0);
        if c == b'-' {
            in_digits = false;
            if dash_found {
                return Err("invalid field range".to_owned());
            }
            dash_found = true;
            i += 1;
            if lhs_specified && value == 0 {
                return Err(numbered_from_1());
            }
            initial = if lhs_specified { value } else { 1 };
            value = 0;
        } else if c == b',' || c == b' ' || c == b'\t' || c == 0 {
            in_digits = false;
            if dash_found {
                dash_found = false;
                if !lhs_specified && !rhs_specified {
                    initial = 1;
                }
                if !rhs_specified {
                    ranges.push(Range {
                        lo: initial,
                        hi: OPEN,
                    });
                } else {
                    if value < initial {
                        return Err("invalid decreasing range".to_owned());
                    }
                    ranges.push(Range {
                        lo: initial,
                        hi: value,
                    });
                }
                value = 0;
            } else {
                if value == 0 {
                    return Err(numbered_from_1());
                }
                ranges.push(Range {
                    lo: value,
                    hi: value,
                });
                value = 0;
            }
            if i >= list.len() {
                break;
            }
            i += 1;
            lhs_specified = false;
            rhs_specified = false;
        } else if c.is_ascii_digit() {
            if !in_digits {
                num_start = i;
            }
            in_digits = true;
            if dash_found {
                rhs_specified = true;
            } else {
                lhs_specified = true;
            }
            match value
                .checked_mul(10)
                .and_then(|v| v.checked_add(u64::from(c - b'0')))
            {
                Some(v) if v != OPEN => value = v,
                _ => {
                    // 数字の並び全体を表示する
                    let len = list[num_start..]
                        .iter()
                        .take_while(|b| b.is_ascii_digit())
                        .count();
                    let bad = locale_quote_bytes(&list[num_start..num_start + len], utf8);
                    return Err(format!("field number {bad} is too large"));
                }
            }
            i += 1;
        } else {
            // 不正な文字から末尾までを表示する
            let rest = locale_quote_bytes(&list[i..], utf8);
            return Err(format!("invalid field value {rest}"));
        }
    }

    if ranges.is_empty() {
        return Err("missing list of fields".to_owned());
    }

    // 下端の昇順に並べ、重なる範囲をまとめる (隣接するだけの範囲はまとめない。GNU と同じ)
    ranges.sort_by_key(|r| r.lo);
    let mut merged: Vec<Range> = Vec::with_capacity(ranges.len() + 2);
    for r in ranges {
        match merged.last_mut() {
            Some(last) if r.lo <= last.hi => last.hi = last.hi.max(r.hi),
            _ => merged.push(r),
        }
    }

    merged.push(SENTINEL);
    Ok(merged)
}

/// `field` (1 から数える) が範囲に含まれるか (GNU の `include_field`)。
/// `ranges` が `None` なら 1 番目だけを選ぶ。
pub fn includes(ranges: Option<&[Range]>, field: u64) -> bool {
    let Some(ranges) = ranges else {
        return field == 1;
    };
    ranges
        .iter()
        .take_while(|r| r.lo != OPEN)
        .any(|r| r.lo <= field && r.hi >= field)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(lo: u64, hi: u64) -> Range {
        Range { lo, hi }
    }

    fn ok(list: &str) -> Vec<Range> {
        let mut v = parse(list.as_bytes(), false).unwrap();
        assert_eq!(v.pop(), Some(SENTINEL));
        v
    }

    fn err(list: &str) -> String {
        parse(list.as_bytes(), false).unwrap_err()
    }

    #[test]
    fn lists() {
        assert_eq!(ok("1"), [r(1, 1)]);
        assert_eq!(ok("-"), [r(1, OPEN)]);
        assert_eq!(ok("2,-"), [r(1, OPEN)]);
        assert_eq!(ok("-3"), [r(1, 3)]);
        assert_eq!(ok("5,1-3,2-4"), [r(1, 4), r(5, 5)]);
    }

    #[test]
    fn errors() {
        assert_eq!(err("0"), "fields are numbered from 1");
        assert_eq!(err("1-2-3"), "invalid field range");
        assert_eq!(err("5-3"), "invalid decreasing range");
        assert_eq!(err("1,a2"), "invalid field value 'a2'");
        assert_eq!(
            err("18446744073709551615"),
            "field number '18446744073709551615' is too large"
        );
    }

    #[test]
    fn include() {
        let v = parse(b"2-3,5-", false).unwrap();
        assert!(!includes(Some(&v), 1));
        assert!(includes(Some(&v), 3));
        assert!(!includes(Some(&v), 4));
        assert!(includes(Some(&v), 99));
        assert!(includes(None, 1));
        assert!(!includes(None, 2));
    }
}
