//! コマンドライン引数の解析 (GNU coreutils 9.4 の id.c・groups.c と同じ解釈)。
//!
//! - id: 短いオプションは `-a`・`-Z`・`-g`・`-G`・`-n`・`-r`・`-u`・`-z`。長いオプションは
//!   `--context`・`--group`・`--groups`・`--name`・`--real`・`--user`・`--zero`・`--help`・
//!   `--version`。オペランドはユーザー (複数可)。
//! - groups: `--help`・`--version` だけ。オペランドはユーザー名 (複数可)。
//!
//! GNU と同じく前から順に解釈し、`--help`・`--version`・不正なオプション・(SELinux が無効な
//! システムの) `-Z` は現れた時点で結果が決まる。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};

/// id の設定。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IdOptions {
    /// `-Z`。
    pub just_context: bool,
    /// `-g`。
    pub just_group: bool,
    /// `-G`。
    pub just_group_list: bool,
    /// `-u`。
    pub just_user: bool,
    /// `-r`。
    pub use_real: bool,
    /// `-n`。
    pub use_name: bool,
    /// `-z`。
    pub zero: bool,
    /// ユーザーの指定。
    pub users: Vec<OsString>,
}

impl IdOptions {
    /// `-u`・`-g`・`-G`・`-Z` のどれも無い (既定の形式)。
    pub fn default_format(&self) -> bool {
        !(self.just_user || self.just_group || self.just_group_list || self.just_context)
    }
}

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command<T> {
    Run(T),
    Help,
    Version,
}

/// 引数のエラー。
#[derive(Debug, PartialEq, Eq)]
pub enum ParseError {
    /// `Try '... --help'` を続けて表示するもの。
    Usage(UsageError),
    /// それだけを表示して終了コード 1 で終了するもの (GNU の `error (EXIT_FAILURE, ...)`)。
    Fatal(&'static str),
}

impl From<UsageError> for ParseError {
    fn from(e: UsageError) -> Self {
        ParseError::Usage(e)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Ignore,
    Context,
    Group,
    Groups,
    Name,
    Real,
    User,
    Zero,
    Help,
    Version,
}

const fn short(ch: u8, id: Opt) -> ShortOpt<Opt> {
    ShortOpt {
        ch,
        has_arg: HasArg::No,
        id,
    }
}

const fn long(name: &'static str, id: Opt) -> LongOpt<Opt> {
    LongOpt {
        name,
        has_arg: HasArg::No,
        id,
    }
}

/// GNU の短いオプションの文字列 `"agnruzGZ"`。
const ID_SHORT_OPTS: [ShortOpt<Opt>; 8] = [
    short(b'a', Opt::Ignore),
    short(b'g', Opt::Group),
    short(b'n', Opt::Name),
    short(b'r', Opt::Real),
    short(b'u', Opt::User),
    short(b'z', Opt::Zero),
    short(b'G', Opt::Groups),
    short(b'Z', Opt::Context),
];

/// id の `longopts` と同じ順序 (省略形が複数に一致したときの候補の順に効く)。
const ID_LONG_OPTS: [LongOpt<Opt>; 9] = [
    long("context", Opt::Context),
    long("group", Opt::Group),
    long("groups", Opt::Groups),
    long("name", Opt::Name),
    long("real", Opt::Real),
    long("user", Opt::User),
    long("zero", Opt::Zero),
    long("help", Opt::Help),
    long("version", Opt::Version),
];

const GROUPS_LONG_OPTS: [LongOpt<Opt>; 2] =
    [long("help", Opt::Help), long("version", Opt::Version)];

/// SELinux が無効なシステムで `-Z` を指定したときのエラー。
pub const CONTEXT_UNSUPPORTED: &str = "--context (-Z) works only on an SELinux-enabled kernel";

/// id の引数 (プログラム名を除く) を解析する。
///
/// `selinux_enabled` は `-Z` を受け付けるか。`posixly_correct` が真なら最初のオペランド以降を
/// オペランドとして扱う。
pub fn parse_id<I>(
    args: I,
    posixly_correct: bool,
    selinux_enabled: bool,
) -> Result<Command<IdOptions>, ParseError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut o = IdOptions::default();
    for arg in Parser::new(args, &ID_SHORT_OPTS, &ID_LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(s) => o.users.push(s),
            Arg::Opt(opt, _) => match opt {
                Opt::Ignore => {}
                Opt::Context => {
                    if !selinux_enabled {
                        return Err(ParseError::Fatal(CONTEXT_UNSUPPORTED));
                    }
                    o.just_context = true;
                }
                Opt::Group => o.just_group = true,
                Opt::Groups => o.just_group_list = true,
                Opt::Name => o.use_name = true,
                Opt::Real => o.use_real = true,
                Opt::User => o.just_user = true,
                Opt::Zero => o.zero = true,
                Opt::Help => return Ok(Command::Help),
                Opt::Version => return Ok(Command::Version),
            },
        }
    }
    if !o.users.is_empty() && o.just_context {
        return Err(ParseError::Fatal(
            "cannot print security context when user specified",
        ));
    }
    let choices = [o.just_user, o.just_group, o.just_group_list, o.just_context];
    if choices.iter().filter(|&&b| b).count() > 1 {
        return Err(ParseError::Fatal(
            "cannot print \"only\" of more than one choice",
        ));
    }
    if o.default_format() && (o.use_real || o.use_name) {
        return Err(ParseError::Fatal(
            "cannot print only names or real IDs in default format",
        ));
    }
    if o.default_format() && o.zero {
        return Err(ParseError::Fatal(
            "option --zero not permitted in default format",
        ));
    }
    Ok(Command::Run(o))
}

