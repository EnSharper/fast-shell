//! コマンドライン引数の解析 (GNU join の `main` の解析ループと同じ規則)。
//!
//! GNU join は `getopt_long` を `"-a:e:i1:2:j:o:t:v:z"` (先頭の `-` でオペランドを
//! 出現順に返す `RETURN_IN_ORDER`) で呼ぶ。このため `POSIXLY_CORRECT` でも
//! オペランドの後ろのオプションを解釈する。
//!
//! 旧形式 (POSIX 1003.2 以前) の書き方も受け付ける。
//!
//! - `-j1 N` / `-j2 N`: 要素がちょうど `-j1` / `-j2` なら、次の引数は `-1 N` / `-2 N` の
//!   値かもしれない。オペランドが 3 つ以上になった時点で値とみなす。値が無ければ
//!   `-j 1` / `-j 2` として扱う。
//! - `-o 1.1 2.1 FILE1 FILE2`: `-o` の後ろのオペランドは、3 つ以上になった時点で
//!   フィールドの指定とみなす。
//!
//! `--` より後ろはすべてファイル名。

use std::cell::RefCell;
use std::ffi::OsString;
use std::rc::Rc;

pub use fsh_common::getopt::UsageError;
use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt};
use fsh_common::osstr;
use fsh_common::quote::{locale_quote_bytes, shell_quote, Style};
use fsh_common::xstrtol::{self, Status};

/// 順序の検査 (`--check-order` / `--nocheck-order`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckOrder {
    /// 対にならない行があった場合だけ検査し、警告にとどめる (既定)。
    Default,
    /// 常に検査し、順序の誤りは致命的なエラーにする。
    Enabled,
    /// 検査しない。
    Disabled,
}

/// `-o` の 1 項目。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutField {
    /// 0 なら結合フィールド、1・2 ならそのファイル。
    pub file: u8,
    /// 0 から数えたフィールド番号 (`file` が 0 なら 0)。
    pub field: usize,
}

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    /// 対にならない行を出力するか (`-a` / `-v`)。添字はファイル (0 が FILE1)。
    pub print_unpairables: [bool; 2],
    /// 対になる行を出力するか (`-v` で偽)。
    pub print_pairables: bool,
    /// 空のフィールドの代わりに出力する文字列 (`-e`)。
    pub empty_filler: Option<Vec<u8>>,
    /// 大文字・小文字を区別しない (`-i`)。
    pub ignore_case: bool,
    /// 0 から数えた結合フィールド (`-1` / `-2` / `-j`)。
    pub join_field: [usize; 2],
    /// 出力の形式 (`-o`)。空なら既定の形式。
    pub outlist: Vec<OutField>,
    /// `-o auto`。
    pub autoformat: bool,
    /// フィールドの区切り (`-t`)。`None` なら空白の並び。`-t ''` は改行 (行全体が 1 フィールド)。
    pub tab: Option<u8>,
    /// 行の区切り (`-z` なら NUL)。
    pub eol: u8,
    pub check_order: CheckOrder,
    /// 先頭行を見出しとして扱う (`--header`)。
    pub header: bool,
    /// 入力ファイル (`-` は標準入力)。
    pub files: [OsString; 2],
    /// 最後に行った数値の解析の後の GNU の `errno`。`Some(true)` なら `ERANGE`
    /// (フィールド番号があふれた)、`Some(false)` なら 0、`None` なら数値を解析していない
    /// (ロケールの設定で残った値のまま)。`both files cannot be standard input` に付く。
    pub parse_errno_range: Option<bool>,
}

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Run(Options),
    Help,
    Version,
}

/// 引数のエラー。
#[derive(Debug, PartialEq, Eq)]
pub enum ArgError {
    /// 使い方の誤り (`Try 'join --help' ...` を続けて表示する)。
    Usage(UsageError),
    /// 値の誤り (`join: MSG` だけを表示する)。任意のバイト列を含む。
    Fatal(Vec<u8>),
}

