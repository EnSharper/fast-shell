//! タブ位置の解釈 (GNU coreutils 9.4 の `expand-common.c`)。
//!
//! expand と unexpand で同じ内容のファイルを置いている (`crates/expand/src/tabstops.rs` と
//! `crates/unexpand/src/tabstops.rs`。変更するときは両方を揃えること。共通化の候補)。
//!
//! - `-t` のリストは `,` か空白 (空白・タブ) で区切った数の並び。各 `-t` の指定は前の指定に
//!   追加される。
//! - 最後の値に `/N` を付けると、明示した位置より後ろは N の倍数の桁に、`+N` を付けると
//!   最後の位置から N ごとの桁にタブ位置を置く。
//! - 値が 1 つだけなら、その間隔でタブ位置を置く。何も指定しなければ 8。
//!
//! 桁は GNU と同じく `uintmax_t` (u64) で扱い、あふれは GNU と同じく折り返して扱う
//! (呼び出し側が `input line is too long` として検出する)。

use std::collections::HashMap;

use fsh_common::quote::locale_quote_bytes;

/// 解析途中のタブ位置 (GNU の `tab_list`・`extend_size`・`increment_size` 等)。
#[derive(Debug, Default)]
pub struct Builder {
    list: Vec<u64>,
    extend_size: u64,
    increment_size: u64,
    max_column_width: u64,
}

/// 確定したタブ位置 (GNU の `finalize_tab_stops` の後の状態)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabStops {
    /// 0 でなければ、すべてのタブ位置の間隔。
    tab_size: u64,
    /// 0 でなければ、明示した位置より後ろのタブの間隔 (`/N`)。
    extend_size: u64,
    /// 0 でなければ、最後の位置からのタブの間隔 (`+N`)。
    increment_size: u64,
    /// 明示したタブ位置 (`tab_size` が 0 のときに使う)。
    list: Vec<u64>,
    /// タブ位置の間隔の最大値 (unexpand が空白を溜めるバッファの大きさ)。
    pub max_column_width: u64,
}

impl Builder {
    pub fn new() -> Self {
        Self::default()
    }

    /// タブ位置 `tabval` を末尾に加える (GNU の `add_tab_stop`)。
    pub fn add_tab_stop(&mut self, tabval: u64) -> Result<(), String> {
        let prev = self.list.last().copied().unwrap_or(0);
        let width = tabval.saturating_sub(prev);
        self.list.push(tabval);
        if self.max_column_width < width {
            if usize::try_from(width).is_err() {
                return Err("tabs are too far apart".to_owned());
            }
            self.max_column_width = width;
        }
        Ok(())
    }

    fn set_extend_size(&mut self, tabval: u64, errors: &mut Vec<String>) -> bool {
        let ok = self.extend_size == 0;
        if !ok {
            errors.push("'/' specifier only allowed with the last value".to_owned());
        }
        self.extend_size = tabval;
        ok
    }

    fn set_increment_size(&mut self, tabval: u64, errors: &mut Vec<String>) -> bool {
        let ok = self.increment_size == 0;
        if !ok {
            errors.push("'+' specifier only allowed with the last value".to_owned());
        }
        self.increment_size = tabval;
        ok
    }

    /// `,` か空白で区切ったタブ位置のリストを加える (GNU の `parse_tab_stops`)。
    ///
    /// エラーがあれば、GNU が表示するメッセージを順に返す (呼び出し側は表示して終了コード 1 で
    /// 終了する)。`utf8` は引用符 ('…' / ‘…’) を決める。
    pub fn parse_tab_stops(&mut self, stops: &[u8], utf8: bool) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();
        let mut have_tabval = false;
        let mut tabval: u64 = 0;
        let mut extend_tabval = false;
        let mut increment_tabval = false;
        let mut num_start = 0;
        let mut ok = true;
        // あふれた数の後ろに `/` か `+` と数字が続くと、GNU は同じ範囲を読み直し続けて
        // 止まらない (エラーを出し続ける)。読み直す時点の状態とそれまでのエラーの数を覚えて
        // おき、同じ状態に戻ったら 1 周分のエラーを残して打ち切る
        let mut rescans = HashMap::new();
        let mut i = 0;
        while i < stops.len() {
            let c = stops[i];
            if c == b',' || c == b' ' || c == b'\t' {
                if have_tabval {
                    if extend_tabval {
                        if !self.set_extend_size(tabval, &mut errors) {
                            ok = false;
                            break;
                        }
                    } else if increment_tabval {
                        if !self.set_increment_size(tabval, &mut errors) {
                            ok = false;
                            break;
                        }
                    } else if let Err(e) = self.add_tab_stop(tabval) {
                        errors.push(e);
                        return Err(errors);
                    }
                }
                have_tabval = false;
            } else if c == b'/' || c == b'+' {
                if have_tabval {
                    errors.push(format!(
                        "'{}' specifier not at start of number: {}",
                        char::from(c),
                        locale_quote_bytes(&stops[i..], utf8)
                    ));
                    ok = false;
                }
                extend_tabval = c == b'/';
                increment_tabval = c == b'+';
            } else if c.is_ascii_digit() {
                if !have_tabval {
                    tabval = 0;
                    have_tabval = true;
                    num_start = i;
                }
                match tabval
                    .checked_mul(10)
                    .and_then(|v| v.checked_add(u64::from(c - b'0')))
                {
                    Some(v) => tabval = v,
                    None => {
                        let len = stops[num_start..]
                            .iter()
                            .take_while(|b| b.is_ascii_digit())
                            .count();
                        errors.push(format!(
                            "tab stop is too large {}",
                            locale_quote_bytes(&stops[num_start..num_start + len], utf8)
                        ));
                        ok = false;
                        let next = num_start + len - 1;
                        if next < i {
                            let state = (next, tabval, extend_tabval, increment_tabval);
                            if let Some(&n) = rescans.get(&state) {
                                errors.truncate(n);
                                break;
                            }
                            rescans.insert(state, errors.len());
                        }
                        i = next;
                    }
                }
            } else {
                errors.push(format!(
                    "tab size contains invalid character(s): {}",
                    locale_quote_bytes(&stops[i..], utf8)
                ));
                ok = false;
                break;
            }
            i += 1;
        }

