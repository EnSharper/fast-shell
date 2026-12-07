//! データベースの解析と `LS_COLORS` の値の組み立て (GNU coreutils 9.4 の `dc_parse_stream`)。
//!
//! - 各行は C の文字列として扱う (行の中の NUL より後ろは無視する)。
//! - 行頭の空白を飛ばし、空の行と `#` で始まる行は無視する。最初の空白までがキーワード、
//!   続く空白の後から `#` (または行末) の前までの末尾の空白を除いた部分が値になる。
//!   空白は C ロケールの `isspace` (ロケールによらず ASCII だけ)。
//! - キーワードの比較は ASCII の大文字・小文字を区別しない (`c_strcasecmp`)。
//! - `TERM`・`COLORTERM` の行は、それぞれ環境変数 `TERM` (空か未設定なら `none`)・`COLORTERM`
//!   (未設定なら空) をグロブ (`fnmatch`) で照合する。連続する `TERM`・`COLORTERM` の行のどれかが
//!   一致すれば、次の `TERM`・`COLORTERM` の行までの設定を使う。最初の `TERM`・`COLORTERM` の行
//!   より前の設定は常に使う。
//! - 未知のキーワードは、使う区間 (一致した `TERM` の後ろ) にあるときだけエラーにする
//!   (最初の `TERM` の行より前や、一致しなかった区間では黙って無視する。GNU と同じ)。

use fsh_common::fnmatch::fnmatch;

/// GNU の `slack_codes` と、対応する `ls_codes`。
const CODES: [(&[u8], &[u8]); 37] = [
    (b"NORMAL", b"no"),
    (b"NORM", b"no"),
    (b"FILE", b"fi"),
    (b"RESET", b"rs"),
    (b"DIR", b"di"),
    (b"LNK", b"ln"),
    (b"LINK", b"ln"),
    (b"SYMLINK", b"ln"),
    (b"ORPHAN", b"or"),
    (b"MISSING", b"mi"),
    (b"FIFO", b"pi"),
    (b"PIPE", b"pi"),
    (b"SOCK", b"so"),
    (b"BLK", b"bd"),
    (b"BLOCK", b"bd"),
    (b"CHR", b"cd"),
    (b"CHAR", b"cd"),
    (b"DOOR", b"do"),
    (b"EXEC", b"ex"),
    (b"LEFT", b"lc"),
    (b"LEFTCODE", b"lc"),
    (b"RIGHT", b"rc"),
    (b"RIGHTCODE", b"rc"),
    (b"END", b"ec"),
    (b"ENDCODE", b"ec"),
    (b"SUID", b"su"),
    (b"SETUID", b"su"),
    (b"SGID", b"sg"),
    (b"SETGID", b"sg"),
    (b"STICKY", b"st"),
    (b"OTHER_WRITABLE", b"ow"),
    (b"OWR", b"ow"),
    (b"STICKY_OTHER_WRITABLE", b"tw"),
    (b"OWT", b"tw"),
    (b"CAPABILITY", b"ca"),
    (b"MULTIHARDLINK", b"mh"),
    (b"CLRTOEOL", b"cl"),
];

/// `TERM` の照合の状態 (GNU の `ST_*`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// 最初の `TERM`・`COLORTERM` の行より前。
    Global,
    /// 直前の `TERM`・`COLORTERM` の行が一致しなかった (設定を使わない)。
    TermNo,
    /// 一致した `TERM`・`COLORTERM` の行の直後 (続く `TERM` の行は照合しない)。
    TermSure,
    /// 一致した区間の中 (次の `TERM`・`COLORTERM` の行で照合し直す)。
    TermYes,
}

/// 照合の環境。
#[derive(Debug)]
pub struct Env<'a> {
    /// `TERM` の値 (空か未設定なら `none`)。
    pub term: &'a [u8],
    /// `COLORTERM` の値 (未設定なら空)。
    pub colorterm: &'a [u8],
    /// ロケールが UTF-8 か (`fnmatch` の照合の単位)。
    pub utf8: bool,
    /// `POSIXLY_CORRECT` が設定されているか (`fnmatch` の `[^...]`)。
    pub posix: bool,
    /// `--print-ls-colors` (シェルの引用をせず、色を付けた一覧にする)。
    pub print_ls_colors: bool,
}

