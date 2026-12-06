//! コマンドライン引数の解析 (GNU sort の `main` の解析ループと同じ規則)。
//!
//! GNU sort は `getopt_long` を `"-bcCdfghik:mMno:rRsS:t:T:uVy:z"` (先頭の `-` で
//! オペランドを出現順に返す) で呼び、次の特別な扱いをする。
//!
//! - `+POS1 [-POS2]`: 旧形式のキー。`_POSIX2_VERSION` が 200112 以上 200809 未満なら、
//!   直後に `-POS2` が続く場合 (かつ `POSIXLY_CORRECT` でない場合) だけキーとして扱う。
//!   キーとして読めなければファイル名。`--` より後ろは常にファイル名。
//! - `POSIXLY_CORRECT` のときは、最初のファイル名より後ろの引数をすべてファイル名として
//!   扱う。ただし旧形式を受け付ける場合は、`-c` が無ければ `-o FILE` / `-oFILE` を解釈する。
//! - `-y [N]`: Solaris との互換のため受け付けて無視する。別の引数として与えた値が
//!   数字だけでなければ、その値は通常の引数として読み直す。

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::rc::Rc;

use fsh_common::argmatch::xargmatch;
use fsh_common::getopt::{Arg, HasArg, LongOpt, OptionName, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;
use fsh_common::xstrtol::{self, Status};

use crate::key::{BlankType, Key};

/// 解析済みのオプション (オプションの解析ループを終えた時点の状態)。
#[derive(Debug)]
pub struct Options {
    /// `-k` / `+POS` のキー (指定順)。
    pub keys: Vec<Key>,
    /// 全体の並べ替えの指定 (GNU の `gkey`)。
    pub gkey: Key,
    pub tab: Option<u8>,
    /// `-c` (`b'c'`) / `-C` (`b'C'`)。
    pub checkonly: Option<u8>,
    pub merge: bool,
    pub unique: bool,
    pub stable: bool,
    pub debug: bool,
    pub outfile: Option<OsString>,
    pub random_source: Option<OsString>,
    pub compress_program: Option<OsString>,
    pub files0_from: Option<OsString>,
    pub files: Vec<OsString>,
    /// `-S` の値 (バイト)。指定が無ければ 0。
    pub sort_size: u64,
    pub temp_dirs: Vec<OsString>,
    /// `--parallel` の値。指定が無ければ 0。
    pub nthreads: u64,
    /// `--batch-size` の値。
    pub nmerge: u32,
    /// 行の区切り (`-z` なら NUL)。
    pub eol: u8,
}

/// 引数解析の結果。
#[derive(Debug)]
pub enum Command {
    Run(Box<Options>),
    Help,
    Version,
}

/// 引数のエラー。
#[derive(Debug)]
pub enum ArgError {
    /// 使い方の誤り (`Try 'sort --help' ...` を続けて表示し、終了コード 2)。
    Usage(UsageError),
    /// `--sort` / `--check` の値の誤り (`Try ...` を続けて表示し、終了コード 1)。
    ArgMatch(UsageError),
    /// その他の誤り (`sort: MSG` を表示して終了コード 2)。メッセージは複数行のこともある。
    Fatal(Vec<u8>),
}

impl From<UsageError> for ArgError {
    fn from(e: UsageError) -> Self {
        ArgError::Usage(e)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    /// 並べ替えの指定 (`-b` 等。値はオプションの文字)。
    Ordering(u8),
    Check,
    CheckC,
    CheckQuiet,
    CompressProgram,
    Debug,
    Files0From,
    Key,
    Merge,
    BatchSize,
    Output,
    RandomSource,
    Sort,
    Stable,
    BufferSize,
    FieldSeparator,
    TempDir,
    Parallel,
    Unique,
    Y,
    Zero,
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

const fn ord(ch: u8) -> ShortOpt<Opt> {
    short(ch, HasArg::No, Opt::Ordering(ch))
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

const SHORT_OPTS: [ShortOpt<Opt>; 23] = [
    ord(b'b'),
    short(b'c', HasArg::No, Opt::Check),
    short(b'C', HasArg::No, Opt::CheckQuiet),
    ord(b'd'),
    ord(b'f'),
    ord(b'g'),
    ord(b'h'),
    ord(b'i'),
    short(b'k', HasArg::Required, Opt::Key),
    short(b'm', HasArg::No, Opt::Merge),
    ord(b'M'),
    ord(b'n'),
    short(b'o', HasArg::Required, Opt::Output),
    ord(b'r'),
    ord(b'R'),
    short(b's', HasArg::No, Opt::Stable),
    short(b'S', HasArg::Required, Opt::BufferSize),
    short(b't', HasArg::Required, Opt::FieldSeparator),
    short(b'T', HasArg::Required, Opt::TempDir),
    short(b'u', HasArg::No, Opt::Unique),
    ord(b'V'),
    short(b'y', HasArg::Required, Opt::Y),
    short(b'z', HasArg::No, Opt::Zero),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 30] = [
    long("ignore-leading-blanks", HasArg::No, Opt::Ordering(b'b')),
    long("check", HasArg::Optional, Opt::CheckC),
    long("compress-program", HasArg::Required, Opt::CompressProgram),
    long("debug", HasArg::No, Opt::Debug),
    long("dictionary-order", HasArg::No, Opt::Ordering(b'd')),
    long("ignore-case", HasArg::No, Opt::Ordering(b'f')),
    long("files0-from", HasArg::Required, Opt::Files0From),
    long("general-numeric-sort", HasArg::No, Opt::Ordering(b'g')),
    long("ignore-nonprinting", HasArg::No, Opt::Ordering(b'i')),
    long("key", HasArg::Required, Opt::Key),
    long("merge", HasArg::No, Opt::Merge),
    long("month-sort", HasArg::No, Opt::Ordering(b'M')),
    long("numeric-sort", HasArg::No, Opt::Ordering(b'n')),
    long("human-numeric-sort", HasArg::No, Opt::Ordering(b'h')),
    long("version-sort", HasArg::No, Opt::Ordering(b'V')),
    long("random-sort", HasArg::No, Opt::Ordering(b'R')),
    long("random-source", HasArg::Required, Opt::RandomSource),
    long("sort", HasArg::Required, Opt::Sort),
    long("output", HasArg::Required, Opt::Output),
    long("reverse", HasArg::No, Opt::Ordering(b'r')),
    long("stable", HasArg::No, Opt::Stable),
    long("batch-size", HasArg::Required, Opt::BatchSize),
    long("buffer-size", HasArg::Required, Opt::BufferSize),
    long("field-separator", HasArg::Required, Opt::FieldSeparator),
    long("temporary-directory", HasArg::Required, Opt::TempDir),
    long("unique", HasArg::No, Opt::Unique),
    long("zero-terminated", HasArg::No, Opt::Zero),
    long("parallel", HasArg::Required, Opt::Parallel),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

const CHECK_ARGS: [(&str, u8); 3] = [("quiet", b'C'), ("silent", b'C'), ("diagnose-first", b'c')];

const SORT_ARGS: [(&str, u8); 6] = [
    ("general-numeric", b'g'),
    ("human-numeric", b'h'),
    ("month", b'M'),
    ("numeric", b'n'),
    ("random", b'R'),
    ("version", b'V'),
];

/// 環境に依存する解析の設定。
#[derive(Clone, Copy, Debug)]
pub struct Env {
    /// 環境変数 `POSIXLY_CORRECT` が設定されている。
    pub posixly_correct: bool,
    /// `_POSIX2_VERSION` の値。
    pub posix2_version: i32,
    /// エラーメッセージの引用符の選択に使う。
    pub utf8: bool,
    /// 開ける記述子の数の上限 (`--batch-size` の上限の計算に使う)。
    pub open_max: u64,
    /// 物理メモリの総量 (`-S N%` に使う)。
    pub physmem_total: f64,
}

/// `getopt` に渡す引数の列。解析の途中で先読み・取り出し・押し戻しができるよう共有する。
#[derive(Default)]
struct Shared {
    queue: VecDeque<OsString>,
    /// `getopt` が取り出した要素の数。
    pulled: usize,
    /// `getopt` が最後に取り出した要素。
    last: Option<OsString>,
}

struct SharedIter(Rc<RefCell<Shared>>);

impl Iterator for SharedIter {
    type Item = OsString;

    fn next(&mut self) -> Option<OsString> {
        let mut s = self.0.borrow_mut();
        let v = s.queue.pop_front()?;
        s.pulled += 1;
        s.last = Some(v.clone());
        Some(v)
    }
}

/// `sizeof (struct line)` (64 ビットの GNU は 32)。`-S` の最小値の計算に使う。
const LINE_STRUCT_SIZE: u64 = 4 * std::mem::size_of::<usize>() as u64;

/// GNU の `MIN_SORT_SIZE` (`nmerge * MIN_MERGE_BUFFER_SIZE`)。
pub fn min_sort_size(nmerge: u32) -> u64 {
    u64::from(nmerge) * (2 + LINE_STRUCT_SIZE)
}

fn fatal(msg: impl Into<Vec<u8>>) -> ArgError {
    ArgError::Fatal(msg.into())
}

fn quote(s: &[u8], utf8: bool) -> String {
    locale_quote_bytes(s, utf8)
}

/// GNU の `parse_field_count`。値と残りの位置を返す。
/// 数値として読めなければ、`msgid` があればエラー、無ければ `Ok(None)`。
fn parse_field_count(
    s: &[u8],
    msgid: Option<&str>,
    utf8: bool,
) -> Result<Option<(usize, usize)>, ArgError> {
    let r = xstrtol::xstrtoumax(s, Some(""));
    match r.status {
        Status::Invalid => match msgid {
            Some(m) => Err(fatal(format!(
                "{m}: invalid count at start of {}",
                quote(s, utf8)
            ))),
            None => Ok(None),
        },
        Status::Ok | Status::InvalidSuffixChar => {
            let v = usize::try_from(r.value).unwrap_or(usize::MAX);
            let end = if r.status == Status::Ok {
                s.len()
            } else {
                r.end
            };
            Ok(Some((v, end)))
        }
        Status::Overflow | Status::InvalidSuffixCharWithOverflow => {
            let end = if r.status == Status::Overflow {
                s.len()
            } else {
                r.end
            };
            Ok(Some((usize::MAX, end)))
        }
    }
}

fn badfieldspec(spec: &[u8], msgid: &str, utf8: bool) -> ArgError {
    fatal(format!(
        "{msgid}: invalid field specification {}",
        quote(spec, utf8)
    ))
}

/// `-k POS1[,POS2]` を解析する。
fn parse_key(spec: &[u8], utf8: bool) -> Result<Key, ArgError> {
    let mut key = Key::new();
    let Some((sword, mut s)) =
        parse_field_count(spec, Some("invalid number at field start"), utf8)?
    else {
        unreachable!("parse_field_count はメッセージ付きで失敗を返す")
    };
    if sword == 0 {
        return Err(badfieldspec(spec, "field number is zero", utf8));
    }
    key.sword = sword - 1;
    if spec.get(s) == Some(&b'.') {
        let Some((schar, e)) =
            parse_field_count(&spec[s + 1..], Some("invalid number after '.'"), utf8)?
        else {
            unreachable!()
        };
        if schar == 0 {
            return Err(badfieldspec(spec, "character offset is zero", utf8));
        }
        key.schar = schar - 1;
        s += 1 + e;
    }
    if key.sword == 0 && key.schar == 0 {
        key.sword = usize::MAX;
    }
    s += key.set_ordering(&spec[s..], BlankType::Start);
    if spec.get(s) != Some(&b',') {
        key.eword = usize::MAX;
        key.echar = 0;
    } else {
        let rest = &spec[s + 1..];
        let Some((eword, e)) = parse_field_count(rest, Some("invalid number after ','"), utf8)?
        else {
            unreachable!()
        };
        if eword == 0 {
            return Err(badfieldspec(spec, "field number is zero", utf8));
        }
        key.eword = eword - 1;
        s += 1 + e;
        if spec.get(s) == Some(&b'.') {
            let Some((echar, e)) =
                parse_field_count(&spec[s + 1..], Some("invalid number after '.'"), utf8)?
            else {
                unreachable!()
            };
            key.echar = echar;
            s += 1 + e;
        }
        s += key.set_ordering(&spec[s..], BlankType::End);
    }
    if s < spec.len() {
        return Err(badfieldspec(spec, "stray character in field spec", utf8));
    }
    Ok(key)
}

/// 旧形式の `+POS1` を解析する。キーとして読めなければ `None`。
fn parse_obsolete_start(arg: &[u8]) -> Option<Key> {
    let mut key = Key::new();
    let body = &arg[1..];
    let (sword, mut s) = parse_field_count(body, None, false).ok()??;
    key.sword = sword;
    if body.get(s) == Some(&b'.') {
        let (schar, e) = parse_field_count(&body[s + 1..], None, false).ok()??;
        key.schar = schar;
        s += 1 + e;
    }
    if key.sword == 0 && key.schar == 0 {
        key.sword = usize::MAX;
    }
    s += key.set_ordering(&body[s..], BlankType::Start);
    (s == body.len()).then_some(key)
}

/// 旧形式の `-POS2` を `key` に読み込む。
fn parse_obsolete_end(key: &mut Key, arg: &[u8], utf8: bool) -> Result<(), ArgError> {
    let body = &arg[1..];
    let Some((eword, mut s)) = parse_field_count(body, Some("invalid number after '-'"), utf8)?
    else {
        unreachable!()
    };
    key.eword = eword;
    if body.get(s) == Some(&b'.') {
        let Some((echar, e)) =
            parse_field_count(&body[s + 1..], Some("invalid number after '.'"), utf8)?
        else {
            unreachable!()
        };
        key.echar = echar;
        s += 1 + e;
    }
    if key.echar == 0 && key.eword != 0 {
        key.eword -= 1;
    }
    s += key.set_ordering(&body[s..], BlankType::End);
    if s < body.len() {
        return Err(badfieldspec(arg, "stray character in field spec", utf8));
    }
    Ok(())
}

/// GNU の `specify_sort_size`。
fn specify_sort_size(
    current: u64,
    nmerge: u32,
    option: OptionName<'_>,
    s: &[u8],
    env: Env,
) -> Result<u64, ArgError> {
    let r = xstrtol::xstrtoumax(s, Some("EgGkKmMPQRtTYZ"));
    let mut status = r.status;
    let mut n = r.value;
    let digit_before = |end: usize| end > 0 && s.get(end - 1).is_some_and(u8::is_ascii_digit);
    if status == Status::Ok && digit_before(s.len()) {
        match n.checked_mul(1024) {
            Some(v) => n = v,
            None => status = Status::Overflow,
        }
    }
    if status == Status::InvalidSuffixChar && digit_before(r.end) && r.end + 1 == s.len() {
        match s[r.end] {
            b'b' => status = Status::Ok,
            b'%' => {
                let mem = env.physmem_total * n as f64 / 100.0;
                if mem < u64::MAX as f64 {
                    n = mem as u64;
                    status = Status::Ok;
                } else {
                    status = Status::Overflow;
                }
            }
            _ => {}
        }
    }
    if status == Status::Ok {
        if n < current {
            return Ok(current);
        }
        if usize::try_from(n).is_ok() {
            return Ok(n.max(min_sort_size(nmerge)));
        }
        status = Status::Overflow;
    }
    Err(fatal(xstrtol::fatal_message(status, option, s)))
}

/// GNU の `specify_nmerge`。
fn specify_nmerge(s: &[u8], env: Env) -> Result<u32, ArgError> {
    let r = xstrtol::xstrtoumax(s, Some(""));
    let max_nmerge = env.open_max.saturating_sub(3).min(u64::from(u32::MAX));
    let mut status = r.status;
    if status == Status::Ok {
        match u32::try_from(r.value) {
            Ok(n) if n < 2 => {
                return Err(fatal(format!(
                    "invalid --batch-size argument {}\nsort: minimum --batch-size argument is {}",
                    quote(s, env.utf8),
                    quote(b"2", env.utf8)
                )));
            }
            Ok(n) if u64::from(n) <= max_nmerge => return Ok(n),
            _ => status = Status::Overflow,
        }
    }
    if status == Status::Overflow {
        return Err(fatal(format!(
            "--batch-size argument {} too large\n\
             sort: maximum --batch-size argument with current rlimit is {max_nmerge}",
            quote(s, env.utf8)
        )));
    }
    Err(fatal(xstrtol::fatal_message(
        status,
        OptionName::Long("batch-size"),
        s,
    )))
}

/// GNU の `specify_nthreads`。
fn specify_nthreads(option: OptionName<'_>, s: &[u8]) -> Result<u64, ArgError> {
    let r = xstrtol::xstrtoumax(s, Some(""));
    match r.status {
        Status::Overflow => Ok(u64::MAX),
        Status::Ok if r.value == 0 => Err(fatal("number in parallel must be nonzero")),
        Status::Ok => Ok(r.value),
        st => Err(fatal(xstrtol::fatal_message(st, option, s))),
    }
}

fn incompatible(opts: &str) -> ArgError {
    fatal(format!("options '-{opts}' are incompatible"))
}

/// 引数 (プログラム名を除く) を解析する。
pub fn parse(args: impl IntoIterator<Item = OsString>, env: Env) -> Result<Command, ArgError> {
    let shared = Rc::new(RefCell::new(Shared {
        queue: args.into_iter().collect(),
        ..Shared::default()
    }));
    // RETURN_IN_ORDER なので getopt 自体は POSIXLY_CORRECT の影響を受けない
    let mut parser = Parser::new(
        SharedIter(Rc::clone(&shared)),
        &SHORT_OPTS,
        &LONG_OPTS,
        false,
    );
    let utf8 = env.utf8;
    let mut traditional_usage = !(200112..200809).contains(&env.posix2_version);
    let mut gkey = Key::new();
    gkey.sword = usize::MAX;
    let mut o = Options {
        keys: Vec::new(),
        gkey,
        tab: None,
        checkonly: None,
        merge: false,
        unique: false,
        stable: false,
        debug: false,
        outfile: None,
        random_source: None,
        compress_program: None,
        files0_from: None,
        files: Vec::new(),
        sort_size: 0,
        temp_dirs: Vec::new(),
        nthreads: 0,
        nmerge: 16,
        eol: b'\n',
    };

    loop {
        // POSIXLY_CORRECT でファイル名を読んだ後は、getopt を呼ばずにファイル名とする
        if env.posixly_correct && !o.files.is_empty() {
            let mut sh = shared.borrow_mut();
            let takes_o = traditional_usage
                && o.checkonly.is_none()
                && sh.queue.front().is_some_and(|a| {
                    let a = osstr::to_bytes(a);
                    a.starts_with(b"-o") && (a.len() > 2 || sh.queue.len() > 1)
                });
            if !takes_o {
                match sh.queue.pop_front() {
                    Some(a) => {
                        o.files.push(a);
                        continue;
                    }
                    None => break,
                }
            }
        }
        let pulled_before = shared.borrow().pulled;
        let Some(arg) = parser.next() else {
            break;
        };
        let (id, value) = match arg? {
            Arg::Operand(a) => {
                let bytes = osstr::to_bytes(&a).into_owned();
                if parser.after_double_dash() || bytes.first() != Some(&b'+') {
                    o.files.push(a);
                    continue;
                }
                let minus_pos_usage = {
                    let sh = shared.borrow();
                    sh.queue.front().is_some_and(|n| {
                        let n = osstr::to_bytes(n);
                        n.len() > 1 && n[0] == b'-' && n[1].is_ascii_digit()
                    })
                };
                traditional_usage |= minus_pos_usage && !env.posixly_correct;
                let key = if traditional_usage {
                    parse_obsolete_start(&bytes)
                } else {
                    None
                };
                match key {
                    Some(mut key) => {
                        if minus_pos_usage {
                            let next = shared.borrow_mut().queue.pop_front();
                            if let Some(next) = next {
                                parse_obsolete_end(&mut key, &osstr::to_bytes(&next), utf8)?;
                            }
                        }
                        key.traditional_used = true;
                        o.keys.push(key);
                    }
                    None => o.files.push(a),
                }
                continue;
            }
            Arg::Opt(id, value) => (id, value),
        };
        let val = value.as_deref().map(osstr::to_bytes);
        let val = val.as_deref().unwrap_or(b"");
        let option = parser.last_option().unwrap_or(OptionName::Short(b'?'));
        match id {
            Opt::Ordering(c) => {
                o.gkey.set_ordering(&[c], BlankType::Both);
            }
            Opt::Sort => {
                let c = xargmatch("--sort", val, &SORT_ARGS, utf8).map_err(ArgError::ArgMatch)?;
                o.gkey.set_ordering(&[c], BlankType::Both);
            }
            Opt::Check | Opt::CheckQuiet | Opt::CheckC => {
                let c = match id {
                    Opt::Check => b'c',
                    Opt::CheckQuiet => b'C',
                    _ if value.is_some() => {
                        xargmatch("--check", val, &CHECK_ARGS, utf8).map_err(ArgError::ArgMatch)?
                    }
                    _ => b'c',
                };
                if o.checkonly.is_some_and(|x| x != c) {
                    return Err(incompatible("cC"));
                }
                o.checkonly = Some(c);
            }
            Opt::CompressProgram => {
                if o.compress_program
                    .as_ref()
                    .is_some_and(|p| Some(p) != value.as_ref())
                {
                    return Err(fatal("multiple compress programs specified"));
                }
                o.compress_program = value;
            }
            Opt::Debug => o.debug = true,
            Opt::Files0From => o.files0_from = value,
            Opt::Key => o.keys.push(parse_key(val, utf8)?),
            Opt::Merge => o.merge = true,
            Opt::BatchSize => o.nmerge = specify_nmerge(val, env)?,
            Opt::Output => {
                if o.outfile
                    .as_ref()
                    .is_some_and(|p| Some(p) != value.as_ref())
                {
                    return Err(fatal("multiple output files specified"));
                }
                o.outfile = value;
            }
            Opt::RandomSource => {
                if o.random_source
                    .as_ref()
                    .is_some_and(|p| Some(p) != value.as_ref())
                {
                    return Err(fatal("multiple random sources specified"));
                }
                o.random_source = value;
            }
            Opt::Stable => o.stable = true,
            Opt::BufferSize => {
                o.sort_size = specify_sort_size(o.sort_size, o.nmerge, option, val, env)?;
            }
            Opt::FieldSeparator => {
                let mut newtab = match val.first() {
                    Some(&c) => c,
                    None => return Err(fatal("empty tab")),
                };
                if val.len() > 1 {
                    if val == b"\\0" {
                        newtab = 0;
                    } else {
                        return Err(fatal(format!("multi-character tab {}", quote(val, utf8))));
                    }
                }
                if o.tab.is_some_and(|t| t != newtab) {
                    return Err(fatal("incompatible tabs"));
                }
                o.tab = Some(newtab);
            }
            Opt::TempDir => o.temp_dirs.extend(value),
            Opt::Parallel => o.nthreads = specify_nthreads(option, val)?,
            Opt::Unique => o.unique = true,
            Opt::Y => {
                // 別の引数として取った値が数字だけでなければ、読み直す
                let sh = shared.borrow();
                let separate = sh.pulled > pulled_before && sh.last.as_ref() == value.as_ref();
                drop(sh);
                if separate && !val.iter().all(u8::is_ascii_digit) {
                    if let Some(v) = value {
                        shared.borrow_mut().queue.push_front(v);
                    }
                }
            }
            Opt::Zero => o.eol = 0,
            Opt::Help => return Ok(Command::Help),
            Opt::Version => return Ok(Command::Version),
        }
    }
    Ok(Command::Run(Box::new(o)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> Env {
        Env {
            posixly_correct: false,
            posix2_version: 200809,
            utf8: false,
            open_max: 1024,
            physmem_total: 1e9,
        }
    }

    fn run(args: &[&str], env: Env) -> Options {
        match parse(args.iter().map(OsString::from), env) {
            Ok(Command::Run(o)) => *o,
            other => panic!("{other:?}"),
        }
    }

    fn fatal_msg(args: &[&str]) -> String {
        match parse(args.iter().map(OsString::from), env()) {
            Err(ArgError::Fatal(m)) => String::from_utf8(m).unwrap(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn keys() {
        let o = run(&["-k2,3n", "-k1.2b"], env());
        assert_eq!(o.keys[0].sword, 1);
        assert_eq!(o.keys[0].eword, 2);
        assert!(o.keys[0].numeric);
        assert_eq!(o.keys[1].sword, 0);
        assert_eq!(o.keys[1].schar, 1);
        assert!(o.keys[1].skipsblanks);
        assert_eq!(o.keys[1].eword, usize::MAX);
        let o = run(&["-k1"], env());
        assert_eq!(o.keys[0].sword, usize::MAX);
    }

    #[test]
    fn key_errors() {
        assert_eq!(
            fatal_msg(&["-k0"]),
            "field number is zero: invalid field specification '0'"
        );
        assert_eq!(
            fatal_msg(&["-k1.a"]),
            "invalid number after '.': invalid count at start of 'a'"
        );
        assert_eq!(
            fatal_msg(&["-k1x"]),
            "stray character in field spec: invalid field specification '1x'"
        );
    }

    #[test]
    fn obsolete_keys() {
        let o = run(&["+1", "-2", "f"], env());
        assert_eq!(o.keys.len(), 1);
        assert_eq!((o.keys[0].sword, o.keys[0].eword), (1, 1));
        assert!(o.keys[0].traditional_used);
        assert_eq!(o.files, ["f"]);
        let posix = Env {
            posix2_version: 200112,
            ..env()
        };
        let o = run(&["+1", "f"], posix);
        assert!(o.keys.is_empty());
        assert_eq!(o.files, ["+1", "f"]);
        let o = run(&["--", "+1"], env());
        assert_eq!(o.files, ["+1"]);
    }

    #[test]
    fn posixly_correct_operands() {
        let posix = Env {
            posixly_correct: true,
            ..env()
        };
        let o = run(&["a", "-r", "-o", "out", "b"], posix);
        assert_eq!(o.files, ["a", "-r", "b"]);
        assert_eq!(o.outfile.as_deref(), Some("out".as_ref()));
    }

    #[test]
    fn y_option() {
        let o = run(&["-y", "100", "f"], env());
        assert_eq!(o.files, ["f"]);
        let o = run(&["-y", "f"], env());
        assert_eq!(o.files, ["f"]);
        let o = run(&["-y5", "f"], env());
        assert_eq!(o.files, ["f"]);
    }

    #[test]
    fn sizes() {
        let o = run(&["-S", "1"], env());
        assert_eq!(o.sort_size, 1024);
        let o = run(&["-S", "1b"], env());
        assert_eq!(o.sort_size, min_sort_size(16));
        let o = run(&["-S", "1M", "-S", "1K"], env());
        assert_eq!(o.sort_size, 1 << 20);
        assert_eq!(
            fatal_msg(&["-S", "10x"]),
            "invalid suffix in -S argument '10x'"
        );
    }
}
