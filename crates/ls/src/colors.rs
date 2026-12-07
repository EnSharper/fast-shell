//! 色の指定 (`LS_COLORS` の解釈と既定の色。ls.c の `parse_ls_color`・`get_funky_string`・
//! `known_term_type` と `color_indicator` の既定値)。

/// 色の種類 (ls.c の `enum indicator_no`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ind {
    Left = 0,
    Right,
    End,
    Reset,
    Norm,
    File,
    Dir,
    Link,
    Fifo,
    Sock,
    Blk,
    Chr,
    Missing,
    Orphan,
    Exec,
    #[expect(
        dead_code,
        reason = "S_ISDOOR のファイルは無いが、LS_COLORS の名前の並びに要る"
    )]
    Door,
    Setuid,
    Setgid,
    Sticky,
    OtherWritable,
    StickyOtherWritable,
    Cap,
    MultiHardlink,
    ClrToEol,
}

/// `LS_COLORS` の 2 文字の名前 (`indicator_name`。[`Ind`] と同じ順)。
const INDICATOR_NAME: [&[u8; 2]; 24] = [
    b"lc", b"rc", b"ec", b"rs", b"no", b"fi", b"di", b"ln", b"pi", b"so", b"bd", b"cd", b"mi",
    b"or", b"ex", b"do", b"su", b"sg", b"st", b"ow", b"tw", b"ca", b"mh", b"cl",
];

/// 既定の色 (`color_indicator` の初期値。`None` は未定義)。
const DEFAULTS: [Option<&[u8]>; 24] = [
    Some(b"\x1b["),
    Some(b"m"),
    None,
    Some(b"0"),
    None,
    None,
    Some(b"01;34"),
    Some(b"01;36"),
    Some(b"33"),
    Some(b"01;35"),
    Some(b"01;33"),
    Some(b"01;33"),
    None,
    None,
    Some(b"01;32"),
    Some(b"01;35"),
    Some(b"37;41"),
    Some(b"30;43"),
    Some(b"37;44"),
    Some(b"34;42"),
    Some(b"30;42"),
    None,
    None,
    Some(b"\x1b[K"),
];

/// dircolors の既定のデータベースの `TERM` の行 (dircolors.hin)。
const TERMS: &[&[u8]] = &[
    b"Eterm",
    b"ansi",
    b"*color*",
    b"con[0-9]*x[0-9]*",
    b"cons25",
    b"console",
    b"cygwin",
    b"*direct*",
    b"dtterm",
    b"gnome",
    b"hurd",
    b"jfbterm",
    b"konsole",
    b"kterm",
    b"linux",
    b"linux-c",
    b"mlterm",
    b"putty",
    b"rxvt*",
    b"screen*",
    b"st",
    b"terminator",
    b"tmux*",
    b"vt100",
    b"xterm*",
];

/// 拡張子ごとの色 (`struct color_ext_type`)。
#[derive(Debug)]
pub struct Ext {
    pub ext: Vec<u8>,
    pub seq: Vec<u8>,
    /// 大文字・小文字を区別して比べるか。
    pub exact: bool,
    /// 優先順位により一致しえない (gnulib が `ext.len` を `SIZE_MAX` にしたもの)。
    pub disabled: bool,
}

/// 色の設定。
#[derive(Debug)]
pub struct Colors {
    ind: [Option<Vec<u8>>; 24],
    /// 後に書いたものが先 (gnulib の連結リストと同じ順)。
    pub exts: Vec<Ext>,
    /// `ln=target`。
    pub symlink_as_referent: bool,
}

impl Default for Colors {
    fn default() -> Self {
        Colors {
            ind: DEFAULTS.map(|d| d.map(<[u8]>::to_vec)),
            exts: Vec::new(),
            symlink_as_referent: false,
        }
    }
}

/// `LS_COLORS` を解釈した結果。
pub enum Parsed {
    /// 色を使う。
    Colors(Box<Colors>),
    /// 色を使わない。`messages` は表示するエラー (`ls: ` の後ろ)。
    NoColor { messages: Vec<Vec<u8>> },
}

impl Colors {
    /// 色の文字列 (`None` は未定義)。
    #[inline]
    pub fn get(&self, i: Ind) -> Option<&[u8]> {
        self.ind[i as usize].as_deref()
    }

    /// `is_colored`。
    #[inline]
    pub fn is_colored(&self, i: Ind) -> bool {
        match self.get(i) {
            None => false,
            Some(s) => !(s.is_empty() || s == b"0" || s == b"00"),
        }
    }

    /// 名前 `name` の拡張子の色の番号 (`get_color_indicator` の拡張子の照合)。
    pub fn ext_color(&self, name: &[u8]) -> Option<usize> {
        let len = name.len();
        self.exts.iter().position(|e| {
            if e.disabled || e.ext.len() > len {
                return false;
            }
            let tail = &name[len - e.ext.len()..];
            if e.exact {
                tail == e.ext.as_slice()
            } else {
                tail.eq_ignore_ascii_case(&e.ext)
            }
        })
    }
}