/// データベースの解析器。行を 1 つずつ渡し、組み立てた値を [`Parser::output`] で取り出す。
#[derive(Debug)]
pub struct Parser<'a> {
    env: Env<'a>,
    /// エラーメッセージに表示する名前 (クォート済み)。
    name: &'a str,
    state: State,
    line_number: u64,
    out: Vec<u8>,
    ok: bool,
}

impl<'a> Parser<'a> {
    /// `name` はエラーメッセージに表示する名前 (クォート済み。組み込みのデータベースなら `<internal>`)。
    pub fn new(env: Env<'a>, name: &'a str) -> Self {
        Parser {
            env,
            name,
            state: State::Global,
            line_number: 0,
            out: Vec::new(),
            ok: true,
        }
    }

    /// エラーが無かったか。
    pub fn ok(&self) -> bool {
        self.ok
    }

    /// エラーを記録する (読み込みエラー等)。
    pub fn fail(&mut self) {
        self.ok = false;
    }

    /// 組み立てた `LS_COLORS` の値 (`--print-ls-colors` なら一覧)。
    pub fn output(self) -> Vec<u8> {
        self.out
    }

    /// 1 行 (改行を除く) を処理する。エラーは標準エラーに表示する。
    pub fn line(&mut self, line: &[u8]) {
        self.line_number += 1;
        // C の文字列として扱うため、NUL より後ろは見ない
        let line = match memchr::memchr(0, line) {
            Some(n) => &line[..n],
            None => line,
        };
        let Some((keyword, arg)) = parse_line(line) else {
            return;
        };
        let Some(arg) = arg else {
            self.error(b"invalid line;  missing second token");
            return;
        };

        let mut unrecognized = false;
        if keyword.eq_ignore_ascii_case(b"TERM") {
            if self.state != State::TermSure {
                self.state = self.term_state(arg, self.env.term);
            }
        } else if keyword.eq_ignore_ascii_case(b"COLORTERM") {
            if self.state != State::TermSure {
                self.state = self.term_state(arg, self.env.colorterm);
            }
        } else {
            if self.state == State::TermSure {
                // 続く `TERM`・`COLORTERM` の行で照合し直す
                self.state = State::TermYes;
            }
            if self.state == State::TermNo {
                unrecognized = true;
            } else if keyword[0] == b'.' {
                self.append_entry(Some(b'*'), keyword, arg);
            } else if keyword[0] == b'*' {
                self.append_entry(None, keyword, arg);
            } else if keyword.eq_ignore_ascii_case(b"OPTIONS")
                || keyword.eq_ignore_ascii_case(b"COLOR")
                || keyword.eq_ignore_ascii_case(b"EIGHTBIT")
            {
                // 古い形式のキーワードは無視する
            } else if let Some(&(_, code)) = CODES
                .iter()
                .find(|(name, _)| keyword.eq_ignore_ascii_case(name))
            {
                self.append_entry(None, code, arg);
            } else {
                unrecognized = true;
            }
        }

        if unrecognized && matches!(self.state, State::TermSure | State::TermYes) {
            let mut msg = b"unrecognized keyword ".to_vec();
            msg.extend_from_slice(keyword);
            self.error(&msg);
        }
    }

    fn term_state(&self, pattern: &[u8], value: &[u8]) -> State {
        if fnmatch(pattern, value, 0, self.env.utf8, self.env.posix) {
            State::TermSure
        } else {
            State::TermNo
        }
    }

    /// `NAME:LINE: MSG` を表示してエラーを記録する。
    fn error(&mut self, msg: &[u8]) {
        let mut line = format!("{}:{}: ", self.name, self.line_number).into_bytes();
        line.extend_from_slice(msg);
        fsh_common::report_error_bytes(crate::PROG, &line);
        self.ok = false;
    }

