//! `--debug` の注釈 (キーの下線) と警告 (GNU の `debug_line`・`key_warnings`)。

use std::io;

use fsh_common::ctype::field_sep;
use fsh_common::f80;
use fsh_common::out::Out;
use fsh_common::quote::locale_quote;

use crate::compare::{getmonth, traverse_raw_number, unit_order, Comparator};
use crate::key::{begfield, limfield, Key};
use fsh_common::width::mbswidth;

/// 行を注釈付きで書く (GNU の `write_line` の `debug` の場合)。
pub fn write_debug_line(
    out: &mut Out,
    line: &[u8],
    cmp: &Comparator,
    utf8: bool,
) -> io::Result<()> {
    let mut text = Vec::with_capacity(line.len() + 1);
    text.extend(line.iter().map(|&c| if c == b'\t' { b'>' } else { c }));
    text.push(b'\n');
    out.write(&text)?;
    let mut keys = cmp.keys.iter();
    match keys.next() {
        None => debug_key(out, line, None, utf8)?,
        Some(first) => {
            debug_key(out, line, Some((first, cmp.tab)), utf8)?;
            for key in keys {
                debug_key(out, line, Some((key, cmp.tab)), utf8)?;
            }
            if !(cmp.unique || cmp.stable) {
                debug_key(out, line, None, utf8)?;
            }
        }
    }
    Ok(())
}

/// 表示幅 (タブは 1 桁。GNU の `debug_width`)。
fn debug_width(s: &[u8], utf8: bool) -> usize {
    let tabs = s.iter().filter(|&&c| c == b'\t').count();
    mbswidth(s, utf8).max(0) as usize + tabs
}

/// キーの範囲に下線を引く (GNU の `debug_key`)。
fn debug_key(
    out: &mut Out,
    line: &[u8],
    key: Option<(&Key, Option<u8>)>,
    utf8: bool,
) -> io::Result<()> {
    let mut beg = 0;
    let mut lim = line.len();
    if let Some((key, tab)) = key {
        if key.sword != usize::MAX {
            beg = begfield(line, key, tab);
        }
        if key.eword != usize::MAX {
            lim = limfield(line, key, tab);
        }
        if (key.skipsblanks && key.sword == usize::MAX) || key.month || key.is_numeric() {
            // 終了位置に NUL を置いた文字列として空白を読み飛ばす
            let bound = if beg <= lim { lim } else { line.len() };
            while beg < bound && field_sep(line[beg]) {
                beg += 1;
            }
            let tighter = if lim < beg {
                lim
            } else if key.month {
                match getmonth(&line[beg..lim]) {
                    (0, _) => beg,
                    (_, end) => beg + end,
                }
            } else if key.general_numeric {
                let s = &line[beg..lim];
                let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
                beg + f80::strtold(&s[..end]).len
            } else if key.numeric || key.human_numeric {
                let s = &line[..lim];
                let start = beg + usize::from(beg < lim && line[beg] == b'-');
                let (max_digit, p) = traverse_raw_number(s, start);
                if max_digit >= b'0' {
                    let c = s.get(p).copied().unwrap_or(0);
                    p + usize::from(key.human_numeric && unit_order(c) != 0)
                } else {
                    beg
                }
            } else {
                lim
            };
            lim = tighter;
        }
    }
    let offset = debug_width(&line[..beg.min(line.len())], utf8);
    let width = if lim > beg {
        debug_width(&line[beg..lim], utf8)
    } else {
        0
    };
    let mut buf = vec![b' '; offset];
    if width == 0 {
        buf.extend_from_slice(b"^ no match for key\n");
    } else {
        buf.extend(std::iter::repeat_n(b'_', width));
        buf.push(b'\n');
    }
    out.write(&buf)
}

