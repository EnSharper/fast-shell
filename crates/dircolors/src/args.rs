//! コマンドライン引数の解析 (GNU coreutils 9.4 の dircolors.c と同じ解釈)。

use std::ffi::OsString;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;

/// 出力するシェルの構文。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Syntax {
    /// Bourne shell (`-b`)。
    Bourne,
    /// C shell (`-c`)。
    C,
}

/// 何を出力するか。
#[derive(Debug, PartialEq, Eq)]
pub enum Mode {
    /// 組み込みの既定のデータベースを出力する (`-p`)。
    PrintDatabase,
    /// `LS_COLORS` を設定するシェルのコード。`None` なら `SHELL` から推定する。
    Shell(Option<Syntax>),
    /// 色を付けた一覧 (`--print-ls-colors`)。
    LsColors,
}

/// 解析済みのオプション。
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    pub mode: Mode,
    /// 読むファイル (`-` は標準入力)。`None` なら組み込みのデータベース。
    pub file: Option<OsString>,
}

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Run(Options),
    Help,
    Version,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Bourne,
    CShell,
    PrintDatabase,
    PrintLsColors,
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

/// GNU の `"bcp"`。
const SHORT_OPTS: [ShortOpt<Opt>; 3] = [
    short(b'b', Opt::Bourne),
    short(b'c', Opt::CShell),
    short(b'p', Opt::PrintDatabase),
];

/// GNU と同じ並び (省略形が曖昧なときの候補の表示順になる)。
const LONG_OPTS: [LongOpt<Opt>; 8] = [
    long("bourne-shell", Opt::Bourne),
    long("sh", Opt::Bourne),
    long("csh", Opt::CShell),
    long("c-shell", Opt::CShell),
    long("print-database", Opt::PrintDatabase),
    long("print-ls-colors", Opt::PrintLsColors),
    long("help", Opt::Help),
    long("version", Opt::Version),
];

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら最初のオペランド以降をすべてオペランドとして扱う。
/// `utf8` は `extra operand` のメッセージの引用符 ('…' / ‘…’) を決める。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut syntax = None;
    let mut print_database = false;
    let mut print_ls_colors = false;
    let mut operands = Vec::new();
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(name) => operands.push(name),
            Arg::Opt(Opt::Bourne, _) => syntax = Some(Syntax::Bourne),
            Arg::Opt(Opt::CShell, _) => syntax = Some(Syntax::C),
            Arg::Opt(Opt::PrintDatabase, _) => print_database = true,
            Arg::Opt(Opt::PrintLsColors, _) => print_ls_colors = true,
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }

    // シェルの構文を選ぶオプションと、シェルの構文でない出力は同時に指定できない
    if (print_database || print_ls_colors) && syntax.is_some() {
        return Err(UsageError(
            "the options to output non shell syntax,\n\
             and to select a shell syntax are mutually exclusive"
                .into(),
        ));
    }
    if print_database && print_ls_colors {
        return Err(UsageError(
            "options --print-database and --print-ls-colors are mutually exclusive".into(),
        ));
    }
    // `-p` ならオペランドは取らず、それ以外ならファイルを 1 つまで取る
    let max_operands = usize::from(!print_database);
    if let Some(extra) = operands.get(max_operands) {
        let mut msg = format!(
            "extra operand {}",
            locale_quote_bytes(&osstr::to_bytes(extra), utf8)
        );
        if print_database {
            msg.push_str("\nfile operands cannot be combined with --print-database (-p)");
        }
        return Err(UsageError(msg));
    }

    let mode = if print_database {
        Mode::PrintDatabase
    } else if print_ls_colors {
        Mode::LsColors
    } else {
        Mode::Shell(syntax)
    };
    Ok(Command::Run(Options {
        mode,
        file: operands.into_iter().next(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> Result<Command, UsageError> {
        parse(args.iter().map(OsString::from), false, false)
    }

    fn run(mode: Mode, file: Option<&str>) -> Result<Command, UsageError> {
        Ok(Command::Run(Options {
            mode,
            file: file.map(OsString::from),
        }))
    }

    #[test]
    fn modes() {
        assert_eq!(p(&[]), run(Mode::Shell(None), None));
        assert_eq!(
            p(&["-b", "f"]),
            run(Mode::Shell(Some(Syntax::Bourne)), Some("f"))
        );
        assert_eq!(p(&["-bc"]), run(Mode::Shell(Some(Syntax::C)), None));
        assert_eq!(
            p(&["--c-s", "-"]),
            run(Mode::Shell(Some(Syntax::C)), Some("-"))
        );
        assert_eq!(p(&["-p"]), run(Mode::PrintDatabase, None));
        assert_eq!(p(&["--print-l", "x"]), run(Mode::LsColors, Some("x")));
    }

    #[test]
    fn errors() {
        assert!(p(&["-p", "-b"])
            .unwrap_err()
            .0
            .contains("mutually exclusive"));
        assert_eq!(
            p(&["-p", "--print-ls-colors"]).unwrap_err().0,
            "options --print-database and --print-ls-colors are mutually exclusive"
        );
        assert_eq!(p(&["a", "b"]).unwrap_err().0, "extra operand 'b'");
        assert_eq!(
            p(&["-p", "a"]).unwrap_err().0,
            "extra operand 'a'\nfile operands cannot be combined with --print-database (-p)"
        );
    }
}