/// `TERM` が dircolors の既定のデータベースにある端末か (`known_term_type`)。
fn known_term_type(term: Option<&[u8]>, fnmatch: &dyn Fn(&[u8], &[u8]) -> bool) -> bool {
    match term {
        Some(t) if !t.is_empty() => TERMS.iter().any(|p| fnmatch(p, t)),
        _ => false,
    }
}

/// `parse_ls_color`。`getenv` で `LS_COLORS`・`COLORTERM`・`TERM` を読む。`fnmatch` はフラグ
/// 無しの `fnmatch` (一致すれば真)。
pub fn parse(
    getenv: &dyn Fn(&str) -> Option<Vec<u8>>,
    fnmatch: &dyn Fn(&[u8], &[u8]) -> bool,
    utf8: bool,
) -> Parsed {
    let spec = match getenv("LS_COLORS") {
        Some(s) if !s.is_empty() => s,
        _ => {
            let colorterm = getenv("COLORTERM").is_some_and(|c| !c.is_empty());
            if !colorterm && !known_term_type(getenv("TERM").as_deref(), fnmatch) {
                return Parsed::NoColor {
                    messages: Vec::new(),
                };
            }
            return Parsed::Colors(Box::default());
        }
    };
    // C の文字列として NUL より前を見る
    let spec = match spec.iter().position(|&c| c == 0) {
        Some(n) => &spec[..n],
        None => &spec[..],
    };
    let mut colors = Colors::default();
    let mut messages = Vec::new();
    let mut p = 0;
    let at = |p: usize| spec.get(p).copied().unwrap_or(0);
    let ok = loop {
        match at(p) {
            b':' => p += 1,
            0 => break true,
            b'*' => {
                p += 1;
                let Some(ext) = funky_string(spec, &mut p, true) else {
                    break false;
                };
                if at(p) != b'=' {
                    break false;
                }
                p += 1;
                let Some(seq) = funky_string(spec, &mut p, false) else {
                    break false;
                };
                colors.exts.insert(
                    0,
                    Ext {
                        ext,
                        seq,
                        exact: false,
                        disabled: false,
                    },
                );
            }
            c0 => {
                p += 1;
                let c1 = at(p);
                if c1 == 0 {
                    break false;
                }
                p += 1;
                if at(p) != b'=' {
                    // gnulib は `=` を読み飛ばしてから失敗とする
                    break false;
                }
                p += 1;
                let label = [c0, c1];
                match INDICATOR_NAME.iter().position(|n| **n == label) {
                    Some(i) => match funky_string(spec, &mut p, false) {
                        Some(s) => colors.ind[i] = Some(s),
                        None => {
                            // GNU は値の解釈に失敗しても `unrecognized prefix` を表示する
                            messages.push(
                                format!(
                                    "unrecognized prefix: {}",
                                    fsh_common::quote::locale_quote_bytes(&label, utf8)
                                )
                                .into_bytes(),
                            );
                            break false;
                        }
                    },
                    None => {
                        messages.push(
                            format!(
                                "unrecognized prefix: {}",
                                fsh_common::quote::locale_quote_bytes(&label, utf8)
                            )
                            .into_bytes(),
                        );
                        break false;
                    }
                }
            }
        }
    };
    if !ok {
        messages.push(b"unparsable value for LS_COLORS environment variable".to_vec());
        return Parsed::NoColor { messages };
    }
    // 大文字・小文字だけが異なる拡張子に別の色があれば区別して比べる。同じ拡張子の後の
    // 定義 (リストでは後ろ) は一致しえない
    let n = colors.exts.len();
    for i in 0..n {
        let mut case_ignored = false;
        for j in i + 1..n {
            let (a, b) = colors.exts.split_at_mut(j);
            let (e1, e2) = (&mut a[i], &mut b[0]);
            if e2.disabled || e1.ext.len() != e2.ext.len() {
                continue;
            }
            if e1.ext == e2.ext {
                e2.disabled = true;
            } else if e1.ext.eq_ignore_ascii_case(&e2.ext) {
                if case_ignored {
                    e2.disabled = true;
                } else if e1.seq == e2.seq {
                    e2.disabled = true;
                    case_ignored = true;
                } else {
                    e1.exact = true;
                    e2.exact = true;
                }
            }
        }
    }
    if colors.get(Ind::Link) == Some(b"target") {
        colors.symlink_as_referent = true;
    }
    Parsed::Colors(Box::new(colors))
}

