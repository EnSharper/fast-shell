//! コマンドライン引数の解析 (GNU coreutils 9.4 の df.c と同じ解釈)。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, OptionName, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;
use fsh_common::xstrtol::{self, Status};

use fsh_common::human::{self, AUTOSCALE, BASE_1024, SI};

/// 表示する列 (GNU の `display_field_t`)。並びは `field_data` と同じ。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Source,
    Fstype,
    Size,
    Used,
    Avail,
    Pcent,
    Itotal,
    Iused,
    Iavail,
    Ipcent,
    Target,
    File,
}

impl Field {
    /// GNU の `field_data` の並び。
    pub const ALL: [Field; 12] = [
        Field::Source,
        Field::Fstype,
        Field::Size,
        Field::Used,
        Field::Avail,
        Field::Pcent,
        Field::Itotal,
        Field::Iused,
        Field::Iavail,
        Field::Ipcent,
        Field::Target,
        Field::File,
    ];

    /// `--output` での名前。
    pub fn arg(self) -> &'static str {
        match self {
            Field::Source => "source",
            Field::Fstype => "fstype",
            Field::Size => "size",
            Field::Used => "used",
            Field::Avail => "avail",
            Field::Pcent => "pcent",
            Field::Itotal => "itotal",
            Field::Iused => "iused",
            Field::Iavail => "iavail",
            Field::Ipcent => "ipcent",
            Field::Target => "target",
            Field::File => "file",
        }
    }
}

/// `--output` に何も指定しないときの列 (`all_args_string`)。
pub const ALL_ARGS: &str =
    "source,fstype,itotal,iused,iavail,ipcent,size,used,avail,pcent,file,target";

/// 表示の形式 (GNU の `header_mode`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderMode {
    Default,
    Inodes,
    Human,
    Posix,
    Output,
}

