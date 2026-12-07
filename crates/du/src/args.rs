//! コマンドライン引数の解析 (GNU du の `main` のオプションの処理)。
//!
//! GNU と同じく、不正なオプションや `-d` の値の誤りは表示して解析を続け、最後に
//! `Try 'du --help'` を表示して終了する。`--help`・`--version` はそれまでの誤りに関わらず
//! その場で処理する。`-B`・`-t` の値の誤りと `--time` の値の誤りはその場で終了する。

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::Read;
use std::rc::Rc;

use fsh_common::argmatch::xargmatch;
use fsh_common::fts::Follow;
use fsh_common::getopt::{Arg, HasArg, LongOpt, OptionName, Parser, ShortOpt};
use fsh_common::quote::{locale_quote_bytes, shell_quote, Style};
use fsh_common::xstrtol::{self, xstrtoimax_base, Status};
use fsh_common::{io_error_message, osstr};

use crate::exclude::Exclude;
use crate::human;

/// 表示する時刻の種類 (`--time=WORD`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeType {
    Mtime,
    Ctime,
    Atime,
}

const TIME_ARGS: [(&str, TimeType); 5] = [
    ("atime", TimeType::Atime),
    ("access", TimeType::Atime),
    ("use", TimeType::Atime),
    ("ctime", TimeType::Ctime),
    ("status", TimeType::Ctime),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TimeStyle {
    FullIso,
    LongIso,
    Iso,
}

const TIME_STYLE_ARGS: [(&str, TimeStyle); 3] = [
    ("full-iso", TimeStyle::FullIso),
    ("long-iso", TimeStyle::LongIso),
    ("iso", TimeStyle::Iso),
];

/// 環境 (環境変数とロケール)。
pub struct Env<'a> {
    pub posixly_correct: bool,
    pub utf8: bool,
    pub getenv: &'a dyn Fn(&str) -> Option<Vec<u8>>,
}

/// 解析済みのオプション。
#[derive(Debug)]
pub struct Options {
    /// `-0`
    pub nul: bool,
    /// `-a`
    pub all: bool,
    /// `--apparent-size`
    pub apparent_size: bool,
    /// `-l`
    pub count_links: bool,
    /// `-c`
    pub total: bool,
    /// `-S`
    pub separate_dirs: bool,
    /// 表示する深さの上限 (`-d`・`-s`。指定が無ければ `IDX_MAX`)。負の値もありうる。
    pub max_depth: i64,
    /// `-t` (0 なら無し)。
    pub threshold: i64,
    /// `human_readable` の書式。
    pub human_opts: u32,
    /// 出力の単位。
    pub block_size: u64,
    /// `--inodes`
    pub inodes: bool,
    /// `--time` の種類と時刻の書式。
    pub time: Option<(TimeType, Vec<u8>)>,
    pub exclude: Exclude,
    pub follow: Follow,
    /// `-x`
    pub xdev: bool,
    pub files0_from: Option<OsString>,
    pub files: Vec<OsString>,
}

/// 解析の結果。
#[derive(Debug)]
pub enum Command {
    Run(Box<Options>),
    Help,
    Version,
    /// `Try 'du --help'` を表示して終了コード 1 で終わる。
    Usage,
    /// そのまま終了コード 1 で終わる。
    Fatal,
}

