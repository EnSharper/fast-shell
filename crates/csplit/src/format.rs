//! 出力ファイル名の接尾辞 (`-b FORMAT` と `-n DIGITS`)。
//!
//! GNU csplit は `-b` の書式を `max_out` で検査してから `sprintf (buf, suffix, num)` で使う。
//! 受け付けるのは `%` の変換 1 つ (フラグ `-` `0` `'` `#`、幅、精度、変換 `d` `i` `u` `o` `x`
//! `X`) と `%%`。

/// 検査済みの接尾辞の書式。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suffix {
    /// 変換の前のリテラル (`%%` は `%` にしてある)。
    before: Vec<u8>,
    spec: Spec,
    /// 変換の後のリテラル。
    after: Vec<u8>,
}

/// 整数の変換指定。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Spec {
    left: bool,
    zero: bool,
    alt: bool,
    width: usize,
    precision: Option<usize>,
    conv: u8,
}

impl Spec {
    /// `n` を変換した結果の長さ ([`Suffix::render`] の変換の部分と同じ)。
    fn field_len(&self, n: u32) -> u64 {
        let mut digits = match self.conv {
            b'o' => format!("{n:o}"),
            b'x' | b'X' => format!("{n:x}"),
            _ => n.to_string(),
        }
        .len() as u64;
        let mut leading_zero = n == 0;
        if let Some(p) = self.precision {
            let p = p as u64;
            if p == 0 && n == 0 {
                digits = 0;
                leading_zero = false;
            } else if digits < p {
                digits = p;
                leading_zero = true;
            }
        }
        let prefix = match self.conv {
            b'o' if self.alt && !leading_zero => 1,
            b'x' | b'X' if self.alt && n != 0 => 2,
            _ => 0,
        };
        (digits + prefix).max(self.width as u64)
    }
}

/// printf のフラグ `'` と `#` (GNU の `FLAG_THOUSANDS` と `FLAG_ALTERNATIVE`)。
const FLAG_THOUSANDS: u8 = 1;
const FLAG_ALTERNATIVE: u8 = 2;

impl Suffix {
    /// `-n DIGITS` の既定の書式 (`%0*d`)。
    pub fn digits(width: usize) -> Suffix {
        Suffix {
            before: Vec::new(),
            spec: Spec {
                left: false,
                zero: true,
                alt: false,
                width,
                precision: None,
                conv: b'd',
            },
            after: Vec::new(),
        }
    }

    /// `-b FORMAT` を検査する (GNU の `max_out`)。エラーならメッセージを返す。
    pub fn parse(format: &[u8]) -> Result<Suffix, String> {
        let at = |i: usize| format.get(i).copied().unwrap_or(0);
        let mut parts: [Vec<u8>; 2] = [Vec::new(), Vec::new()];
        let mut spec = None;
        let mut i = 0;
        while i < format.len() {
            let c = format[i];
            if c != b'%' {
                parts[usize::from(spec.is_some())].push(c);
                i += 1;
                continue;
            }
            i += 1;
            if at(i) == b'%' {
                parts[usize::from(spec.is_some())].push(b'%');
                i += 1;
                continue;
            }
            if spec.is_some() {
                return Err("too many % conversion specifications in suffix".into());
            }
            let (mut left, mut zero, mut flags) = (false, false, 0u8);
            loop {
                match at(i) {
                    b'-' => left = true,
                    b'0' => zero = true,
                    b'\'' => flags |= FLAG_THOUSANDS,
                    b'#' => flags |= FLAG_ALTERNATIVE,
                    _ => break,
                }
                i += 1;
            }
            let (width, next) = digits(format, i);
            i = next;
            let mut precision = None;
            if at(i) == b'.' {
                let (p, next) = digits(format, i + 1);
                precision = Some(p);
                i = next;
            }
            let conv = at(i);
            let compatible = match conv {
                b'd' | b'i' | b'u' => FLAG_THOUSANDS,
                b'o' | b'x' | b'X' => FLAG_ALTERNATIVE,
                0 => return Err("missing conversion specifier in suffix".into()),
                c if (0x20..0x7f).contains(&c) => {
                    return Err(format!(
                        "invalid conversion specifier in suffix: {}",
                        char::from(c)
                    ))
                }
                c => return Err(format!("invalid conversion specifier in suffix: \\{c:03o}")),
            };
            let bad = flags & !compatible;
            if bad != 0 {
                let flag = if bad & FLAG_ALTERNATIVE != 0 {
                    '#'
                } else {
                    '\''
                };
                return Err(format!(
                    "invalid flags in conversion specification: %{flag}{}",
                    char::from(conv)
                ));
            }
            spec = Some(Spec {
                left,
                zero,
                alt: flags & FLAG_ALTERNATIVE != 0,
                width,
                precision,
                conv,
            });
            i += 1;
        }
        let Some(spec) = spec else {
            return Err("missing % conversion specification in suffix".into());
        };
        // GNU は snprintf (nullptr, 0, format, INT_MAX) が失敗する (結果の長さが INT_MAX を
        // 超える) と "memory exhausted" で終わる
        if spec.width > i32::MAX as usize || spec.precision.unwrap_or(0) > i32::MAX as usize {
            return Err("memory exhausted".into());
        }
        let [before, after] = parts;
        let total = (before.len() as u64)
            .saturating_add(after.len() as u64)
            .saturating_add(spec.field_len(i32::MAX as u32));
        if total > i32::MAX as u64 {
            return Err("memory exhausted".into());
        }
        Ok(Suffix {
            before,
            spec,
            after,
        })
    }