/// `get_funky_string`。`spec[*p..]` から 1 つの値を読み、`*p` を値の終わり (`:`・`=`・末尾)
/// に進める。`equals_end` なら `=` でも終わる。不正なら `None`。
fn funky_string(spec: &[u8], p: &mut usize, equals_end: bool) -> Option<Vec<u8>> {
    #[derive(PartialEq)]
    enum St {
        Gnd,
        Backslash,
        Octal,
        Hex,
        Caret,
    }
    let at = |p: usize| spec.get(p).copied().unwrap_or(0);
    let mut out = Vec::new();
    let mut num: u8 = 0;
    let mut st = St::Gnd;
    loop {
        let c = at(*p);
        match st {
            St::Gnd => match c {
                b':' | 0 => return Some(out),
                b'\\' => {
                    st = St::Backslash;
                    *p += 1;
                }
                b'^' => {
                    st = St::Caret;
                    *p += 1;
                }
                b'=' if equals_end => return Some(out),
                _ => {
                    out.push(c);
                    *p += 1;
                }
            },
            St::Backslash => {
                match c {
                    b'0'..=b'7' => {
                        st = St::Octal;
                        num = c - b'0';
                    }
                    b'x' | b'X' => {
                        st = St::Hex;
                        num = 0;
                    }
                    b'a' => num = 7,
                    b'b' => num = 8,
                    b'e' => num = 27,
                    b'f' => num = 12,
                    b'n' => num = b'\n',
                    b'r' => num = b'\r',
                    b't' => num = b'\t',
                    b'v' => num = 11,
                    b'?' => num = 127,
                    b'_' => num = b' ',
                    0 => return None,
                    _ => num = c,
                }
                if st == St::Backslash {
                    out.push(num);
                    st = St::Gnd;
                }
                *p += 1;
            }
            St::Octal => {
                if (b'0'..=b'7').contains(&c) {
                    num = (num << 3).wrapping_add(c - b'0');
                    *p += 1;
                } else {
                    out.push(num);
                    st = St::Gnd;
                }
            }
            St::Hex => {
                let d = match c {
                    b'0'..=b'9' => c - b'0',
                    b'a'..=b'f' => c - b'a' + 10,
                    b'A'..=b'F' => c - b'A' + 10,
                    _ => {
                        out.push(num);
                        st = St::Gnd;
                        continue;
                    }
                };
                num = (num << 4).wrapping_add(d);
                *p += 1;
            }
            St::Caret => {
                st = St::Gnd;
                if (b'@'..=b'~').contains(&c) {
                    out.push(c & 0o37);
                    *p += 1;
                } else if c == b'?' {
                    out.push(127);
                    *p += 1;
                } else {
                    return None;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glob(p: &[u8], s: &[u8]) -> bool {
        // テスト用: `*` だけを扱う
        fn m(p: &[u8], s: &[u8]) -> bool {
            match p.first() {
                None => s.is_empty(),
                Some(b'*') => (0..=s.len()).any(|i| m(&p[1..], &s[i..])),
                Some(&c) => s.first() == Some(&c) && m(&p[1..], &s[1..]),
            }
        }
        m(p, s)
    }

    fn parse_with(vars: &[(&str, &str)]) -> Parsed {
        let get = |k: &str| {
            vars.iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.as_bytes().to_vec())
        };
        parse(&get, &glob, false)
    }

    #[test]
    fn funky() {
        let f = |s: &[u8], eq| {
            let mut p = 0;
            funky_string(s, &mut p, eq).map(|v| (v, p))
        };
        assert_eq!(f(b"01;34:x", false), Some((b"01;34".to_vec(), 5)));
        assert_eq!(f(b"\\e[1m", false), Some((b"\x1b[1m".to_vec(), 5)));
        assert_eq!(
            f(b"\\101\\x41^A^?", false),
            Some((b"AA\x01\x7f".to_vec(), 12))
        );
        assert_eq!(f(b"a=b", true), Some((b"a".to_vec(), 1)));
        assert_eq!(f(b"a=b", false), Some((b"a=b".to_vec(), 3)));
        assert_eq!(f(b"^ ", false), None);
        assert_eq!(f(b"\\", false), None);
    }

    #[test]
    fn ls_colors() {
        let Parsed::Colors(c) = parse_with(&[("LS_COLORS", "di=1:*.TXT=31:*.txt=32:ln=target")])
        else {
            panic!()
        };
        assert_eq!(c.get(Ind::Dir), Some(&b"1"[..]));
        assert!(c.symlink_as_referent);
        assert_eq!(c.exts[c.ext_color(b"a.txt").unwrap()].seq, b"32");
        assert_eq!(c.exts[c.ext_color(b"a.TXT").unwrap()].seq, b"31");
        assert!(c.ext_color(b"a.Txt").is_none());
        let Parsed::NoColor { messages } = parse_with(&[("LS_COLORS", "xx=1")]) else {
            panic!()
        };
        assert_eq!(messages.len(), 2);
        let Parsed::NoColor { messages } = parse_with(&[("TERM", "dumb")]) else {
            panic!()
        };
        assert!(messages.is_empty());
        assert!(matches!(
            parse_with(&[("TERM", "xterm-256color")]),
            Parsed::Colors(_)
        ));
    }
}