/// 解析済みのオプション。
#[derive(Debug)]
pub struct Options {
    /// `-a`
    pub show_all: bool,
    /// `-l`
    pub show_local: bool,
    /// `human_output_opts`
    pub human_opts: u32,
    /// `output_block_size`
    pub block_size: u64,
    pub header_mode: HeaderMode,
    /// `-P` (`posix_format`)
    pub posix_format: bool,
    /// `-T`
    pub print_type: bool,
    /// `--sync`
    pub require_sync: bool,
    /// `--total`
    pub total: bool,
    /// `-t` の型 (GNU と同じく後から指定したものが先頭)。
    pub select: Vec<Vec<u8>>,
    /// `-x` の型 (同上)。
    pub exclude: Vec<Vec<u8>>,
    /// `--output` で指定した列 (指定順)。それぞれの見出しを持つ。
    pub columns: Vec<(Field, &'static str)>,
    /// ファイルの引数。
    pub files: Vec<OsString>,
}

/// 引数解析の結果。
#[derive(Debug)]
pub enum Command {
    Run(Box<Options>),
    Help,
    Version,
}

/// 引数の誤り。
#[derive(Debug, PartialEq, Eq)]
pub enum ArgError {
    /// `Try 'df --help' ...` を続けて表示する誤り。
    Usage(UsageError),
    /// メッセージだけを表示して終了コード 1 で終了する誤り (`xstrtol_fatal`)。
    Fatal(Vec<u8>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    All,
    BlockSize,
    Inodes,
    Human,
    Si,
    K,
    Local,
    M,
    Portability,
    PrintType,
    Sync,
    NoSync,
    Type,
    V,
    Exclude,
    Output,
    Total,
    Help,
    Version,
}

const fn short(ch: u8, has_arg: HasArg, id: Opt) -> ShortOpt<Opt> {
    ShortOpt { ch, has_arg, id }
}

const fn long(name: &'static str, has_arg: HasArg, id: Opt) -> LongOpt<Opt> {
    LongOpt { name, has_arg, id }
}

/// GNU の optstring `"aB:iF:hHklmPTt:vx:"`。`-F` は `-t` と同じ (Solaris 互換)。
const SHORT_OPTS: [ShortOpt<Opt>; 14] = [
    short(b'a', HasArg::No, Opt::All),
    short(b'B', HasArg::Required, Opt::BlockSize),
    short(b'i', HasArg::No, Opt::Inodes),
    short(b'F', HasArg::Required, Opt::Type),
    short(b'h', HasArg::No, Opt::Human),
    short(b'H', HasArg::No, Opt::Si),
    short(b'k', HasArg::No, Opt::K),
    short(b'l', HasArg::No, Opt::Local),
    short(b'm', HasArg::No, Opt::M),
    short(b'P', HasArg::No, Opt::Portability),
    short(b'T', HasArg::No, Opt::PrintType),
    short(b't', HasArg::Required, Opt::Type),
    short(b'v', HasArg::No, Opt::V),
    short(b'x', HasArg::Required, Opt::Exclude),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 16] = [
    long("all", HasArg::No, Opt::All),
    long("block-size", HasArg::Required, Opt::BlockSize),
    long("inodes", HasArg::No, Opt::Inodes),
    long("human-readable", HasArg::No, Opt::Human),
    long("si", HasArg::No, Opt::Si),
    long("local", HasArg::No, Opt::Local),
    long("output", HasArg::Optional, Opt::Output),
    long("portability", HasArg::No, Opt::Portability),
    long("print-type", HasArg::No, Opt::PrintType),
    long("sync", HasArg::No, Opt::Sync),
    long("no-sync", HasArg::No, Opt::NoSync),
    long("total", HasArg::No, Opt::Total),
    long("type", HasArg::Required, Opt::Type),
    long("exclude-type", HasArg::Required, Opt::Exclude),
    long("help", HasArg::No, Opt::Help),
    long("version", HasArg::No, Opt::Version),
];

/// 環境から読む値。
pub struct Env<'a> {
    /// `POSIXLY_CORRECT` が設定されているか。
    pub posixly_correct: bool,
    /// UTF-8 ロケールか (メッセージの引用符)。
    pub utf8: bool,
    /// 環境変数の取得 (`getenv`)。
    pub getenv: &'a dyn Fn(&str) -> Option<Vec<u8>>,
}

fn usage(msg: String) -> ArgError {
    ArgError::Usage(UsageError(msg))
}

fn mutually_exclusive(a: &str) -> ArgError {
    usage(format!("options {a} and --output are mutually exclusive"))
}

/// `--output` の値を列に加える (`decode_output_arg`)。
fn decode_output_arg(
    arg: &[u8],
    columns: &mut Vec<(Field, &'static str)>,
    utf8: bool,
) -> Result<(), ArgError> {
    // C 文字列として見る (NUL より前)
    let arg = match arg.iter().position(|&c| c == 0) {
        Some(n) => &arg[..n],
        None => arg,
    };
    for s in arg.split(|&c| c == b',') {
        let Some(field) = Field::ALL.iter().copied().find(|f| f.arg().as_bytes() == s) else {
            return Err(usage(format!(
                "option --output: field {} unknown",
                locale_quote_bytes(s, utf8)
            )));
        };
        if columns.iter().any(|&(f, _)| f == field) {
            return Err(usage(format!(
                "option --output: field {} used more than once",
                locale_quote_bytes(field.arg().as_bytes(), utf8)
            )));
        }
        let caption = match field {
            Field::Size => "Size",
            Field::Avail => "Avail",
            f => default_caption(f),
        };
        columns.push((field, caption));
    }
    Ok(())
}

/// 列の既定の見出し (`field_data` の `caption`)。
pub fn default_caption(field: Field) -> &'static str {
    match field {
        Field::Source => "Filesystem",
        Field::Fstype => "Type",
        Field::Size => "blocks",
        Field::Used => "Used",
        Field::Avail => "Available",
        Field::Pcent => "Use%",
        Field::Itotal => "Inodes",
        Field::Iused => "IUsed",
        Field::Iavail => "IFree",
        Field::Ipcent => "IUse%",
        Field::Target => "Mounted on",
        Field::File => "File",
    }
}

/// 引数 (プログラム名を除く) を解析する。
///
/// GNU と同じく、誤りは見つけた時点で返す (`--help`・`--version` もその時点で返す)。
pub fn parse<I>(args: I, env: &Env<'_>) -> Result<Command, ArgError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut o = Options {
        show_all: false,
        show_local: false,
        human_opts: 0,
        block_size: 0,
        header_mode: HeaderMode::Default,
        posix_format: false,
        print_type: false,
        require_sync: false,
        total: false,
        select: Vec::new(),
        exclude: Vec::new(),
        columns: Vec::new(),
        files: Vec::new(),
    };
    // `human_output_opts == -1` (ブロックサイズの指定なし)
    let mut human_set = false;
    let mut parser = Parser::new(args, &SHORT_OPTS, &LONG_OPTS, env.posixly_correct);
    while let Some(arg) = parser.next() {
        let (id, value) = match arg.map_err(ArgError::Usage)? {
            Arg::Operand(op) => {
                o.files.push(op);
                continue;
            }
            Arg::Opt(id, value) => (id, value),
        };
        let value = value.map(|v| osstr::to_bytes(&v).into_owned());
        match id {
            Opt::All => o.show_all = true,
            Opt::BlockSize => {
                let v = value.unwrap_or_default();
                let r = human::human_options(Some(&v), env.getenv, env.posixly_correct);
                if r.status != Status::Ok {
                    let name = parser.last_option().unwrap_or(OptionName::Short(b'B'));
                    return Err(ArgError::Fatal(xstrtol::fatal_message(r.status, name, &v)));
                }
                o.human_opts = r.opts;
                o.block_size = r.block_size;
                human_set = true;
            }
            Opt::Inodes => {
                if o.header_mode == HeaderMode::Output {
                    return Err(mutually_exclusive("-i"));
                }
                o.header_mode = HeaderMode::Inodes;
            }
            Opt::Human => {
                o.human_opts = AUTOSCALE | SI | BASE_1024;
                o.block_size = 1;
                human_set = true;
            }
            Opt::Si => {
                o.human_opts = AUTOSCALE | SI;
                o.block_size = 1;
                human_set = true;
            }
            Opt::K => {
                o.human_opts = 0;
                o.block_size = 1024;
                human_set = true;
            }
            Opt::Local => o.show_local = true,
            Opt::M => {
                o.human_opts = 0;
                o.block_size = 1024 * 1024;
                human_set = true;
            }
            Opt::PrintType => {
                if o.header_mode == HeaderMode::Output {
                    return Err(mutually_exclusive("-T"));
                }
                o.print_type = true;
            }
            Opt::Portability => {
                if o.header_mode == HeaderMode::Output {
                    return Err(mutually_exclusive("-P"));
                }
                o.posix_format = true;
            }
            Opt::Sync => o.require_sync = true,
            Opt::NoSync => o.require_sync = false,
            Opt::Type => o.select.insert(0, value.unwrap_or_default()),
            Opt::V => {}
            Opt::Exclude => o.exclude.insert(0, value.unwrap_or_default()),
            Opt::Output => {
                if o.header_mode == HeaderMode::Inodes {
                    return Err(mutually_exclusive("-i"));
                }
                if o.posix_format && o.header_mode == HeaderMode::Default {
                    return Err(mutually_exclusive("-P"));
                }
                if o.print_type {
                    return Err(mutually_exclusive("-T"));
                }
                o.header_mode = HeaderMode::Output;
                if let Some(v) = value {
                    decode_output_arg(&v, &mut o.columns, env.utf8)?;
                }
            }
            Opt::Total => o.total = true,
            Opt::Help => return Ok(Command::Help),
            Opt::Version => return Ok(Command::Version),
        }
    }