        if ok && have_tabval {
            if extend_tabval {
                ok &= self.set_extend_size(tabval, &mut errors);
            } else if increment_tabval {
                ok &= self.set_increment_size(tabval, &mut errors);
            } else if let Err(e) = self.add_tab_stop(tabval) {
                errors.push(e);
                return Err(errors);
            }
        }
        if ok {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// 値を検査して確定する (GNU の `validate_tab_stops` と `finalize_tab_stops`)。
    pub fn finalize(self) -> Result<TabStops, String> {
        let mut prev = 0;
        for &tab in &self.list {
            if tab == 0 {
                return Err("tab size cannot be 0".to_owned());
            }
            if tab <= prev {
                return Err("tab sizes must be ascending".to_owned());
            }
            prev = tab;
        }
        if self.increment_size != 0 && self.extend_size != 0 {
            return Err("'/' specifier is mutually exclusive with '+'".to_owned());
        }
        let mut max_column_width = self.max_column_width;
        let tab_size = if self.list.is_empty() {
            max_column_width = if self.extend_size != 0 {
                self.extend_size
            } else if self.increment_size != 0 {
                self.increment_size
            } else {
                8
            };
            max_column_width
        } else if self.list.len() == 1 && self.extend_size == 0 && self.increment_size == 0 {
            self.list[0]
        } else {
            0
        };
        Ok(TabStops {
            tab_size,
            extend_size: self.extend_size,
            increment_size: self.increment_size,
            list: self.list,
            max_column_width,
        })
    }
}

impl TabStops {
    /// すべてのタブ位置が同じ間隔なら、その間隔。
    #[cfg(test)]
    pub fn uniform(&self) -> Option<u64> {
        (self.tab_size != 0).then_some(self.tab_size)
    }

