//! コマンドライン引数の解析 (GNU coreutils 9.4 の stdbuf.c と同じ解釈)。
//!
//! GNU の短いオプションは `"+i:o:e:"`。`+` で始まるため、`POSIXLY_CORRECT` に関わらず
//! 最初のオペランド以降はすべてオペランド (COMMAND と ARG) になる。
//! MODE は指定されたときにすぐ検査するので、エラーは引数の順に最初のものが表示される
//! (`stdbuf -oX --help` は `invalid mode`、`stdbuf --help -oX` はヘルプ)。

use std::ffi::OsString;

use fsh_common::ctype::is_space;
use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt};
use fsh_common::osstr;
use fsh_common::xstrtol::{xstrtoumax, Status, EOVERFLOW_MESSAGE, ERANGE_MESSAGE};

/// 1 つのストリームのバッファリングの指定。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// `L`: 行ごと。
    Line,
    /// バイト数 (0 ならバッファリングしない)。
    Size(u64),
}

impl Mode {
    /// libstdbuf に渡す環境変数の値 (`L` か 10 進数)。
    #[cfg_attr(
        not(unix),
        expect(dead_code, reason = "Unix 以外ではコマンドを実行しない")
    )]
    pub fn env_value(self) -> String {
        match self {
            Mode::Line => "L".to_owned(),
            Mode::Size(n) => n.to_string(),
        }
    }
}