    /// 番号 `n` の接尾辞を `out` に追加する (`sprintf (out, format, n)`)。
    pub fn render(&self, n: u32, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.before);
        let s = &self.spec;
        let mut digits = match s.conv {
            b'o' => format!("{n:o}"),
            b'x' => format!("{n:x}"),
            b'X' => format!("{n:X}"),
            _ => n.to_string(),
        }
        .into_bytes();
        if let Some(p) = s.precision {
            if p == 0 && n == 0 {
                digits.clear();
            } else if digits.len() < p {
                let mut padded = vec![b'0'; p - digits.len()];
                padded.extend_from_slice(&digits);
                digits = padded;
            }
        }
        let mut prefix: &[u8] = b"";
        if s.alt {
            match s.conv {
                b'o' if digits.first() != Some(&b'0') => digits.insert(0, b'0'),
                b'x' if n != 0 => prefix = b"0x",
                b'X' if n != 0 => prefix = b"0X",
                _ => {}
            }
        }
        let len = prefix.len() + digits.len();
        let pad = s.width.saturating_sub(len);
        if s.left {
            out.extend_from_slice(prefix);
            out.extend_from_slice(&digits);
            out.resize(out.len() + pad, b' ');
        } else if s.zero && s.precision.is_none() {
            out.extend_from_slice(prefix);
            out.resize(out.len() + pad, b'0');
            out.extend_from_slice(&digits);
        } else {
            out.resize(out.len() + pad, b' ');
            out.extend_from_slice(prefix);
            out.extend_from_slice(&digits);
        }
        out.extend_from_slice(&self.after);
    }
}

/// `s[i..]` の先頭の数字列の値 (飽和する) と、その直後の位置。
fn digits(s: &[u8], mut i: usize) -> (usize, usize) {
    let mut v: usize = 0;
    while let Some(&c @ b'0'..=b'9') = s.get(i) {
        v = v.saturating_mul(10).saturating_add(usize::from(c - b'0'));
        i += 1;
    }
    (v, i)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(format: &str, n: u32) -> String {
        let mut out = Vec::new();
        Suffix::parse(format.as_bytes())
            .unwrap()
            .render(n, &mut out);
        String::from_utf8(out).unwrap()
    }

    fn err(format: &str) -> String {
        Suffix::parse(format.as_bytes()).unwrap_err()
    }

    #[test]
    fn render() {
        assert_eq!(fmt("%d", 7), "7");
        assert_eq!(fmt("%03x", 255), "0ff");
        assert_eq!(fmt("%#o", 0), "0");
        assert_eq!(fmt("%#o", 8), "010");
        assert_eq!(fmt("%#.3o", 1), "001");
        assert_eq!(fmt("%-5d.t", 1), "1    .t");
        assert_eq!(fmt("%5.3d", 1), "  001");
        assert_eq!(fmt("%%%d%%", 1), "%1%");
        assert_eq!(fmt("%.d", 0), "");
        assert_eq!(fmt("%0#x", 1), "0x1");
        assert_eq!(fmt("%#-08X", 1), "0X1     ");
        assert_eq!(fmt("%#08x", 1), "0x000001");
        assert_eq!(fmt("%'u", 1234), "1234");
        let mut out = Vec::new();
        Suffix::digits(3).render(5, &mut out);
        assert_eq!(out, b"005");
    }

    #[test]
    fn errors() {
        assert_eq!(err("ab"), "missing % conversion specification in suffix");
        assert_eq!(err("x%%"), "missing % conversion specification in suffix");
        assert_eq!(
            err("%d%d"),
            "too many % conversion specifications in suffix"
        );
        assert_eq!(err("%"), "missing conversion specifier in suffix");
        assert_eq!(err("%5."), "missing conversion specifier in suffix");
        assert_eq!(err("%s"), "invalid conversion specifier in suffix: s");
        assert_eq!(
            err("%\x01"),
            "invalid conversion specifier in suffix: \\001"
        );
        assert_eq!(err("%#d"), "invalid flags in conversion specification: %#d");
        assert_eq!(err("%'x"), "invalid flags in conversion specification: %'x");
        assert_eq!(
            err("%'#u"),
            "invalid flags in conversion specification: %#u"
        );
        // 結果の長さが INT_MAX を超える書式 (GNU 9.4 で確認した境界)
        assert_eq!(err("%2147483648d"), "memory exhausted");
        assert_eq!(err("x%2147483647d"), "memory exhausted");
        assert_eq!(err("xy%2147483646d"), "memory exhausted");
        assert_eq!(err("%#.2147483646x"), "memory exhausted");
        assert!(Suffix::parse(b"x%2147483646d").is_ok());
        assert!(Suffix::parse(b"%.2147483647d").is_ok());
        assert!(Suffix::parse(b"%#.2147483646o").is_ok());
    }

    #[test]
    fn field_len_matches_render() {
        for f in [
            "%d", "%03x", "%#o", "%#.3o", "%#.0o", "%.d", "%#x", "%#08X", "%-5d", "%5.3o", "%#.1o",
        ] {
            let s = Suffix::parse(f.as_bytes()).unwrap();
            for n in [0, 1, 7, 8, 255, 4096, u32::MAX] {
                let mut out = Vec::new();
                s.render(n, &mut out);
                assert_eq!(s.spec.field_len(n), out.len() as u64, "{f} {n}");
            }
        }
    }
}