/// データに依存しない警告を出す (GNU の `key_warnings`)。
pub fn key_warnings(
    keys: &[Key],
    gkey: &Key,
    gkey_only: bool,
    tab: Option<u8>,
    stable: bool,
    unique: bool,
    utf8: bool,
) {
    let warn = |msg: String| fsh_common::report_error("sort", msg);
    let mut ugkey = *gkey;
    let mut basic_numeric_field = false;
    let mut general_numeric_field = false;
    let mut basic_numeric_field_span = false;
    let mut general_numeric_field_span = false;
    for (i, key) in keys.iter().enumerate() {
        let keynum = i + 1;
        if key.is_numeric() {
            if key.general_numeric {
                general_numeric_field = true;
            } else {
                basic_numeric_field = true;
            }
        }
        if key.traditional_used {
            let sword = if key.sword == usize::MAX {
                0
            } else {
                key.sword
            };
            let eword = key.eword;
            let mut obuf = format!("+{sword}");
            let mut nbuf = format!("-k {}", sword.wrapping_add(1));
            if key.eword != usize::MAX {
                obuf.push_str(&format!(" -{}", eword.wrapping_add(1)));
                nbuf.push_str(&format!(
                    ",{}",
                    eword
                        .wrapping_add(1)
                        .wrapping_add(usize::from(key.echar == usize::MAX))
                ));
            }
            warn(format!(
                "obsolescent key {} used; consider {} instead",
                locale_quote(&obuf, utf8),
                locale_quote(&nbuf, utf8)
            ));
        }
        let zero_width = key.sword != usize::MAX && key.eword < key.sword;
        if zero_width {
            warn(format!("key {keynum} has zero width and will be ignored"));
        }
        let implicit_skip = key.is_numeric() || key.month;
        let line_offset = key.eword == 0 && key.echar != 0;
        if !zero_width
            && !gkey_only
            && tab.is_none()
            && !line_offset
            && ((!key.skipsblanks && !implicit_skip)
                || (!key.skipsblanks && key.schar != 0)
                || (!key.skipeblanks && key.echar != 0))
        {
            warn(format!(
                "leading blanks are significant in key {keynum}; consider also specifying 'b'"
            ));
        }
        if !gkey_only && key.is_numeric() {
            let sword = key.sword.wrapping_add(1);
            let eword = key.eword.wrapping_add(1);
            let sword = if sword == 0 { 1 } else { sword };
            if eword == 0 || sword < eword {
                warn(format!("key {keynum} is numeric and spans multiple fields"));
                if key.general_numeric {
                    general_numeric_field_span = true;
                } else {
                    basic_numeric_field_span = true;
                }
            }
        }
        if ugkey.ignore != crate::key::Ignore::None && ugkey.ignore == key.ignore {
            ugkey.ignore = crate::key::Ignore::None;
        }
        if ugkey.translate && key.translate {
            ugkey.translate = false;
        }
        ugkey.skipsblanks &= !key.skipsblanks;
        ugkey.skipeblanks &= !key.skipeblanks;
        ugkey.month &= !key.month;
        ugkey.numeric &= !key.numeric;
        ugkey.general_numeric &= !key.general_numeric;
        ugkey.human_numeric &= !key.human_numeric;
        ugkey.random &= !key.random;
        ugkey.version &= !key.version;
        ugkey.reverse &= !key.reverse;
    }

    // C ロケールの小数点は '.'、桁区切りは無い
    let decimal_point = b'.';
    let mut number_locale_warned = false;
    if basic_numeric_field_span || general_numeric_field_span {
        if tab == Some(decimal_point) {
            warn(format!(
                "field separator {} is treated as a decimal point in numbers",
                locale_quote(".", utf8)
            ));
            number_locale_warned = true;
        } else if tab == Some(b'-') {
            warn(format!(
                "field separator {} is treated as a minus sign in numbers",
                locale_quote("-", utf8)
            ));
        } else if general_numeric_field_span && tab == Some(b'+') {
            warn(format!(
                "field separator {} is treated as a plus sign in numbers",
                locale_quote("+", utf8)
            ));
        }
    }
    if (basic_numeric_field || general_numeric_field) && !number_locale_warned {
        let note = if tab == Some(decimal_point) {
            ""
        } else {
            "note "
        };
        warn(format!(
            "{note}numbers use {} as a decimal point in this locale",
            locale_quote(".", utf8)
        ));
    }

    if !ugkey.is_default_compare() || (ugkey.reverse && (stable || unique) && !keys.is_empty()) {
        let ugkey_reverse = ugkey.reverse;
        if !(stable || unique) {
            ugkey.reverse = false;
        }
        let opts = ugkey.to_opts();
        let msg = if opts.len() == 1 {
            format!("option '-{opts}' is ignored")
        } else {
            format!("options '-{opts}' are ignored")
        };
        warn(msg);
        ugkey.reverse = ugkey_reverse;
    }
    if ugkey.reverse && !(stable || unique) && !keys.is_empty() {
        warn("option '-r' only applies to last-resort comparison".to_owned());
    }
}