/// 解析の結果と、それまでに表示するメッセージ (`du: ` の後ろ)。
#[derive(Debug)]
pub struct Parsed {
    pub messages: Vec<Vec<u8>>,
    pub command: Command,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Null,
    All,
    ApparentSize,
    BlockSize,
    Bytes,
    CountLinks,
    Dereference,
    DereferenceArgs,
    Exclude,
    ExcludeFrom,
    Files0From,
    HumanReadable,
    Inodes,
    Si,
    MaxDepth,
    NoDereference,
    OneFileSystem,
    SeparateDirs,
    Summarize,
    Total,
    Threshold,
    Time,
    TimeStyle,
    Kilo,
    Mega,
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// `"0abd:chHklmst:xB:DLPSX:"`
const SHORT_OPTS: [ShortOpt<Opt>; 19] = [
    short(b'0', HasArg::No, Opt::Null),
    short(b'a', HasArg::No, Opt::All),
    short(b'b', HasArg::No, Opt::Bytes),
    short(b'd', HasArg::Required, Opt::MaxDepth),
    short(b'c', HasArg::No, Opt::Total),
    short(b'h', HasArg::No, Opt::HumanReadable),
    short(b'H', HasArg::No, Opt::DereferenceArgs),
    short(b'k', HasArg::No, Opt::Kilo),
    short(b'l', HasArg::No, Opt::CountLinks),
    short(b'm', HasArg::No, Opt::Mega),
    short(b's', HasArg::No, Opt::Summarize),
    short(b't', HasArg::Required, Opt::Threshold),
    short(b'x', HasArg::No, Opt::OneFileSystem),
    short(b'B', HasArg::Required, Opt::BlockSize),
    short(b'D', HasArg::No, Opt::DereferenceArgs),
    short(b'L', HasArg::No, Opt::Dereference),
    short(b'P', HasArg::No, Opt::NoDereference),
    short(b'S', HasArg::No, Opt::SeparateDirs),
    short(b'X', HasArg::Required, Opt::ExcludeFrom),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 25] = [
    long("all", HasArg::No, Opt::All),
    long("apparent-size", HasArg::No, Opt::ApparentSize),
    long("block-size", HasArg::Required, Opt::BlockSize),
    long("bytes", HasArg::No, Opt::Bytes),
    long("count-links", HasArg::No, Opt::CountLinks),
    long("dereference", HasArg::No, Opt::Dereference),
    long("dereference-args", HasArg::No, Opt::DereferenceArgs),
    long("exclude", HasArg::Required, Opt::Exclude),
    long("exclude-from", HasArg::Required, Opt::ExcludeFrom),
    long("files0-from", HasArg::Required, Opt::Files0From),
    long("human-readable", HasArg::No, Opt::HumanReadable),
    long("inodes", HasArg::No, Opt::Inodes),
    long("si", HasArg::No, Opt::Si),
    long("max-depth", HasArg::Required, Opt::MaxDepth),
    long("null", HasArg::No, Opt::Null),
    long("no-dereference", HasArg::No, Opt::NoDereference),
    long("one-file-system", HasArg::No, Opt::OneFileSystem),
    long("separate-dirs", HasArg::No, Opt::SeparateDirs),
    long("summarize", HasArg::No, Opt::Summarize),
    long("total", HasArg::No, Opt::Total),
    long("threshold", HasArg::Required, Opt::Threshold),
    long("time", HasArg::Optional, Opt::Time),
    long("time-style", HasArg::Required, Opt::TimeStyle),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// `IDX_MAX` (`ptrdiff_t` の最大値)。
const IDX_MAX: i64 = isize::MAX as i64;

/// 引数 (プログラム名を除く) を解析する。
pub fn parse<I>(args: I, env: &Env<'_>) -> Parsed
where
    I: IntoIterator<Item = OsString>,
{
    let mut messages = Vec::new();
    let command = parse_inner(args, env, &mut messages);
    Parsed { messages, command }
}

fn parse_inner<I>(args: I, env: &Env<'_>, msgs: &mut Vec<Vec<u8>>) -> Command
where
    I: IntoIterator<Item = OsString>,
{
    let utf8 = env.utf8;
    // human_options (getenv ("DU_BLOCK_SIZE"), ...) (誤りは無視する)
    let du_block_size = (env.getenv)("DU_BLOCK_SIZE");
    let spec = human::human_options(du_block_size.as_deref(), env.getenv, env.posixly_correct);
    let mut o = Options {
        nul: false,
        all: false,
        apparent_size: false,
        count_links: false,
        total: false,
        separate_dirs: false,
        max_depth: IDX_MAX,
        threshold: 0,
        human_opts: spec.opts,
        block_size: spec.block_size,
        inodes: false,
        time: None,
        exclude: Exclude::new(utf8, env.posixly_correct),
        follow: Follow::Physical,
        xdev: false,
        files0_from: None,
        files: Vec::new(),
    };
    let mut ok = true;
    let mut max_depth_specified = false;
    let mut summarize = false;
    let mut time_type = None;
    let mut time_style: Option<Vec<u8>> = None;

    let queue = ArgQueue::new(args);
    let mut parser = Parser::new(queue.clone(), &SHORT_OPTS, &LONG_OPTS, env.posixly_correct);
    // 解析中の要素 (取り出した数で見分ける) の中で、これまでに認識した短いオプションの数
    let mut last_pulled = 0;
    let mut consumed = 0;
    while let Some(arg) = parser.next() {
        if queue.pulled() != last_pulled {
            last_pulled = queue.pulled();
            consumed = 0;
        }
        let (opt, value) = match arg {
            Ok(Arg::Operand(f)) => {
                o.files.push(f);
                continue;
            }
            Ok(Arg::Opt(opt, value)) => {
                consumed += 1;
                (opt, value.map(|v| osstr::to_bytes(&v).into_owned()))
            }
            Err(e) => {
                // GNU の getopt は、連結した短いオプションの途中の不正な文字の後も続きを解析する
                // (fsh_common::getopt は連結の残りを捨てるので、残りを次の要素として戻す)
                let invalid_short = e.0.starts_with("invalid option -- ");
                msgs.push(e.0.into_bytes());
                if invalid_short {
                    if let Some(cur) = parser.current_arg() {
                        let cur = osstr::to_bytes(cur).into_owned();
                        let mut rest = cur.get(2 + consumed..).unwrap_or_default();
                        // 残りを `-` を付けて戻すと、`-` で始まる残りが長いオプションや `--` に
                        // なってしまう。du の短いオプションに `-` は無いので、先頭の `-` は
                        // ここで不正な文字として報告する
                        while let Some(r) = rest.strip_prefix(b"-") {
                            msgs.push(b"invalid option -- '-'".to_vec());
                            rest = r;
                        }
                        if !rest.is_empty() {
                            let mut arg = b"-".to_vec();
                            arg.extend_from_slice(rest);
                            queue.push_front(osstr::from_bytes(&arg));
                        }
                    }
                }
                ok = false;
                continue;
            }
        };
        let optional = value.clone();
        let value = value.unwrap_or_default();
        match opt {
            Opt::Null => o.nul = true,
            Opt::All => o.all = true,
            Opt::ApparentSize => o.apparent_size = true,
            Opt::Bytes => {
                o.apparent_size = true;
                o.human_opts = 0;
                o.block_size = 1;
            }
            Opt::Total => o.total = true,
            Opt::HumanReadable => {
                o.human_opts = human::AUTOSCALE | human::SI | human::BASE_1024;
                o.block_size = 1;
            }
            Opt::Si => {
                o.human_opts = human::AUTOSCALE | human::SI;
                o.block_size = 1;
            }
            Opt::Kilo => {
                o.human_opts = 0;
                o.block_size = 1024;
            }
            Opt::Mega => {
                o.human_opts = 0;
                o.block_size = 1024 * 1024;
            }
            Opt::MaxDepth => {
                let r = xstrtoimax_base(&value, 0, Some(""));
                if r.status == Status::Ok && isize::try_from(r.value).is_ok() {
                    max_depth_specified = true;
                    o.max_depth = r.value;
                } else {
                    msgs.push(
                        format!("invalid maximum depth {}", locale_quote_bytes(&value, utf8))
                            .into_bytes(),
                    );
                    ok = false;
                }
            }
            Opt::CountLinks => o.count_links = true,
            Opt::Summarize => summarize = true,
            Opt::Threshold => {
                let r = xstrtoimax_base(&value, 0, Some("kKmMGTPEZYRQ0"));
                if r.status != Status::Ok {
                    let name = parser.last_option().unwrap_or(OptionName::Short(b't'));
                    msgs.push(xstrtol::fatal_message(r.status, name, &value));
                    return Command::Fatal;
                }
                o.threshold = r.value;
                if r.value == 0 && value.first() == Some(&b'-') {
                    msgs.push(b"invalid --threshold argument '-0'".to_vec());
                    return Command::Fatal;
                }
            }
            Opt::OneFileSystem => o.xdev = true,
            Opt::BlockSize => {
                let r = human::human_options(Some(&value), env.getenv, env.posixly_correct);
                if r.status != Status::Ok {
                    let name = parser.last_option().unwrap_or(OptionName::Short(b'B'));
                    msgs.push(xstrtol::fatal_message(r.status, name, &value));
                    return Command::Fatal;
                }
                o.human_opts = r.opts;
                o.block_size = r.block_size;
            }
            Opt::DereferenceArgs => o.follow = Follow::CommandLine,
            Opt::Dereference => o.follow = Follow::Logical,
            Opt::NoDereference => o.follow = Follow::Physical,
            Opt::SeparateDirs => o.separate_dirs = true,
            Opt::ExcludeFrom => match read_exclude_file(&value) {
                Ok(data) => o.exclude.add_lines(&data),
                Err(e) => {
                    let mut m = shell_quote(&value, Style::IfNeeded, utf8).into_bytes();
                    m.extend_from_slice(format!(": {}", io_error_message(&e)).as_bytes());
                    msgs.push(m);
                    ok = false;
                }
            },
            Opt::Files0From => o.files0_from = Some(osstr::from_bytes(&value)),
            Opt::Exclude => o.exclude.add(&value),
            Opt::Inodes => o.inodes = true,
            Opt::Time => {
                let t = match optional {
                    Some(v) => match xargmatch("--time", &v, &TIME_ARGS, utf8) {
                        Ok(t) => t,
                        Err(e) => {
                            msgs.push(e.0.into_bytes());
                            return Command::Usage;
                        }
                    },
                    None => TimeType::Mtime,
                };
                time_type = Some(t);
            }
            Opt::TimeStyle => time_style = Some(value),
            Opt::Help => return Command::Help,
            Opt::Version => return Command::Version,
        }
    }

    if !ok {
        return Command::Usage;
    }
    if o.all && summarize {
        msgs.push(b"cannot both summarize and show all entries".to_vec());
        return Command::Usage;
    }
    if summarize && max_depth_specified && o.max_depth == 0 {
        msgs.push(b"warning: summarizing is the same as using --max-depth=0".to_vec());
    }
    if summarize && max_depth_specified && o.max_depth != 0 {
        msgs.push(
            format!(
                "warning: summarizing conflicts with --max-depth={}",
                o.max_depth
            )
            .into_bytes(),
        );
        return Command::Usage;
    }
    if summarize {
        o.max_depth = 0;
    }
    if o.inodes {
        if o.apparent_size {
            msgs.push(
                b"warning: options --apparent-size and -b are ineffective with --inodes".to_vec(),
            );
        }
        o.block_size = 1;
    }

    if let Some(t) = time_type {
        let style = match time_style {
            Some(s) => s,
            None => match (env.getenv)("TIME_STYLE") {
                None => b"long-iso".to_vec(),
                Some(s) if s == b"locale" => b"long-iso".to_vec(),
                Some(mut s) if s.first() == Some(&b'+') => {
                    // 改行より後ろは無視する (ls と同じ)
                    if let Some(n) = s.iter().position(|&c| c == b'\n') {
                        s.truncate(n);
                    }
                    s
                }
                Some(s) => {
                    // `posix-` の接頭辞は無視する (ls と同じ)
                    let mut rest = &s[..];
                    while let Some(r) = rest.strip_prefix(b"posix-") {
                        rest = r;
                    }
                    rest.to_vec()
                }
            },
        };
        // getenv の値・引数は C の文字列 (NUL より前)
        let style = match style.iter().position(|&c| c == 0) {
            Some(n) => style[..n].to_vec(),
            None => style,
        };
        let format = if let Some(f) = style.strip_prefix(b"+") {
            f.to_vec()
        } else {
            match xargmatch("time style", &style, &TIME_STYLE_ARGS, utf8) {
                Ok(TimeStyle::FullIso) => b"%Y-%m-%d %H:%M:%S.%N %z".to_vec(),
                Ok(TimeStyle::LongIso) => b"%Y-%m-%d %H:%M".to_vec(),
                Ok(TimeStyle::Iso) => b"%Y-%m-%d".to_vec(),
                Err(e) => {
                    msgs.push(e.0.into_bytes());
                    return Command::Usage;
                }
            }
        };
        o.time = Some((t, format));
    }

    if o.files0_from.is_some() {
        if let Some(extra) = o.files.first() {
            msgs.push(
                format!(
                    "extra operand {}",
                    locale_quote_bytes(&osstr::to_bytes(extra), utf8)
                )
                .into_bytes(),
            );
            // GNU はこの行を `du: ` を付けずに標準エラーへ書く
            msgs.push(b"\0file operands cannot be combined with --files0-from".to_vec());
            return Command::Usage;
        }
    }
    Command::Run(Box::new(o))
}

/// 引数の列 (解析の途中で要素を先頭に戻せる)。
#[derive(Clone)]
struct ArgQueue {
    items: Rc<RefCell<VecDeque<OsString>>>,
    /// 取り出した要素の数。
    pulled: Rc<Cell<usize>>,
}

impl ArgQueue {
    fn new(args: impl IntoIterator<Item = OsString>) -> Self {
        ArgQueue {
            items: Rc::new(RefCell::new(args.into_iter().collect())),
            pulled: Rc::new(Cell::new(0)),
        }
    }

    fn pulled(&self) -> usize {
        self.pulled.get()
    }

    fn push_front(&self, arg: OsString) {
        self.items.borrow_mut().push_front(arg);
    }
}

impl Iterator for ArgQueue {
    type Item = OsString;

    fn next(&mut self) -> Option<OsString> {
        let item = self.items.borrow_mut().pop_front()?;
        self.pulled.set(self.pulled.get() + 1);
        Some(item)
    }
}

/// `-X FILE` の内容を読む (`-` は標準入力)。
fn read_exclude_file(name: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut data = Vec::new();
    if name == b"-" {
        fsh_common::stdin_file()?.read_to_end(&mut data)?;
    } else {
        std::fs::File::open(osstr::from_bytes(name))?.read_to_end(&mut data)?;
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_env(_: &str) -> Option<Vec<u8>> {
        None
    }

    fn run(args: &[&str]) -> Parsed {
        let env = Env {
            posixly_correct: false,
            utf8: false,
            getenv: &no_env,
        };
        parse(args.iter().map(OsString::from), &env)
    }

    fn opts(args: &[&str]) -> Options {
        match run(args).command {
            Command::Run(o) => *o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn messages(args: &[&str]) -> Vec<String> {
        run(args)
            .messages
            .iter()
            .map(|m| String::from_utf8_lossy(m).into_owned())
            .collect()
    }

    #[test]
    fn defaults() {
        let o = opts(&[]);
        assert_eq!(
            (o.block_size, o.human_opts, o.max_depth),
            (1024, 0, IDX_MAX)
        );
        assert_eq!(o.follow, Follow::Physical);
        assert!(o.files.is_empty() && o.time.is_none());
    }

    #[test]
    fn sizes() {
        let o = opts(&["-b"]);
        assert!(o.apparent_size);
        assert_eq!(o.block_size, 1);
        assert_eq!(opts(&["-k", "-m"]).block_size, 1 << 20);
        assert_eq!(opts(&["-BM"]).human_opts, human::SI | human::BASE_1024);
        assert_eq!(opts(&["-h"]).block_size, 1);
        assert_eq!(opts(&["--inodes", "-k"]).block_size, 1);
    }

    #[test]
    fn depth_and_summarize() {
        assert_eq!(opts(&["-d", "0x10"]).max_depth, 16);
        assert_eq!(opts(&["-d-1"]).max_depth, -1);
        assert_eq!(opts(&["-s"]).max_depth, 0);
        assert_eq!(
            messages(&["-d", "x", "-d", "1k"]),
            ["invalid maximum depth 'x'", "invalid maximum depth '1k'"]
        );
        assert!(matches!(run(&["-dx"]).command, Command::Usage));
        assert_eq!(
            messages(&["-s", "-d1"]),
            ["warning: summarizing conflicts with --max-depth=1"]
        );
        assert_eq!(
            messages(&["-s", "-d0"]),
            ["warning: summarizing is the same as using --max-depth=0"]
        );
        assert_eq!(
            messages(&["-s", "-a"]),
            ["cannot both summarize and show all entries"]
        );
    }

    #[test]
    fn threshold() {
        assert_eq!(opts(&["-t", "2k"]).threshold, 2048);
        assert_eq!(opts(&["-t-1M"]).threshold, -(1 << 20));
        assert_eq!(messages(&["-t", "x"]), ["invalid -t argument 'x'"]);
        assert_eq!(
            messages(&["--threshold=1X"]),
            ["invalid suffix in --threshold argument '1X'"]
        );
        assert_eq!(messages(&["-t-0"]), ["invalid --threshold argument '-0'"]);
    }

    #[test]
    fn time() {
        let o = opts(&["--time"]);
        assert_eq!(o.time, Some((TimeType::Mtime, b"%Y-%m-%d %H:%M".to_vec())));
        let o = opts(&["--time=ctime", "--time-style=full-iso"]);
        assert_eq!(
            o.time,
            Some((TimeType::Ctime, b"%Y-%m-%d %H:%M:%S.%N %z".to_vec()))
        );
        let o = opts(&["--time=use", "--time-style=+%s"]);
        assert_eq!(o.time, Some((TimeType::Atime, b"%s".to_vec())));
        assert!(matches!(run(&["--time=x"]).command, Command::Usage));
        assert!(matches!(
            run(&["--time", "--time-style=x"]).command,
            Command::Usage
        ));
        // --time が無ければ --time-style は見ない
        assert!(opts(&["--time-style=x"]).time.is_none());
    }

    #[test]
    fn invalid_option_in_cluster() {
        assert_eq!(
            messages(&["-QaZd", "x"]),
            [
                "invalid option -- 'Q'",
                "invalid option -- 'Z'",
                "invalid maximum depth 'x'"
            ]
        );
        assert_eq!(messages(&["-QQ"]).len(), 2);
        // 残りが `-` で始まっても長いオプションにしない
        let p = run(&["-q-help", "t"]);
        assert!(matches!(p.command, Command::Usage));
        assert_eq!(
            messages(&["-q-help", "t"]),
            [
                "invalid option -- 'q'",
                "invalid option -- '-'",
                "invalid option -- 'e'",
                "invalid option -- 'p'"
            ]
        );
        assert_eq!(
            messages(&["-q-", "-a", "t"]),
            ["invalid option -- 'q'", "invalid option -- '-'"]
        );
        assert_eq!(
            messages(&["-q--a", "t"]),
            [
                "invalid option -- 'q'",
                "invalid option -- '-'",
                "invalid option -- '-'"
            ]
        );
    }

    #[test]
    fn help_after_errors() {
        let p = run(&["-Q", "--help"]);
        assert!(matches!(p.command, Command::Help));
        assert_eq!(p.messages.len(), 1);
    }
}