/// groups の引数 (プログラム名を除く) を解析する。結果はユーザー名の並び。
pub fn parse_groups<I>(args: I, posixly_correct: bool) -> Result<Command<Vec<OsString>>, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let shorts: &[ShortOpt<Opt>] = &[];
    let mut users = Vec::new();
    for arg in Parser::new(args, shorts, &GROUPS_LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(s) => users.push(s),
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(_, _) => return Ok(Command::Version),
        }
    }
    Ok(Command::Run(users))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(args: &[&str]) -> Result<Command<IdOptions>, ParseError> {
        parse_id(args.iter().map(OsString::from), false, false)
    }

    fn fatal(msg: &'static str) -> Result<Command<IdOptions>, ParseError> {
        Err(ParseError::Fatal(msg))
    }

    #[test]
    fn id_options() {
        let Ok(Command::Run(o)) = id(&["-aGnrz", "root", "--", "x"]) else {
            panic!()
        };
        assert!(o.just_group_list && o.use_name && o.use_real && o.zero && !o.just_user);
        assert_eq!(o.users, ["root", "x"]);
        assert_eq!(
            id(&["--gr"]),
            Err(ParseError::Usage(UsageError(
                "option '--gr' is ambiguous; possibilities: '--group' '--groups'".into()
            )))
        );
        assert!(matches!(id(&["--group"]), Ok(Command::Run(o)) if o.just_group));
    }

    #[test]
    fn id_errors() {
        assert_eq!(id(&["-Z"]), fatal(CONTEXT_UNSUPPORTED));
        assert_eq!(id(&["--help", "-Z"]), Ok(Command::Help));
        assert_eq!(id(&["-Z", "--help"]), fatal(CONTEXT_UNSUPPORTED));
        assert_eq!(
            id(&["-ug"]),
            fatal("cannot print \"only\" of more than one choice")
        );
        assert_eq!(
            id(&["-n"]),
            fatal("cannot print only names or real IDs in default format")
        );
        assert_eq!(
            id(&["-z", "-r"]),
            fatal("cannot print only names or real IDs in default format")
        );
        assert_eq!(
            id(&["-z"]),
            fatal("option --zero not permitted in default format")
        );
        assert_eq!(
            parse_id(["-Z", "root"].map(OsString::from), false, true),
            fatal("cannot print security context when user specified")
        );
        assert!(matches!(
            parse_id(["root", "-u"].map(OsString::from), true, false),
            Ok(Command::Run(o)) if o.users == ["root", "-u"]
        ));
    }

    #[test]
    fn groups_options() {
        let run = |args: &[&str]| parse_groups(args.iter().map(OsString::from), false);
        assert_eq!(
            run(&["a", "--", "-b"]),
            Ok(Command::Run(vec!["a".into(), "-b".into()]))
        );
        assert_eq!(run(&["a", "--v"]), Ok(Command::Version));
        assert_eq!(run(&["--help", "-x"]), Ok(Command::Help));
        assert_eq!(
            run(&["-x", "--help"]),
            Err(UsageError("invalid option -- 'x'".into()))
        );
    }
}