impl From<UsageError> for ArgError {
    fn from(e: UsageError) -> Self {
        ArgError::Usage(e)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Also,
    Only,
    Empty,
    IgnoreCase,
    Field1,
    Field2,
    JoinField,
    Format,
    Tab,
    ZeroTerminated,
    CheckOrder,
    NocheckOrder,
    Header,
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

const SHORT_OPTS: [ShortOpt<Opt>; 10] = [
    short(b'a', HasArg::Required, Opt::Also),
    short(b'e', HasArg::Required, Opt::Empty),
    short(b'i', HasArg::No, Opt::IgnoreCase),
    short(b'1', HasArg::Required, Opt::Field1),
    short(b'2', HasArg::Required, Opt::Field2),
    short(b'j', HasArg::Required, Opt::JoinField),
    short(b'o', HasArg::Required, Opt::Format),
    short(b't', HasArg::Required, Opt::Tab),
    short(b'v', HasArg::Required, Opt::Only),
    short(b'z', HasArg::No, Opt::ZeroTerminated),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 7] = [
    long("ignore-case", HasArg::No, Opt::IgnoreCase),
    long("check-order", HasArg::No, Opt::CheckOrder),
    long("nocheck-order", HasArg::No, Opt::NocheckOrder),
    long("zero-terminated", HasArg::No, Opt::ZeroTerminated),
    long("header", HasArg::No, Opt::Header),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// GNU の `PTRDIFF_MAX` (フィールド番号の上限)。
const FIELD_MAX: usize = isize::MAX as usize;

/// オペランドが何であり得るか (GNU の `enum operand_status`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OperandStatus {
    /// ファイル名でしかあり得ない。
    MustBeOperand,
    /// 直前の `-j1` の値かもしれない。
    MightBeJ1Arg,
    /// 直前の `-j2` の値かもしれない。
    MightBeJ2Arg,
    /// 直前の `-o` の値かもしれない。
    MightBeOArg,
}

/// gnulib の `xstrtoimax (s, NULL, 10, &val, "")` の結果。
#[derive(Debug, PartialEq, Eq)]
enum Signed {
    Ok(i128),
    Overflow,
    Invalid,
}

/// 符号付きの 10 進数 (接尾辞なし) を `intmax_t` の範囲で解析する。
///
/// 先頭の空白 (`isspace`) と符号を許す。負の数があふれた場合も
/// `LONGINT_OVERFLOW` になる (GNU はこれを `PTRDIFF_MAX` として扱う)。
fn xstrtoimax(s: &[u8]) -> Signed {
    let mut i = 0;
    while i < s.len() && matches!(s[i], b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r') {
        i += 1;
    }
    let negative = match s.get(i) {
        Some(b'-') => {
            i += 1;
            true
        }
        Some(b'+') => {
            i += 1;
            false
        }
        _ => false,
    };
    let digits_start = i;
    let mut value: i128 = 0;
    let mut overflow = false;
    while let Some(&c) = s.get(i) {
        if !c.is_ascii_digit() {
            break;
        }
        if !overflow {
            value = value * 10 + i128::from(c - b'0');
            if value > i128::from(i64::MAX) + 1 {
                overflow = true;
            }
        }
        i += 1;
    }
    if i == digits_start {
        return Signed::Invalid;
    }
    if negative {
        value = -value;
    }
    if !overflow && !(i128::from(i64::MIN)..=i128::from(i64::MAX)).contains(&value) {
        overflow = true;
    }
    match (overflow, i == s.len()) {
        (true, true) => Signed::Overflow,
        // 不正な接尾辞 (あふれを伴っても) は不正
        (_, false) => Signed::Invalid,
        (false, true) => Signed::Ok(value),
    }
}

/// 1 から数えたフィールド番号を 0 から数えた値にする (GNU の `string_to_join_field`)。
///
/// `errno` には GNU のこの呼び出しの後の `errno` (あふれた (`ERANGE`) なら真) を記録する。
fn string_to_join_field(s: &[u8], utf8: bool, errno: &mut Option<bool>) -> Result<usize, ArgError> {
    let parsed = xstrtoimax(s);
    *errno = Some(parsed == Signed::Overflow);
    let val = match parsed {
        Signed::Overflow => FIELD_MAX,
        Signed::Ok(v) if v > 0 => usize::try_from(v).map_or(FIELD_MAX, |v| v.min(FIELD_MAX)),
        _ => {
            let mut m = b"invalid field number: ".to_vec();
            m.extend_from_slice(locale_quote_bytes(s, utf8).as_bytes());
            return Err(ArgError::Fatal(m));
        }
    };
    Ok(val - 1)
}

fn fatal_quoted(msg: &str, arg: &[u8], utf8: bool) -> ArgError {
    let mut m = msg.as_bytes().to_vec();
    m.extend_from_slice(locale_quote_bytes(arg, utf8).as_bytes());
    ArgError::Fatal(m)
}

/// `-o` の 1 項目を解釈する (GNU の `decode_field_spec`)。
fn decode_field_spec(s: &[u8], utf8: bool, errno: &mut Option<bool>) -> Result<OutField, ArgError> {
    match s.first() {
        Some(b'0') => {
            if s.len() > 1 {
                return Err(fatal_quoted("invalid field specifier: ", s, utf8));
            }
            Ok(OutField { file: 0, field: 0 })
        }
        Some(&c @ (b'1' | b'2')) => {
            if s.get(1) != Some(&b'.') {
                return Err(fatal_quoted("invalid field specifier: ", s, utf8));
            }
            Ok(OutField {
                file: c - b'0',
                field: string_to_join_field(&s[2..], utf8, errno)?,
            })
        }
        _ => Err(fatal_quoted("invalid file number in field spec: ", s, utf8)),
    }
}

/// `,`・空白・タブで区切った `-o` の項目を追加する (GNU の `add_field_list`)。
fn add_field_list(
    list: &mut Vec<OutField>,
    s: &[u8],
    utf8: bool,
    errno: &mut Option<bool>,
) -> Result<(), ArgError> {
    for item in s.split(|&c| matches!(c, b',' | b' ' | b'\t')) {
        list.push(decode_field_spec(item, utf8, errno)?);
    }
    Ok(())
}

/// 結合フィールドを設定する。設定済みの値と異なればエラー (GNU の `set_join_field`)。
fn set_join_field(var: &mut Option<usize>, val: usize) -> Result<(), ArgError> {
    if let Some(old) = *var {
        if old != val {
            return Err(ArgError::Fatal(
                format!("incompatible join fields {old}, {val}").into_bytes(),
            ));
        }
    }
    *var = Some(val);
    Ok(())
}

/// 解析中の状態。
struct State {
    utf8: bool,
    join_field: [Option<usize>; 2],
    outlist: Vec<OutField>,
    /// オペランド (最大 2 つ) とその状態。
    names: Vec<(OsString, OperandStatus)>,
    /// 値を取らなかったかもしれない `-j1` / `-j2` の数。
    joption_count: [usize; 2],
    /// 最後の数値の解析の後の errno (`None` なら解析していない)。
    errno: Option<bool>,
}

impl State {
    /// オペランドを追加する (GNU の `add_file_name`)。3 つ目なら、それまでの
    /// オペランドのどちらかを直前のオプションの値として解釈する。
    fn add_file_name(
        &mut self,
        name: OsString,
        prev_status: OperandStatus,
        optc_status: &mut OperandStatus,
    ) -> Result<(), ArgError> {
        if self.names.len() == 2 {
            let op0 = usize::from(self.names[0].1 == OperandStatus::MustBeOperand);
            let (arg, status) = self.names.remove(op0);
            let arg = osstr::to_bytes(&arg);
            match status {
                OperandStatus::MustBeOperand => {
                    return Err(UsageError(format!(
                        "extra operand {}",
                        shell_quote(&osstr::to_bytes(&name), Style::Always, self.utf8)
                    ))
                    .into());
                }
                OperandStatus::MightBeJ1Arg => {
                    self.joption_count[0] -= 1;
                    let v = string_to_join_field(&arg, self.utf8, &mut self.errno)?;
                    set_join_field(&mut self.join_field[0], v)?;
                }
                OperandStatus::MightBeJ2Arg => {
                    self.joption_count[1] -= 1;
                    let v = string_to_join_field(&arg, self.utf8, &mut self.errno)?;
                    set_join_field(&mut self.join_field[1], v)?;
                }
                OperandStatus::MightBeOArg => {
                    add_field_list(&mut self.outlist, &arg, self.utf8, &mut self.errno)?
                }
            }
        }
        self.names.push((name, prev_status));
        if prev_status == OperandStatus::MightBeOArg {
            *optc_status = OperandStatus::MightBeOArg;
        }
        Ok(())
    }
}

/// 引数 (プログラム名を除く) を解析する。`utf8` はエラーメッセージの引用符の選択に使う。
pub fn parse<I>(args: I, utf8: bool) -> Result<Command, ArgError>
where
    I: IntoIterator<Item = OsString>,
{
    let args: Vec<OsString> = args.into_iter().collect();
    let last_arg = args.last().cloned();

    let mut st = State {
        utf8,
        join_field: [None, None],
        outlist: Vec::new(),
        names: Vec::with_capacity(3),
        joption_count: [0, 0],
        errno: None,
    };
    let mut print_unpairables = [false, false];
    let mut print_pairables = true;
    let mut empty_filler: Option<Vec<u8>> = None;
    let mut ignore_case = false;
    let mut autoformat = false;
    let mut tab: Option<u8> = None;
    let mut eol = b'\n';
    let mut check_order = CheckOrder::Default;
    let mut header = false;

    // `-j1` を判別するため、解析器が最後に取り出した要素を覚えておく
    let last_elem: Rc<RefCell<OsString>> = Rc::default();
    let tracked = {
        let last_elem = Rc::clone(&last_elem);
        args.into_iter()
            .inspect(move |a| a.clone_into(&mut last_elem.borrow_mut()))
    };
    let mut parser = Parser::new(tracked, &SHORT_OPTS, &LONG_OPTS, false);
    let mut prev_status = OperandStatus::MustBeOperand;
    while let Some(arg) = parser.next() {
        let mut optc_status = OperandStatus::MustBeOperand;
        let (opt, value) = match arg? {
            Arg::Operand(name) => {
                // `--` より後ろのオペランドは常にファイル名
                let prev = if parser.after_double_dash() {
                    OperandStatus::MustBeOperand
                } else {
                    prev_status
                };
                st.add_file_name(name, prev, &mut optc_status)?;
                if !parser.after_double_dash() {
                    prev_status = optc_status;
                }
                continue;
            }
            Arg::Opt(opt, value) => (opt, value),
        };
        let value = value.map(|v| osstr::to_bytes(&v).into_owned());
        let value = value.as_deref().unwrap_or(b"");
        match opt {
            Opt::Also | Opt::Only => {
                if opt == Opt::Only {
                    print_pairables = false;
                }
                let parsed = xstrtol::xstrtoumax(value, Some(""));
                // 成功した解析は errno を 0 にする (失敗ならここで終了する)
                st.errno = Some(false);
                match (parsed.status, parsed.value) {
                    (Status::Ok, 1) => print_unpairables[0] = true,
                    (Status::Ok, 2) => print_unpairables[1] = true,
                    _ => return Err(fatal_quoted("invalid field number: ", value, utf8)),
                }
            }
            Opt::Empty => {
                if empty_filler.as_deref().is_some_and(|e| e != value) {
                    return Err(ArgError::Fatal(
                        b"conflicting empty-field replacement strings".to_vec(),
                    ));
                }
                empty_filler = Some(value.to_vec());
            }
            Opt::IgnoreCase => ignore_case = true,
            Opt::Field1 => {
                let v = string_to_join_field(value, utf8, &mut st.errno)?;
                set_join_field(&mut st.join_field[0], v)?;
            }
            Opt::Field2 => {
                let v = string_to_join_field(value, utf8, &mut st.errno)?;
                set_join_field(&mut st.join_field[1], v)?;
            }
            Opt::JoinField => {
                let elem = osstr::to_bytes(&last_elem.borrow()).into_owned();
                if matches!(value, b"1" | b"2") && elem.len() == 3 && elem[..2] == *b"-j" {
                    // 要素がちょうど `-j1` / `-j2` (旧形式の `-j1 FIELD` かもしれない)
                    let is_j2 = value == b"2";
                    st.joption_count[usize::from(is_j2)] += 1;
                    optc_status = if is_j2 {
                        OperandStatus::MightBeJ2Arg
                    } else {
                        OperandStatus::MightBeJ1Arg
                    };
                } else {
                    let v = string_to_join_field(value, utf8, &mut st.errno)?;
                    set_join_field(&mut st.join_field[0], v)?;
                    set_join_field(&mut st.join_field[1], v)?;
                }
            }
            Opt::Format => {
                if value == b"auto" {
                    autoformat = true;
                } else {
                    add_field_list(&mut st.outlist, value, utf8, &mut st.errno)?;
                    optc_status = OperandStatus::MightBeOArg;
                }
            }
            Opt::Tab => {
                let newtab = match value {
                    [] => b'\n',
                    [c] => *c,
                    b"\\0" => 0,
                    _ => return Err(fatal_quoted("multi-character tab ", value, utf8)),
                };
                if tab.is_some_and(|t| t != newtab) {
                    return Err(ArgError::Fatal(b"incompatible tabs".to_vec()));
                }
                tab = Some(newtab);
            }
            Opt::ZeroTerminated => eol = 0,
            Opt::NocheckOrder => check_order = CheckOrder::Disabled,
            Opt::CheckOrder => check_order = CheckOrder::Enabled,
            Opt::Header => header = true,
            Opt::Help => return Ok(Command::Help),
            Opt::Version => return Ok(Command::Version),
        }
        prev_status = optc_status;
    }
    drop(parser);

    if st.names.len() != 2 {
        let msg = match (st.names.len(), last_arg) {
            (1, Some(last)) => format!(
                "missing operand after {}",
                locale_quote_bytes(&osstr::to_bytes(&last), utf8)
            ),
            _ => "missing operand".to_owned(),
        };
        return Err(UsageError(msg).into());
    }

    // 値を取らなかった `-j1` / `-j2` は `-j 1` / `-j 2`
    for i in 0..2 {
        if st.joption_count[i] != 0 {
            set_join_field(&mut st.join_field[0], i)?;
            set_join_field(&mut st.join_field[1], i)?;
        }
    }

    let mut names = st.names.into_iter().map(|(n, _)| n);
    let files = [
        names.next().unwrap_or_default(),
        names.next().unwrap_or_default(),
    ];
    Ok(Command::Run(Options {
        print_unpairables,
        print_pairables,
        empty_filler,
        ignore_case,
        join_field: [st.join_field[0].unwrap_or(0), st.join_field[1].unwrap_or(0)],
        outlist: st.outlist,
        autoformat,
        tab,
        eol,
        check_order,
        header,
        files,
        parse_errno_range: st.errno,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, ArgError> {
        parse(args.iter().map(OsString::from), false)
    }

    fn opts(args: &[&str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn usage_err(args: &[&str]) -> String {
        match run(args) {
            Err(ArgError::Usage(UsageError(msg))) => msg,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn fatal_err(args: &[&str]) -> String {
        match run(args) {
            Err(ArgError::Fatal(msg)) => String::from_utf8(msg).unwrap(),
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn of(file: u8, field: usize) -> OutField {
        OutField { file, field }
    }

    #[test]
    fn defaults() {
        let o = opts(&["a", "b"]);
        assert_eq!(o.files, [OsString::from("a"), OsString::from("b")]);
        assert_eq!(o.join_field, [0, 0]);
        assert_eq!(o.tab, None);
        assert_eq!(o.eol, b'\n');
        assert!(o.print_pairables && o.print_unpairables == [false, false]);
        assert_eq!(o.check_order, CheckOrder::Default);
    }

    #[test]
    fn operands_count() {
        assert_eq!(usage_err(&[]), "missing operand");
        assert_eq!(usage_err(&["-i", "a"]), "missing operand after 'a'");
        assert_eq!(usage_err(&["a", "-i"]), "missing operand after '-i'");
        assert_eq!(usage_err(&["a", "b", "c d"]), "extra operand 'c d'");
        // `--` の後ろもファイル名
        assert_eq!(opts(&["--", "-a", "-b"]).files[0], "-a");
    }

    #[test]
    fn join_fields() {
        assert_eq!(opts(&["-1", "2", "-2", "3", "a", "b"]).join_field, [1, 2]);
        assert_eq!(opts(&["-j", "3", "a", "b"]).join_field, [2, 2]);
        assert_eq!(opts(&["-j3", "a", "b"]).join_field, [2, 2]);
        assert_eq!(
            fatal_err(&["-1", "1", "-1", "2", "a", "b"]),
            "incompatible join fields 0, 1"
        );
        assert_eq!(fatal_err(&["-1", "0"]), "invalid field number: '0'");
        assert_eq!(fatal_err(&["-2", "x"]), "invalid field number: 'x'");
        assert_eq!(fatal_err(&["-j", "-1"]), "invalid field number: '-1'");
        assert_eq!(fatal_err(&["-1", "1k"]), "invalid field number: '1k'");
        assert_eq!(opts(&["-1", " +2", "a", "b"]).join_field, [1, 0]);
        // あふれは (負の数でも) PTRDIFF_MAX
        let big = opts(&["-1", "99999999999999999999", "a", "b"]).join_field[0];
        assert_eq!(big, FIELD_MAX - 1);
        let neg = opts(&["-1", "-99999999999999999999", "a", "b"]).join_field[0];
        assert_eq!(neg, FIELD_MAX - 1);
    }

    #[test]
    fn errno_after_number_parsing() {
        let errno = |args: &[&str]| opts(args).parse_errno_range;
        assert_eq!(errno(&["a", "b"]), None);
        assert_eq!(errno(&["-1", "99999999999999999999", "a", "b"]), Some(true));
        assert_eq!(
            errno(&["-o", "1.99999999999999999999", "a", "b"]),
            Some(true)
        );
        assert_eq!(
            errno(&["-j1", "99999999999999999999", "a", "b"]),
            Some(true)
        );
        // 後の解析が成功すると 0 に戻る
        assert_eq!(
            errno(&["-1", "99999999999999999999", "-2", "3", "a", "b"]),
            Some(false)
        );
        assert_eq!(
            errno(&["-1", "99999999999999999999", "-a", "1", "a", "b"]),
            Some(false)
        );
        assert_eq!(
            errno(&["-1", "99999999999999999999", "-t", "x", "a", "b"]),
            Some(true)
        );
        // 値を取らなかった `-j1` は解析しない
        assert_eq!(errno(&["-j1", "a", "b"]), None);
    }

    #[test]
    fn obsolete_j1_j2() {
        // `-j1 N` は `-1 N`
        assert_eq!(opts(&["-j1", "3", "a", "b"]).join_field, [2, 0]);
        assert_eq!(opts(&["-j2", "3", "a", "b"]).join_field, [0, 2]);
        // 値が無ければ `-j 1` / `-j 2`
        assert_eq!(opts(&["-j1", "a", "b"]).join_field, [0, 0]);
        assert_eq!(opts(&["-j2", "a", "b"]).join_field, [1, 1]);
        // 分けて書いた `-j 1` は通常の形式
        assert_eq!(opts(&["-j", "1", "a", "b"]).join_field, [0, 0]);
        assert_eq!(
            fatal_err(&["-j1", "x", "a", "b"]),
            "invalid field number: 'x'"
        );
    }

    #[test]
    fn output_format() {
        let o = opts(&["-o", "0,1.2 2.3\t1.1", "a", "b"]);
        assert_eq!(o.outlist, [of(0, 0), of(1, 1), of(2, 2), of(1, 0)]);
        assert!(opts(&["-o", "auto", "a", "b"]).autoformat);
        // `-o` の後ろの余分なオペランドはフィールドの指定
        let o = opts(&["-o", "1.1", "2.1", "a", "b"]);
        assert_eq!(o.outlist, [of(1, 0), of(2, 0)]);
        assert_eq!(o.files, [OsString::from("a"), OsString::from("b")]);
        assert_eq!(
            fatal_err(&["-o", "1.1,"]),
            "invalid file number in field spec: ''"
        );
        assert_eq!(fatal_err(&["-o", "0.1"]), "invalid field specifier: '0.1'");
        assert_eq!(fatal_err(&["-o", "1x"]), "invalid field specifier: '1x'");
        assert_eq!(fatal_err(&["-o", "1."]), "invalid field number: ''");
        assert_eq!(
            fatal_err(&["-o", "3.1"]),
            "invalid file number in field spec: '3.1'"
        );
    }

    #[test]
    fn tabs_and_fillers() {
        assert_eq!(opts(&["-t", ",", "a", "b"]).tab, Some(b','));
        assert_eq!(opts(&["-t", "", "a", "b"]).tab, Some(b'\n'));
        assert_eq!(opts(&["-t", "\\0", "a", "b"]).tab, Some(0));
        assert_eq!(fatal_err(&["-t", "ab"]), "multi-character tab 'ab'");
        assert_eq!(fatal_err(&["-t", ",", "-t", ";"]), "incompatible tabs");
        assert_eq!(opts(&["-t", ",", "-t", ",", "a", "b"]).tab, Some(b','));
        assert_eq!(
            fatal_err(&["-e", "x", "-e", "y"]),
            "conflicting empty-field replacement strings"
        );
        assert_eq!(
            opts(&["-e", "x", "-e", "x", "a", "b"]).empty_filler,
            Some(b"x".to_vec())
        );
    }

    #[test]
    fn unpairables() {
        let o = opts(&["-a1", "-a", "2", "a", "b"]);
        assert!(o.print_pairables && o.print_unpairables == [true, true]);
        let o = opts(&["-v", "2", "a", "b"]);
        assert!(!o.print_pairables && o.print_unpairables == [false, true]);
        assert_eq!(fatal_err(&["-a", "3"]), "invalid field number: '3'");
        assert_eq!(fatal_err(&["-v", "-1"]), "invalid field number: '-1'");
    }

    #[test]
    fn long_options_and_errors() {
        let o = opts(&["--header", "--check", "-z", "--ig", "a", "b"]);
        assert!(o.header && o.ignore_case);
        assert_eq!((o.check_order, o.eol), (CheckOrder::Enabled, 0));
        assert_eq!(
            opts(&["--nocheck-order", "a", "b"]).check_order,
            CheckOrder::Disabled
        );
        assert_eq!(run(&["--help", "--bogus"]), Ok(Command::Help));
        assert_eq!(usage_err(&["--bogus"]), "unrecognized option '--bogus'");
        assert_eq!(usage_err(&["-a"]), "option requires an argument -- 'a'");
        assert_eq!(usage_err(&["-x"]), "invalid option -- 'x'");
    }
}