    /// 桁 `column` の次のタブ位置 (GNU の `get_next_tab_column`)。
    ///
    /// `tab_index` は明示したタブ位置のうち次に調べるもの (行の先頭で 0)。明示した位置を
    /// 使い切って後ろにタブ位置が無ければ `None` (GNU の `last_tab`)。あふれた場合は
    /// 折り返した値 (`column` より小さい) を返す。
    #[inline]
    pub fn next_tab_column(&self, column: u64, tab_index: &mut usize) -> Option<u64> {
        if self.tab_size != 0 {
            return Some(next_multiple(column, self.tab_size));
        }
        while let Some(&tab) = self.list.get(*tab_index) {
            if column < tab {
                return Some(tab);
            }
            *tab_index += 1;
        }
        if self.extend_size != 0 {
            return Some(next_multiple(column, self.extend_size));
        }
        if self.increment_size != 0 {
            let end_tab = self.list.last().copied().unwrap_or(0);
            return Some(column.wrapping_add(
                self.increment_size - column.wrapping_sub(end_tab) % self.increment_size,
            ));
        }
        None
    }
}

/// `column` より大きい最小の `size` の倍数 (あふれたら折り返す)。
#[inline(always)]
fn next_multiple(column: u64, size: u64) -> u64 {
    let rem = if size.is_power_of_two() {
        column & (size - 1)
    } else {
        column % size
    };
    column.wrapping_add(size - rem)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(lists: &[&str]) -> Result<TabStops, Vec<String>> {
        let mut b = Builder::new();
        for list in lists {
            b.parse_tab_stops(list.as_bytes(), false)?;
        }
        b.finalize().map_err(|e| vec![e])
    }

    fn stops(lists: &[&str], columns: &[u64]) -> Vec<Option<u64>> {
        let tabs = parse(lists).unwrap();
        let mut index = 0;
        columns
            .iter()
            .map(|&c| tabs.next_tab_column(c, &mut index))
            .collect()
    }

    fn errors(lists: &[&str]) -> Vec<String> {
        parse(lists).unwrap_err()
    }

    #[test]
    fn default_and_single() {
        let tabs = parse(&[]).unwrap();
        assert_eq!(tabs.uniform(), Some(8));
        assert_eq!(tabs.max_column_width, 8);
        assert_eq!(
            stops(&[], &[0, 7, 8, 9]),
            [Some(8), Some(8), Some(16), Some(16)]
        );
        assert_eq!(
            stops(&["3"], &[0, 2, 3, 10]),
            [Some(3), Some(3), Some(6), Some(12)]
        );
        // 空のリストは指定なしと同じ
        assert_eq!(parse(&[""]).unwrap().uniform(), Some(8));
        // `/0` は値を設定しない
        assert_eq!(parse(&["/0"]).unwrap().uniform(), Some(8));
    }

    #[test]
    fn lists() {
        assert_eq!(
            stops(&["2,5", "9"], &[0, 2, 4, 5, 8, 9]),
            [Some(2), Some(5), Some(5), Some(9), Some(9), None]
        );
        assert_eq!(
            stops(&["2 4\t6"], &[0, 2, 4, 6]),
            [Some(2), Some(4), Some(6), None]
        );
        assert_eq!(
            stops(&["2,/5"], &[0, 2, 4, 5, 9, 10]),
            [Some(2), Some(5), Some(5), Some(10), Some(10), Some(15)]
        );
        assert_eq!(
            stops(&["2,+5"], &[0, 2, 6, 7, 12]),
            [Some(2), Some(7), Some(7), Some(12), Some(17)]
        );
        assert_eq!(parse(&["/4"]).unwrap().uniform(), Some(4));
        assert_eq!(parse(&["+4"]).unwrap().uniform(), Some(4));
        let tabs = parse(&["3,10"]).unwrap();
        assert_eq!(tabs.uniform(), None);
        assert_eq!(tabs.max_column_width, 7);
    }

    #[test]
    fn overflow_wraps() {
        let tabs = parse(&["5,+18446744073709551615"]).unwrap();
        let mut index = 0;
        assert_eq!(tabs.next_tab_column(7, &mut index), Some(4));
        // 32 ビット環境では、間隔が SIZE_MAX を超えるため GNU と同じくエラーになる
        if cfg!(target_pointer_width = "64") {
            let tabs = parse(&["18446744073709551615"]).unwrap();
            assert_eq!(tabs.next_tab_column(1, &mut 0), Some(u64::MAX));
        } else {
            assert_eq!(
                errors(&["18446744073709551615"]),
                ["tabs are too far apart"]
            );
        }
    }

    #[test]
    fn error_messages() {
        assert_eq!(errors(&["0"]), ["tab size cannot be 0"]);
        assert_eq!(errors(&["3,2"]), ["tab sizes must be ascending"]);
        assert_eq!(errors(&["3", "3"]), ["tab sizes must be ascending"]);
        assert_eq!(
            errors(&["+3,/2"]),
            ["'/' specifier is mutually exclusive with '+'"]
        );
        assert_eq!(
            errors(&["/2,/3"]),
            ["'/' specifier only allowed with the last value"]
        );
        assert_eq!(
            errors(&["+2", "+3"]),
            ["'+' specifier only allowed with the last value"]
        );
        assert_eq!(
            errors(&["1+2/3"]),
            [
                "'+' specifier not at start of number: '+2/3'",
                "'/' specifier not at start of number: '/3'"
            ]
        );
        assert_eq!(
            errors(&["4a,5"]),
            ["tab size contains invalid character(s): 'a,5'"]
        );
        assert_eq!(
            errors(&["99999999999999999999x"]),
            [
                "tab stop is too large '99999999999999999999'",
                "tab size contains invalid character(s): 'x'"
            ]
        );
        // `,` で (あふれる前の) 値をタブ位置に加える。32 ビット環境では間隔が SIZE_MAX を
        // 超えるため、GNU と同じくその場でエラーになる
        let too_large = "tab stop is too large '99999999999999999999'";
        if cfg!(target_pointer_width = "64") {
            assert_eq!(errors(&["99999999999999999999,3"]), [too_large]);
        } else {
            assert_eq!(
                errors(&["99999999999999999999,3"]),
                [too_large, "tabs are too far apart"]
            );
        }
    }

    #[test]
    fn endless_rescan_is_cut() {
        // GNU は同じエラーを出し続ける。1 周分で打ち切る
        assert_eq!(
            errors(&["99999999999999999999/3"]),
            [
                "tab stop is too large '99999999999999999999'",
                "'/' specifier not at start of number: '/3'",
                "tab stop is too large '99999999999999999999'",
            ]
        );
        // 読み直しで値が変わり、止まる場合
        assert_eq!(
            errors(&["18446744073709551616/5"]),
            [
                "tab stop is too large '18446744073709551616'",
                "'/' specifier not at start of number: '/5'",
            ]
        );
    }

    #[test]
    fn utf8_quotes() {
        let mut b = Builder::new();
        assert_eq!(
            b.parse_tab_stops(b"x", true),
            Err(vec![
                "tab size contains invalid character(s): \u{2018}x\u{2019}".to_owned()
            ])
        );
    }
}
