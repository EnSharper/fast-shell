//! 範囲のリスト (`1,3-5,7-`) の解析 (GNU coreutils 9.4 の set-fields.c の `set_fields`)。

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

/// エラーメッセージの言い回し。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    /// `-b` / `-c` (`byte/character position` と表示する)。
    Position,
    /// `-f` (`field` と表示する)。
    Field,
}

/// `list` を解析し、昇順で重なりの無い範囲の列を返す。末尾には番兵 (`OPEN..=OPEN`) を付ける。
///
/// `complement` が真なら補集合にする。エラーは GNU と同じ文面
/// (呼び出し側は `Try 'cut --help' ...` を続けて表示する)。
pub fn parse(list: &[u8], unit: Unit, complement: bool, utf8: bool) -> Result<Vec<Range>, String> {
    let pos = unit == Unit::Position;
    let msg = |p: &str, f: &str| -> String { if pos { p } else { f }.to_owned() };
    let numbered_from_1 = || {
        msg(
            "byte/character positions are numbered from 1",
            "fields are numbered from 1",
        )
    };

    let mut ranges = Vec::new();
    let mut initial: u64 = 1;
    let mut value: u64 = 0;
    let mut lhs_specified = false;
    let mut rhs_specified = false;
    let mut dash_found = false;
    let mut num_start = 0;
    let mut in_digits = false;

    let mut i = 0;
    loop {
        // C の文字列と同じく、末尾を NUL として扱う
        let c = list.get(i).copied().unwrap_or(0);
        if c == b'-' {
            in_digits = false;
            if dash_found {
                return Err(msg(
                    "invalid byte or character range",
                    "invalid field range",
                ));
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
                    return Err("invalid range with no endpoint: -".to_owned());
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
                    return Err(if pos {
                        format!("byte/character offset {bad} is too large")
                    } else {
                        format!("field number {bad} is too large")
                    });
                }
            }
            i += 1;
        } else {
            // 不正な文字から末尾までを表示する
            let rest = locale_quote_bytes(&list[i..], utf8);
            return Err(if pos {
                format!("invalid byte/character position {rest}")
            } else {
                format!("invalid field value {rest}")
            });
        }
    }

    if ranges.is_empty() {
        return Err(msg(
            "missing list of byte/character positions",
            "missing list of fields",
        ));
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

    if complement {
        merged = complement_ranges(&merged);
    }
    merged.push(SENTINEL);
    Ok(merged)
}

/// 補集合 (GNU の `complement_rp`)。`ranges` は昇順で重なりが無いこと。
fn complement_ranges(ranges: &[Range]) -> Vec<Range> {
    let mut out = Vec::with_capacity(ranges.len() + 2);
    if ranges[0].lo > 1 {
        out.push(Range {
            lo: 1,
            hi: ranges[0].lo - 1,
        });
    }
    for w in ranges.windows(2) {
        if w[0].hi + 1 == w[1].lo {
            continue;
        }
        out.push(Range {
            lo: w[0].hi + 1,
            hi: w[1].lo - 1,
        });
    }
    let last = ranges[ranges.len() - 1];
    if last.hi < OPEN {
        out.push(Range {
            lo: last.hi + 1,
            hi: OPEN,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(lo: u64, hi: u64) -> Range {
        Range { lo, hi }
    }

    fn ok(list: &str, complement: bool) -> Vec<Range> {
        let mut v = parse(list.as_bytes(), Unit::Field, complement, false).unwrap();
        assert_eq!(v.pop(), Some(SENTINEL));
        v
    }

    fn err(list: &str, unit: Unit) -> String {
        parse(list.as_bytes(), unit, false, false).unwrap_err()
    }

    #[test]
    fn simple_lists() {
        assert_eq!(ok("1", false), [r(1, 1)]);
        assert_eq!(ok("3-5", false), [r(3, 5)]);
        assert_eq!(ok("-3", false), [r(1, 3)]);
        assert_eq!(ok("4-", false), [r(4, OPEN)]);
        assert_eq!(ok("1,3 5\t7", false), [r(1, 1), r(3, 3), r(5, 5), r(7, 7)]);
        // 空の要素は許されない
        assert_eq!(err("1,,2", Unit::Field), "fields are numbered from 1");
    }

    #[test]
    fn sorting_and_merging() {
        assert_eq!(ok("5,1-3,2-4", false), [r(1, 4), r(5, 5)]);
        // 隣接する範囲はまとめない
        assert_eq!(ok("1-2,3-4", false), [r(1, 2), r(3, 4)]);
        assert_eq!(ok("2-,4-6,1", false), [r(1, 1), r(2, OPEN)]);
        assert_eq!(ok("3,3,3", false), [r(3, 3)]);
    }

    #[test]
    fn complement() {
        assert_eq!(ok("2-3", true), [r(1, 1), r(4, OPEN)]);
        assert_eq!(ok("1-2,3-4", true), [r(5, OPEN)]);
        assert_eq!(ok("1,5", true), [r(2, 4), r(6, OPEN)]);
        assert_eq!(ok("1-", true), []);
        assert_eq!(ok("3-", true), [r(1, 2)]);
    }

    #[test]
    fn errors() {
        use Unit::*;
        assert_eq!(err("0", Field), "fields are numbered from 1");
        assert_eq!(
            err("0-2", Position),
            "byte/character positions are numbered from 1"
        );
        assert_eq!(err("", Field), "fields are numbered from 1");
        assert_eq!(err("1-2-3", Field), "invalid field range");
        assert_eq!(err("1--", Position), "invalid byte or character range");
        assert_eq!(err("-", Field), "invalid range with no endpoint: -");
        assert_eq!(err("1,-", Position), "invalid range with no endpoint: -");
        assert_eq!(err("5-3", Field), "invalid decreasing range");
        assert_eq!(err("1,a2", Field), "invalid field value 'a2'");
        assert_eq!(err("1x", Position), "invalid byte/character position 'x'");
        assert_eq!(
            err("1,18446744073709551615", Field),
            "field number '18446744073709551615' is too large"
        );
        assert_eq!(
            err("99999999999999999999999,2", Position),
            "byte/character offset '99999999999999999999999' is too large"
        );
        // 0 と同じく -0 の上端は不正ではない (減少範囲になる)
        assert_eq!(err("2-0", Field), "invalid decreasing range");
        assert_eq!(ok("18446744073709551614", false), [r(OPEN - 1, OPEN - 1)]);
    }
}