/// 解析済みのオプション。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// 標準入力・標準出力・標準エラー (fd の順) の指定。
    pub modes: [Option<Mode>; 3],
    /// COMMAND と ARG。
    pub command: Vec<OsString>,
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
pub enum Error {
    /// `stdbuf: ` に続けて表示し、`Try 'stdbuf --help' ...` を続ける。
    Usage(String),
    /// `stdbuf: ` に続けて表示するだけのエラー (`invalid mode`)。
    Fatal(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    /// `-i` / `-o` / `-e` (値は fd の番号)。
    Stream(usize),
    Help,
    Version,
}

const SHORT_OPTS: [ShortOpt<Opt>; 3] = [
    ShortOpt {
        ch: b'i',
        has_arg: HasArg::Required,
        id: Opt::Stream(0),
    },
    ShortOpt {
        ch: b'o',
        has_arg: HasArg::Required,
        id: Opt::Stream(1),
    },
    ShortOpt {
        ch: b'e',
        has_arg: HasArg::Required,
        id: Opt::Stream(2),
    },
];

const LONG_OPTS: [LongOpt<Opt>; 5] = [
    LongOpt {
        name: "input",
        has_arg: HasArg::Required,
        id: Opt::Stream(0),
    },
    LongOpt {
        name: "output",
        has_arg: HasArg::Required,
        id: Opt::Stream(1),
    },
    LongOpt {
        name: "error",
        has_arg: HasArg::Required,
        id: Opt::Stream(2),
    },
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

/// MODE の大きさの接尾辞 (GNU の `"EGkKMPQRTYZ0"`。`0` は `B`・`iB` 等の 2 文字目を許す)。
const SUFFIXES: &str = "EGkKMPQRTYZ0";

/// 引数 (プログラム名を除く) を解析する。`utf8` はメッセージの引用符の選択に使う。
pub fn parse<I>(args: I, utf8: bool) -> Result<Command, Error>
where
    I: IntoIterator<Item = OsString>,
{
    let mut opts = Options::default();
    // GNU の "+" と同じく、最初のオペランド以降はすべてオペランドにする
    let parser = Parser::new(args, &SHORT_OPTS, &LONG_OPTS, true);
    for arg in parser {
        match arg.map_err(|e| Error::Usage(e.0))? {
            Arg::Opt(Opt::Stream(fd), value) => {
                let value = osstr::to_bytes(&value.unwrap_or_default()).into_owned();
                opts.modes[fd] = Some(parse_mode(fd, &value, utf8)?);
            }
            Arg::Opt(Opt::Help, _) => return Ok(Command::Help),
            Arg::Opt(Opt::Version, _) => return Ok(Command::Version),
            Arg::Operand(a) => opts.command.push(a),
        }
    }
    Ok(Command::Run(opts))
}

/// fd `fd` の MODE を検査する (GNU の `main` の `case 'i'/'o'/'e'` と `parse_size`)。
fn parse_mode(fd: usize, value: &[u8], utf8: bool) -> Result<Mode, Error> {
    // C 文字列と同じく NUL 以降は無視し、先頭の空白 (C ロケールの isspace) を読み飛ばす
    let value = value.split(|&b| b == 0).next().unwrap_or_default();
    let start = value.iter().take_while(|&&b| is_space(b)).count();
    let value = &value[start..];
    if fd == 0 && value.first() == Some(&b'L') {
        // `-oL` と同じ意味を期待しそうな `-iL` は、紛らわしいのでエラーにする
        return Err(Error::Usage("line buffering stdin is meaningless".into()));
    }
    if value == b"L" {
        return Ok(Mode::Line);
    }
    let r = xstrtoumax(value, Some(SUFFIXES));
    // 32 ビットのターゲットでは size_t に収まらない値もあふれ (GNU の `SIZE_MAX < tmp_size`)
    let status = match r.status {
        Status::Ok if usize::try_from(r.value).is_err() => Status::Overflow,
        s => s,
    };
    // あふれなら EOVERFLOW。それ以外のエラーでは gnulib が残した errno (数字列が
    // あふれていれば strtoumax の ERANGE) を表示する
    let errno = match status {
        Status::Ok => return Ok(Mode::Size(r.value)),
        Status::Overflow => Some(EOVERFLOW_MESSAGE),
        _ if r.digits_overflow => Some(ERANGE_MESSAGE),
        _ => None,
    };
    let mut msg = format!(
        "invalid mode {}",
        fsh_common::quote::locale_quote_bytes(value, utf8)
    );
    if let Some(e) = errno {
        msg.push_str(": ");
        msg.push_str(e);
    }
    Err(Error::Fatal(msg))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, Error> {
        parse(args.iter().map(OsString::from), false)
    }

    fn opts(modes: [Option<Mode>; 3], command: &[&str]) -> Result<Command, Error> {
        Ok(Command::Run(Options {
            modes,
            command: command.iter().map(OsString::from).collect(),
        }))
    }

    fn fatal(msg: &str) -> Result<Command, Error> {
        Err(Error::Fatal(msg.into()))
    }

    #[test]
    fn modes() {
        use Mode::{Line, Size};
        assert_eq!(
            run(&["-oL", "-e0", "-i", "4K", "cmd", "-o1"]),
            opts(
                [Some(Size(4096)), Some(Line), Some(Size(0))],
                &["cmd", "-o1"]
            )
        );
        assert_eq!(
            run(&["--output= L", "--err=1KB", "-o", "1MiB", "x"]),
            opts([None, Some(Size(1 << 20)), Some(Size(1000))], &["x"])
        );
        assert_eq!(
            run(&["-o", " +5", "x"]),
            opts([None, Some(Size(5)), None], &["x"])
        );
        assert_eq!(
            run(&["-oK", "x"]),
            opts([None, Some(Size(1024)), None], &["x"])
        );
        assert_eq!(
            run(&["-o0K", "x"]),
            opts([None, Some(Size(0)), None], &["x"])
        );
        // size_t に収まる値だけを受け付ける
        if usize::BITS == 64 {
            assert_eq!(
                run(&["-o15E", "x"]),
                opts([None, Some(Size(15 << 60)), None], &["x"])
            );
        } else {
            assert_eq!(
                run(&["-o4G", "x"]),
                fatal("invalid mode '4G': Value too large for defined data type")
            );
            assert_eq!(
                run(&["-o4294967295", "x"]),
                opts([None, Some(Size(u32::MAX.into())), None], &["x"])
            );
        }
        assert_eq!(run(&["--", "-oL"]), opts([None; 3], &["-oL"]));
        assert_eq!(run(&[]), opts([None; 3], &[]));
    }

    #[test]
    fn invalid_modes() {
        assert_eq!(run(&["-oX"]), fatal("invalid mode 'X'"));
        assert_eq!(run(&["-o", ""]), fatal("invalid mode ''"));
        assert_eq!(run(&["-o", "  "]), fatal("invalid mode ''"));
        assert_eq!(run(&["-o-1"]), fatal("invalid mode '-1'"));
        assert_eq!(run(&["-oLx"]), fatal("invalid mode 'Lx'"));
        assert_eq!(run(&["-o1b"]), fatal("invalid mode '1b'"));
        assert_eq!(run(&["-o1QX"]), fatal("invalid mode '1QX'"));
        assert_eq!(
            run(&["-o16E"]),
            fatal("invalid mode '16E': Value too large for defined data type")
        );
        assert_eq!(
            run(&["-o99999999999999999999X"]),
            fatal("invalid mode '99999999999999999999X': Numerical result out of range")
        );
        assert_eq!(
            run(&["-iL"]),
            Err(Error::Usage("line buffering stdin is meaningless".into()))
        );
        assert_eq!(
            run(&["-i", " Lx"]),
            Err(Error::Usage("line buffering stdin is meaningless".into()))
        );
        // 最初のエラーで止まる
        assert_eq!(run(&["-oX", "--help"]), fatal("invalid mode 'X'"));
        assert_eq!(run(&["--help", "-oX"]), Ok(Command::Help));
        assert_eq!(run(&["--vers", "--foo"]), Ok(Command::Version));
    }

    #[test]
    fn usage_errors() {
        let usage = |m: &str| Err(Error::Usage(m.into()));
        assert_eq!(run(&["-o"]), usage("option requires an argument -- 'o'"));
        assert_eq!(run(&["-x"]), usage("invalid option -- 'x'"));
        assert_eq!(run(&["--foo"]), usage("unrecognized option '--foo'"));
        assert_eq!(
            run(&["--e"]),
            usage("option '--error' requires an argument")
        );
    }
}
