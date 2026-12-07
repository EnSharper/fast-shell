//! `%q` の引用 (gnulib の `quotearg_buffer_restyled` の `shell_escape_quoting_style`)。
//!
//! gnulib の処理 (`'` を含む場合の書き直しの癖も含めて) を移植したもの。
//! `fsh_common::quotearg::quotearg(arg, QuotingStyle::ShellEscape, utf8)` と同じ処理なので、
//! 将来はそちらに置き換える予定。

/// 引用の途中で外側の引用符が必要になった (gnulib の `force_outer_quoting_style`)。
struct ForceOuter;

/// 1 回の走査の状態。
struct Pass {
    out: Vec<u8>,
    /// `$'...'` を閉じる必要がある (gnulib の `pending_shell_escape_end`)。
    pending: bool,
    encountered_single_quote: bool,
    all_compat: bool,
}

/// UTF-8 の文字 1 つ (不正・途中で終わるなら `None`)。
fn decode_utf8(s: &[u8]) -> Option<(usize, char)> {
    let len = match s[0] {
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return None,
    };
    let c = std::str::from_utf8(s.get(..len)?).ok()?.chars().next()?;
    Some((len, c))
}

impl Pass {
    fn start_esc(&mut self, elide: bool) -> Result<(), ForceOuter> {
        if elide {
            return Err(ForceOuter);
        }
        if !self.pending {
            self.out.extend_from_slice(b"'$'");
            self.pending = true;
        }
        self.out.push(b'\\');
        Ok(())
    }

    fn end_esc(&mut self, escaping: bool) {
        if self.pending && !escaping {
            self.out.extend_from_slice(b"''");
            self.pending = false;
        }
    }

    /// 引数を 1 回走査する。`elide` は外側の引用符を省く (`shell_escape_quoting_style`) か。
    fn run(&mut self, arg: &[u8], utf8: bool, elide: bool) -> Result<(), ForceOuter> {
        if !elide {
            self.out.push(b'\'');
        }
        let mut i = 0;
        while i < arg.len() {
            let mut c = arg[i];
            let mut escaping = false;
            let mut compat = false;
            let mut esc = None;
            match c {
                0x07 => esc = Some(b'a'),
                0x08 => esc = Some(b'b'),
                0x0c => esc = Some(b'f'),
                0x0b => esc = Some(b'v'),
                b'\n' | b'\r' | b'\t' => {
                    if elide {
                        return Err(ForceOuter);
                    }
                    esc = Some(match c {
                        b'\n' => b'n',
                        b'\r' => b'r',
                        _ => b't',
                    });
                }
                b'\\' | b'?' => {
                    if elide {
                        return Err(ForceOuter);
                    }
                }
                b'{' | b'}' | b'#' | b'~' | b' ' => {
                    let special = match c {
                        b'{' | b'}' => arg.len() == 1 && i == 0,
                        b'#' | b'~' => i == 0,
                        _ => true,
                    };
                    if special {
                        compat = true;
                        if elide {
                            return Err(ForceOuter);
                        }
                    }
                }
                b'!' | b'"' | b'$' | b'&' | b'(' | b')' | b'*' | b';' | b'<' | b'=' | b'>'
                | b'[' | b'^' | b'`' | b'|' => {
                    if elide {
                        return Err(ForceOuter);
                    }
                }
                b'\'' => {
                    self.encountered_single_quote = true;
                    compat = true;
                    if elide {
                        return Err(ForceOuter);
                    }
                    self.out.extend_from_slice(b"'\\'");
                    self.pending = false;
                }
                b'%'
                | b'+'
                | b','
                | b'-'
                | b'.'
                | b'/'
                | b'0'..=b'9'
                | b':'
                | b'A'..=b'Z'
                | b']'
                | b'_'
                | b'a'..=b'z' => compat = true,
                _ => {
                    // マルチバイト文字か、印字できない 1 バイト
                    let (m, printable) = if !utf8 || c < 0x80 {
                        (1, (0x20..0x7f).contains(&c))
                    } else {
                        match decode_utf8(&arg[i..]) {
                            Some((len, ch)) => (len, crate::printable::is_printable(ch)),
                            None => (1, false),
                        }
                    };
                    compat = printable;
                    if m > 1 || !printable {
                        let ilim = i + m;
                        loop {
                            if !printable {
                                self.start_esc(elide)?;
                                escaping = true;
                                self.out.push(b'0' + (c >> 6));
                                self.out.push(b'0' + ((c >> 3) & 7));
                                c = b'0' + (c & 7);
                            }
                            if ilim <= i + 1 {
                                break;
                            }
                            self.end_esc(escaping);
                            self.out.push(c);
                            i += 1;
                            c = arg[i];
                        }
                    }
                }
            }
            if let Some(e) = esc {
                self.start_esc(elide)?;
                escaping = true;
                c = e;
            }
            self.end_esc(escaping);
            self.out.push(c);
            if !compat {
                self.all_compat = false;
            }
            i += 1;
        }
        if self.out.is_empty() && elide {
            return Err(ForceOuter);
        }
        Ok(())
    }
}