    /// GNU の `append_entry`。
    fn append_entry(&mut self, prefix: Option<u8>, item: &[u8], arg: &[u8]) {
        if self.env.print_ls_colors {
            self.out.extend_from_slice(b"\x1b[");
            self.out.extend_from_slice(arg);
            self.out.push(b'm');
            self.out.extend(prefix);
            self.out.extend_from_slice(item);
            self.out.push(b'\t');
            self.out.extend_from_slice(arg);
            self.out.extend_from_slice(b"\x1b[0m\n");
        } else {
            self.out.extend(prefix);
            append_quoted(&mut self.out, item);
            self.out.push(b'=');
            append_quoted(&mut self.out, arg);
            self.out.push(b':');
        }
    }
}

/// GNU の `append_quoted` (シェルの単一引用符の中に置く形にする)。
///
/// `'` は `'\''` にし、`:`・`=` は (直前が `\`・`^` によるエスケープ中でなければ) `\` を前に付ける。
fn append_quoted(out: &mut Vec<u8>, s: &[u8]) {
    // 特別な文字を含まなければそのまま写す
    if !s
        .iter()
        .any(|&c| matches!(c, b'\'' | b'\\' | b'^' | b':' | b'='))
    {
        out.extend_from_slice(s);
        return;
    }
    let mut need_backslash = true;
    for &c in s {
        match c {
            b'\'' => {
                out.extend_from_slice(b"'\\'");
                need_backslash = true;
            }
            b'\\' | b'^' => need_backslash = !need_backslash,
            b':' | b'=' => {
                if need_backslash {
                    out.push(b'\\');
                }
                need_backslash = true;
            }
            _ => need_backslash = true,
        }
        out.push(c);
    }
}

/// C ロケールの `isspace`。
fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r')
}

/// GNU の `parse_line`。空の行・コメントなら `None`、値が無ければ `Some((keyword, None))`。
/// キーワードは空でない。
fn parse_line(line: &[u8]) -> Option<(&[u8], Option<&[u8]>)> {
    let start = line.iter().position(|&c| !is_space(c))?;
    if line[start] == b'#' {
        return None;
    }
    let rest = &line[start..];
    let kw_len = rest.iter().position(|&c| is_space(c)).unwrap_or(rest.len());
    let keyword = &rest[..kw_len];
    // キーワードの直後の空白 1 つと、続く空白を飛ばす
    let rest = &rest[kw_len..];
    let Some(arg_start) = rest.iter().position(|&c| !is_space(c)) else {
        return Some((keyword, None));
    };
    let rest = &rest[arg_start..];
    if rest[0] == b'#' {
        return Some((keyword, None));
    }
    let end = memchr::memchr(b'#', rest).unwrap_or(rest.len());
    // 値の先頭は空白でないので、末尾の空白を除いても空にならない
    let end = rest[..end]
        .iter()
        .rposition(|&c| !is_space(c))
        .map_or(0, |i| i + 1);
    Some((keyword, Some(&rest[..end])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines() {
        assert_eq!(parse_line(b""), None);
        assert_eq!(parse_line(b"  \t"), None);
        assert_eq!(parse_line(b"  # x"), None);
        assert_eq!(parse_line(b"DIR"), Some((&b"DIR"[..], None)));
        assert_eq!(parse_line(b"DIR  # x"), Some((&b"DIR"[..], None)));
        assert_eq!(
            parse_line(b" DIR 01;34 "),
            Some((&b"DIR"[..], Some(&b"01;34"[..])))
        );
        assert_eq!(
            parse_line(b"DIR\t01 34 # c"),
            Some((&b"DIR"[..], Some(&b"01 34"[..])))
        );
        assert_eq!(parse_line(b"D#R 1#"), Some((&b"D#R"[..], Some(&b"1"[..]))));
        assert_eq!(parse_line(b"x \r"), Some((&b"x"[..], None)));
    }

    #[test]
    fn quoting() {
        let q = |s: &[u8]| {
            let mut out = Vec::new();
            append_quoted(&mut out, s);
            out
        };
        assert_eq!(q(b"01;34"), b"01;34");
        assert_eq!(q(b"a'b"), b"a'\\''b");
        assert_eq!(q(b"a:b=c"), b"a\\:b\\=c");
        assert_eq!(q(b"a\\:b"), b"a\\:b");
        assert_eq!(q(b"a\\\\:b"), b"a\\\\\\:b");
        assert_eq!(q(b"^="), b"^=");
    }
}
