//! `users`: ログインしているユーザーの名前を並べて表示する (GNU coreutils 9.4 の `users.c`)。

use std::ffi::{OsStr, OsString};

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;

use crate::utmp;
use crate::Stdout;

const PROG: &str = "users";

fn help() -> String {
    format!(
        "\
Usage: users [OPTION]... [FILE]
Output who is currently logged in according to FILE.
If FILE is not specified, use {}.  {} as FILE is common.

{}{}",
        utmp::UTMP_FILE,
        utmp::WTMP_FILE,
        crate::HELP_VERSION,
        crate::HELP_FOOTER
    )
}

#[derive(Debug, PartialEq, Eq)]
enum Command {
    /// 読むファイル (`None` は既定のファイル)。
    Run(Option<OsString>),
    Help,
    Version,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Help,
    Version,
}

const LONG_OPTS: [LongOpt<Opt>; 2] = [
    LongOpt {
        name: "help",
        has_arg: HasArg::No,
        id: Opt::Help,
    },
    LongOpt {
        name: "version",
        has_arg: HasArg::No,
        id: Opt::Version,
    },
];

/// 引数を解析する (GNU の `parse_gnu_standard_options_only`)。
///
/// `getopt_long` を 1 回だけ呼ぶので、最初に現れたオプションで結果が決まる。
fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let shorts: &[ShortOpt<Opt>] = &[];
    let mut operands = Vec::new();
    for arg in Parser::new(args, shorts, &LONG_OPTS, posixly_correct) {
        match arg? {
            Arg::Operand(s) => operands.push(s),
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
        }
    }
    match operands.len() {
        0 => Ok(Command::Run(None)),
        1 => Ok(Command::Run(operands.pop())),
        _ => Err(UsageError(format!(
            "extra operand {}",
            locale_quote_bytes(&osstr::to_bytes(&operands[1]), utf8)
        ))),
    }
}

/// users のコマンド本体。終了コードを返す。
pub fn run_users() -> i32 {
    let (posixly_correct, args) = crate::start();
    match parse(args, posixly_correct, crate::utf8_locale()) {
        Ok(Command::Help) => crate::print_text(PROG, help().as_bytes()),
        Ok(Command::Version) => crate::print_text(PROG, crate::version_text(PROG).as_bytes()),
        Ok(Command::Run(file)) => {
            let (name, options) = match &file {
                None => (OsStr::new(utmp::UTMP_FILE), utmp::CHECK_PIDS),
                Some(f) => (f.as_os_str(), 0),
            };
            let mut buf = Vec::new();
            let Ok(entries) = utmp::read_utmp(name, &mut buf, options | utmp::USER_PROCESS_ONLY)
            else {
                return crate::no_memory(PROG);
            };
            let mut names: Vec<&[u8]> = entries
                .iter()
                .filter(|u| u.is_user_process())
                .map(|u| u.trimmed_name())
                .collect();
            // GNU は strcmp で並べ替える (バイト順)
            names.sort_unstable();
            let mut out = Stdout::new(PROG);
            let mut line = Vec::new();
            for (i, name) in names.iter().enumerate() {
                line.extend_from_slice(name);
                line.push(if i + 1 < names.len() { b' ' } else { b'\n' });
                if line.len() >= fsh_common::OUT_BUF_SIZE {
                    out.write(&line);
                    line.clear();
                }
            }
            out.write(&line);
            out.close()
        }
        Err(e) => crate::usage_error(PROG, &e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str], posixly_correct: bool) -> Result<Command, UsageError> {
        parse(args.iter().map(OsString::from), posixly_correct, false)
    }

    #[test]
    fn operands() {
        assert_eq!(run(&[], false), Ok(Command::Run(None)));
        assert_eq!(run(&["f"], false), Ok(Command::Run(Some("f".into()))));
        assert_eq!(run(&["--", "-"], false), Ok(Command::Run(Some("-".into()))));
        assert_eq!(
            run(&["a", "b", "c"], false),
            Err(UsageError("extra operand 'b'".into()))
        );
    }

    #[test]
    fn options() {
        assert_eq!(run(&["a", "--help"], false), Ok(Command::Help));
        assert_eq!(
            run(&["a", "--help"], true),
            Err(UsageError("extra operand '--help'".into()))
        );
        assert_eq!(run(&["--v"], false), Ok(Command::Version));
        assert_eq!(
            run(&["-q"], false),
            Err(UsageError("invalid option -- 'q'".into()))
        );
    }
}