/// 引用せずにそのまま出力できる文字 (どの位置でも特別な意味を持たない ASCII) だけからなるか。
pub fn is_plain(arg: &[u8]) -> bool {
    !arg.is_empty()
        && arg.iter().all(|&c| {
            matches!(c, b'%' | b'+' | b',' | b'-' | b'.' | b'/' | b'0'..=b'9' | b':' | b'A'..=b'Z' | b']' | b'_' | b'a'..=b'z')
        })
}

/// `quotearg_style (shell_escape_quoting_style, arg)`。
pub fn shell_escape(arg: &[u8], utf8: bool) -> Vec<u8> {
    let mut pass = Pass {
        out: Vec::with_capacity(arg.len() + 2),
        pending: false,
        encountered_single_quote: false,
        all_compat: true,
    };
    if pass.run(arg, utf8, true).is_ok() {
        return pass.out;
    }
    // shell_escape_always_quoting_style で引用し直す
    let mut pass = Pass {
        out: Vec::with_capacity(arg.len() + 4),
        pending: false,
        encountered_single_quote: false,
        all_compat: true,
    };
    let always = |p: &mut Pass| {
        // 外側の引用符を省かないので ForceOuter にはならない
        let _ = p.run(arg, utf8, false);
        p.out.push(b'\'');
    };
    always(&mut pass);
    if pass.encountered_single_quote {
        if pass.all_compat {
            // c_quoting_style: 二重引用符で囲む (中身はすべてそのまま出せる文字)
            let mut out = Vec::with_capacity(arg.len() + 2);
            out.push(b'"');
            out.extend_from_slice(arg);
            out.push(b'"');
            return out;
        }
        // gnulib は `'` を見つけると長さだけを数える走査に切り替え、最後に書き直す。
        // そのとき `$'...'` を閉じる状態 (pending) を引き継ぐ癖も再現する
        pass.out.clear();
        pass.encountered_single_quote = false;
        always(&mut pass);
    }
    pass.out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(s: &[u8]) -> String {
        String::from_utf8(shell_escape(s, false)).unwrap()
    }

    #[test]
    fn gnu_outputs() {
        assert_eq!(q(b""), "''");
        assert_eq!(q(b"abc"), "abc");
        assert_eq!(q(b"a:b"), "a:b");
        assert_eq!(q(b"{a,b}"), "{a,b}");
        assert_eq!(q(b"{"), "'{'");
        assert_eq!(q(b"a b"), "'a b'");
        assert_eq!(q(b"#a"), "'#a'");
        assert_eq!(q(b"a#"), "a#");
        assert_eq!(q(b"it's"), "\"it's\"");
        assert_eq!(q(b"$'a"), "'$'\\''a'");
        assert_eq!(q(b"a\x01'b"), "'a'$'\\001'\\''b'");
        assert_eq!(q(b"a b'c\x01"), "'''a b'\\''c'$'\\001'");
        assert_eq!(q(b"\x01'"), "''$'\\001'\\'''");
        assert_eq!(q(b"a\nb"), "'a'$'\\n''b'");
        assert_eq!(q("\u{e9}".as_bytes()), "''$'\\303\\251'");
        assert_eq!(shell_escape("\u{e9}".as_bytes(), true), "\u{e9}".as_bytes());
    }
}