    if !human_set {
        if o.posix_format {
            o.human_opts = 0;
            o.block_size = human::default_block_size(env.posixly_correct);
        } else {
            let spec = (env.getenv)("DF_BLOCK_SIZE");
            let r = human::human_options(spec.as_deref(), env.getenv, env.posixly_correct);
            o.human_opts = r.opts;
            o.block_size = r.block_size;
        }
    }

    match o.header_mode {
        HeaderMode::Inodes | HeaderMode::Output => {}
        _ if o.human_opts & AUTOSCALE != 0 => o.header_mode = HeaderMode::Human,
        _ if o.posix_format => o.header_mode = HeaderMode::Posix,
        _ => {}
    }
    Ok(Command::Run(Box::new(o)))
}

/// 列の一覧 (`get_field_list`)。`--output` の列が無ければ全部の列。
pub fn field_list(o: &Options, utf8: bool) -> Vec<(Field, &'static str)> {
    let d = |f: Field| (f, default_caption(f));
    let mut cols = Vec::new();
    let with_type = |cols: &mut Vec<(Field, &'static str)>| {
        cols.push(d(Field::Source));
        if o.print_type {
            cols.push(d(Field::Fstype));
        }
    };
    match o.header_mode {
        HeaderMode::Default => {
            with_type(&mut cols);
            cols.extend(
                [
                    Field::Size,
                    Field::Used,
                    Field::Avail,
                    Field::Pcent,
                    Field::Target,
                ]
                .map(d),
            );
        }
        HeaderMode::Human => {
            with_type(&mut cols);
            cols.extend([
                (Field::Size, "Size"),
                d(Field::Used),
                (Field::Avail, "Avail"),
                d(Field::Pcent),
                d(Field::Target),
            ]);
        }
        HeaderMode::Inodes => {
            with_type(&mut cols);
            cols.extend(
                [
                    Field::Itotal,
                    Field::Iused,
                    Field::Iavail,
                    Field::Ipcent,
                    Field::Target,
                ]
                .map(d),
            );
        }
        HeaderMode::Posix => {
            with_type(&mut cols);
            cols.extend([
                d(Field::Size),
                d(Field::Used),
                d(Field::Avail),
                (Field::Pcent, "Capacity"),
                d(Field::Target),
            ]);
        }
        HeaderMode::Output => {
            cols.clone_from(&o.columns);
            if cols.is_empty() {
                // 全部の列は誤りにならない
                let _ = decode_output_arg(ALL_ARGS.as_bytes(), &mut cols, utf8);
            }
        }
    }
    cols
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_env(_: &str) -> Option<Vec<u8>> {
        None
    }

    fn run(args: &[&str]) -> Result<Command, ArgError> {
        let env = Env {
            posixly_correct: false,
            utf8: false,
            getenv: &no_env,
        };
        parse(args.iter().map(OsString::from), &env)
    }

    fn opts(args: &[&str]) -> Options {
        match run(args) {
            Ok(Command::Run(o)) => *o,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn usage_msg(args: &[&str]) -> String {
        match run(args) {
            Err(ArgError::Usage(UsageError(msg))) => msg,
            other => panic!("unexpected: {other:?}"),
        }
    }

    fn fatal(args: &[&str]) -> String {
        match run(args) {
            Err(ArgError::Fatal(msg)) => String::from_utf8(msg).unwrap(),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn modes() {
        assert_eq!(opts(&[]).header_mode, HeaderMode::Default);
        assert_eq!(opts(&[]).block_size, 1024);
        assert_eq!(opts(&["-h"]).header_mode, HeaderMode::Human);
        assert_eq!(opts(&["-hP"]).header_mode, HeaderMode::Human);
        assert_eq!(opts(&["-P"]).header_mode, HeaderMode::Posix);
        assert_eq!(opts(&["-ih"]).header_mode, HeaderMode::Inodes);
        assert_eq!(opts(&["--output", "-h"]).header_mode, HeaderMode::Output);
        let o = opts(&["--output=source", "--output=target", "--output"]);
        assert_eq!(
            o.columns,
            [(Field::Source, "Filesystem"), (Field::Target, "Mounted on")]
        );
        let o = opts(&["-t", "a", "-F", "b", "-x", "c", "--type=d"]);
        assert_eq!(o.select, [b"d".to_vec(), b"b".to_vec(), b"a".to_vec()]);
        assert_eq!(o.exclude, [b"c".to_vec()]);
        assert_eq!(opts(&["-m"]).block_size, 1 << 20);
        assert_eq!(opts(&["-BM", "-k"]).block_size, 1024);
    }

    #[test]
    fn errors() {
        assert_eq!(
            usage_msg(&["-i", "--output"]),
            "options -i and --output are mutually exclusive"
        );
        assert_eq!(
            usage_msg(&["--output", "-i"]),
            "options -i and --output are mutually exclusive"
        );
        assert_eq!(
            usage_msg(&["-P", "--output"]),
            "options -P and --output are mutually exclusive"
        );
        assert_eq!(
            usage_msg(&["--output", "-T"]),
            "options -T and --output are mutually exclusive"
        );
        assert_eq!(
            usage_msg(&["--output=foo"]),
            "option --output: field 'foo' unknown"
        );
        assert_eq!(
            usage_msg(&["--output="]),
            "option --output: field '' unknown"
        );
        assert_eq!(
            usage_msg(&["--output=size,size"]),
            "option --output: field 'size' used more than once"
        );
        assert_eq!(fatal(&["-Bx"]), "invalid -B argument 'x'");
        assert_eq!(fatal(&["--block=x"]), "invalid --block-size argument 'x'");
        assert_eq!(fatal(&["-B1X"]), "invalid suffix in -B argument '1X'");
        assert_eq!(fatal(&["-B0"]), "invalid -B argument '0'");
        assert!(matches!(run(&["--help", "-Bx"]), Ok(Command::Help)));
    }
}
