//! コマンドライン引数の解析 (GNU coreutils 9.4 の kill.c と同じ解釈)。
//!
//! GNU kill は `-9`・`-HUP` を「省略可能な引数を取る短いオプション `-9`・`-H`」として glibc の
//! `getopt_long` に解析させ、その位置 (`optind`) やポインタの位置で本来の意味を判断する。
//! この判断は glibc の引数の並べ替え (オペランドを後ろに回す) の途中の状態に依存するため、
//! 汎用の [`fsh_common::getopt`] ではなく、glibc の `_getopt_internal_r` を忠実に移した
//! [`Getopt`] で解析する。
//!
//! - `-SIGNAL` (`-9`・`-HUP`・`-RTMIN+1`) は最初の引数のときだけシグナルの指定になる。数字で始まる
//!   ものがそれ以外の位置にあれば、そこからを PID とみなして解析を終える (`kill -s 1 -2` の `-2` は
//!   プロセスグループ 2)。英字で始まるものは要素の先頭 (`-X…` の `X`) でなければ
//!   `invalid option -- X` になる。
//! - `-L` は `-t` と、`-n` は `-s` と同じ (どちらも GNU では説明に無い互換用のオプション)。
//! - `POSIXLY_CORRECT` があれば最初のオペランドで解析を終える (glibc の `REQUIRE_ORDER`)。

use fsh_common::quote::locale_quote_bytes;
use fsh_common::signal::operand2sig;

/// 引数解析の結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Help,
    Version,
    /// `-l`・`-t`。`operands` が `None` ならすべてのシグナルを表示する。
    List {
        table: bool,
        operands: Option<Vec<Vec<u8>>>,
    },
    /// シグナル `signum` を `pids` に送る (`pids` は 1 つ以上)。
    Send {
        signum: i32,
        pids: Vec<Vec<u8>>,
    },
}

/// 引数のエラー。メッセージ (`kill: ` の後ろ) の後に `Try 'kill --help' ...` を表示する。
#[derive(Debug, PartialEq, Eq)]
pub struct ArgError(pub Vec<u8>);

impl ArgError {
    fn one(msg: impl Into<Vec<u8>>) -> Self {
        ArgError(msg.into())
    }
}

/// 短いオプションの引数の取り方 (GNU の `short_options` の `x`・`x:`・`x::`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HasArg {
    No,
    Required,
    Optional,
}

/// `short_options` (`"0::"`〜`"9::"`、`L` を除く `"A::"`〜`"Z::"`、`"Lln:s:t"`) での `c` の扱い。
fn short_option(c: u8) -> Option<HasArg> {
    match c {
        b'L' | b'l' | b't' => Some(HasArg::No),
        b'n' | b's' => Some(HasArg::Required),
        b'0'..=b'9' | b'A'..=b'Z' => Some(HasArg::Optional),
        _ => None,
    }
}

/// 長いオプションの結果の値 (GNU の `long_options` の `val`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Long {
    List,
    Signal,
    Table,
    Help,
    Version,
}

/// GNU の `long_options` と同じ並び (省略形の曖昧さの表示はこの順)。
const LONG_OPTIONS: [(&str, bool, Long); 5] = [
    ("list", false, Long::List),
    ("signal", true, Long::Signal),
    ("table", false, Long::Table),
    ("help", false, Long::Help),
    ("version", false, Long::Version),
];

/// 引数の位置 (`argv[elem] + offset` のポインタに相当)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pos {
    elem: usize,
    offset: usize,
}

/// `getopt_long` が返したもの。
#[derive(Debug, PartialEq, Eq)]
enum Event {
    /// 短いオプション `c` と引数 (`optarg`)。
    Short(u8, Option<Pos>),
    /// 長いオプションと引数。
    Long(Long, Option<Pos>),
    /// glibc が表示するエラー (`'?'` を返す場合)。
    Error(Vec<u8>),
    /// 解析の終わり (`-1`)。
    End,
}

/// glibc の `getopt_long` (`_getopt_internal_r`) の移植。`argv[0]` を含む引数を並べ替えながら解析する。
struct Getopt {
    argv: Vec<Vec<u8>>,
    optind: usize,
    /// 解析途中の短いオプションの連結の位置 (`nextchar`)。
    nextchar: Option<Pos>,
    first_nonopt: usize,
    last_nonopt: usize,
    /// `POSIXLY_CORRECT` のとき偽 (`REQUIRE_ORDER`)、そうでなければ真 (`PERMUTE`)。
    permute: bool,
}

impl Getopt {
    fn new(argv: Vec<Vec<u8>>, posixly_correct: bool) -> Self {
        Getopt {
            argv,
            optind: 1,
            nextchar: None,
            first_nonopt: 1,
            last_nonopt: 1,
            permute: !posixly_correct,
        }
    }

    fn is_nonoption(&self, i: usize) -> bool {
        let a = &self.argv[i];
        a.first() != Some(&b'-') || a.len() == 1
    }

    /// glibc の `exchange`: `[first_nonopt, last_nonopt)` のオペランドと
    /// `[last_nonopt, optind)` のオプションを入れ替える。
    fn exchange(&mut self) {
        let (bottom, middle, top) = (self.first_nonopt, self.last_nonopt, self.optind);
        self.argv[bottom..top].rotate_left(middle - bottom);
        self.first_nonopt += top - middle;
        self.last_nonopt = top;
    }

    fn next(&mut self) -> Event {
        let argc = self.argv.len();
        let at_end = self
            .nextchar
            .is_none_or(|p| p.offset >= self.argv[p.elem].len());
        if at_end {
            self.nextchar = None;
            if self.last_nonopt > self.optind {
                self.last_nonopt = self.optind;
            }
            if self.first_nonopt > self.optind {
                self.first_nonopt = self.optind;
            }
            if self.permute {
                if self.first_nonopt != self.last_nonopt && self.last_nonopt != self.optind {
                    self.exchange();
                } else if self.last_nonopt != self.optind {
                    self.first_nonopt = self.optind;
                }
                while self.optind < argc && self.is_nonoption(self.optind) {
                    self.optind += 1;
                }
                self.last_nonopt = self.optind;
            }
            if self.optind != argc && self.argv[self.optind] == b"--" {
                self.optind += 1;
                if self.first_nonopt != self.last_nonopt && self.last_nonopt != self.optind {
                    self.exchange();
                } else if self.first_nonopt == self.last_nonopt {
                    self.first_nonopt = self.optind;
                }
                self.last_nonopt = argc;
                self.optind = argc;
            }
            if self.optind == argc {
                if self.first_nonopt != self.last_nonopt {
                    self.optind = self.first_nonopt;
                }
                return Event::End;
            }
            if self.is_nonoption(self.optind) {
                // PERMUTE ではここに来ない (オペランドは上で読み飛ばした)
                return Event::End;
            }
            if self.argv[self.optind][1] == b'-' {
                return self.long_option();
            }
            self.nextchar = Some(Pos {
                elem: self.optind,
                offset: 1,
            });
        }
        self.short_option()
    }

    fn short_option(&mut self) -> Event {
        let Some(mut pos) = self.nextchar else {
            unreachable!("next が nextchar を設定してから呼ぶ");
        };
        let elem_len = self.argv[pos.elem].len();
        let c = self.argv[pos.elem][pos.offset];
        pos.offset += 1;
        self.nextchar = Some(pos);
        let rest_empty = pos.offset >= elem_len;
        if rest_empty {
            self.optind += 1;
        }
        let Some(has_arg) = short_option(c) else {
            let mut msg = b"invalid option -- '".to_vec();
            msg.push(c);
            msg.push(b'\'');
            return Event::Error(msg);
        };
        let optarg = match has_arg {
            HasArg::No => None,
            HasArg::Optional => {
                self.nextchar = None;
                if rest_empty {
                    None
                } else {
                    self.optind += 1;
                    Some(pos)
                }
            }
            HasArg::Required => {
                self.nextchar = None;
                if !rest_empty {
                    self.optind += 1;
                    Some(pos)
                } else if self.optind == self.argv.len() {
                    let mut msg = b"option requires an argument -- '".to_vec();
                    msg.push(c);
                    msg.push(b'\'');
                    return Event::Error(msg);
                } else {
                    self.optind += 1;
                    Some(Pos {
                        elem: self.optind - 1,
                        offset: 0,
                    })
                }
            }
        };
        Event::Short(c, optarg)
    }

    /// glibc の `process_long_option` (`--` の後ろ)。
    fn long_option(&mut self) -> Event {
        let elem = self.optind;
        let arg = &self.argv[elem][2..];
        let name_end = arg.iter().position(|&b| b == b'=').unwrap_or(arg.len());
        let name = &arg[..name_end];
        let found = match LONG_OPTIONS.iter().find(|o| o.0.as_bytes() == name) {
            Some(o) => *o,
            None => {
                let mut matching = LONG_OPTIONS
                    .iter()
                    .filter(|o| o.0.as_bytes().starts_with(name));
                let Some(first) = matching.next() else {
                    let mut msg = b"unrecognized option '--".to_vec();
                    msg.extend_from_slice(arg);
                    msg.push(b'\'');
                    self.optind += 1;
                    return Event::Error(msg);
                };
                // 引数の有無と値がすべて同じ別名は無いので、2 つ目の候補があれば曖昧
                if matching.next().is_some() {
                    let mut msg = b"option '--".to_vec();
                    msg.extend_from_slice(arg);
                    msg.extend_from_slice(b"' is ambiguous; possibilities:");
                    for o in LONG_OPTIONS
                        .iter()
                        .filter(|o| o.0.as_bytes().starts_with(name))
                    {
                        msg.extend_from_slice(format!(" '--{}'", o.0).as_bytes());
                    }
                    self.optind += 1;
                    return Event::Error(msg);
                }
                *first
            }
        };
        let (long_name, has_arg, id) = found;
        self.optind += 1;
        let optarg = if name_end < arg.len() {
            if !has_arg {
                return Event::Error(
                    format!("option '--{long_name}' doesn't allow an argument").into_bytes(),
                );
            }
            Some(Pos {
                elem,
                offset: 2 + name_end + 1,
            })
        } else if has_arg {
            if self.optind < self.argv.len() {
                self.optind += 1;
                Some(Pos {
                    elem: self.optind - 1,
                    offset: 0,
                })
            } else {
                return Event::Error(
                    format!("option '--{long_name}' requires an argument").into_bytes(),
                );
            }
        } else {
            None
        };
        Event::Long(id, optarg)
    }

    fn arg_at(&self, p: Pos) -> &[u8] {
        &self.argv[p.elem][p.offset..]
    }
}

/// シグナルの指定 (GNU の `operand2sig`)。不正なら `'X': invalid signal`。
fn parse_signal(s: &[u8], utf8: bool) -> Result<i32, ArgError> {
    operand2sig(s)
        .ok_or_else(|| ArgError::one(format!("{}: invalid signal", locale_quote_bytes(s, utf8))))
}

/// 引数 (プログラム名を除く) を解析する。
///
/// `posixly_correct` が真なら最初のオペランドで解析を終える。`utf8` はエラーメッセージの
/// 引用符 ('…' / ‘…’) を決める。
pub fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, ArgError>
where
    I: IntoIterator<Item = Vec<u8>>,
{
    let argv: Vec<Vec<u8>> = std::iter::once(b"kill".to_vec()).chain(args).collect();
    let mut g = Getopt::new(argv, posixly_correct);
    let mut list = false;
    let mut table = false;
    let mut signum: Option<i32> = None;

    loop {
        let (c, optarg) = match g.next() {
            Event::End => break,
            Event::Error(msg) => return Err(ArgError(msg)),
            Event::Long(Long::Help, _) => return Ok(Command::Help),
            Event::Long(Long::Version, _) => return Ok(Command::Version),
            Event::Long(Long::List, _) => (b'l', None),
            Event::Long(Long::Table, _) => (b't', None),
            Event::Long(Long::Signal, arg) => (b's', arg),
            Event::Short(c, arg) => (c, arg),
        };
        match c {
            b'0'..=b'9' | b'A'..=b'Z' if c != b'L' => {
                if c.is_ascii_digit() && g.optind != 2 {
                    // 2 つ目以降の引数の `-N` は (負の) PID
                    g.optind -= 1;
                    break;
                }
                // オプションの文字が要素の先頭 (`argv[optind - 1] + 1`) にあるときだけ
                // シグナルの指定。引数が無ければ要素の末尾を指す
                let elem = g.optind - 1;
                let offset = optarg.map_or(g.argv[elem].len(), |p| p.offset);
                if offset != 2 {
                    return Err(ArgError::one(format!(
                        "invalid option -- {}",
                        char::from(c)
                    )));
                }
                set_signal(&mut signum, &g.argv[elem][1..], utf8)?;
            }
            b'n' | b's' => {
                let Some(p) = optarg else {
                    unreachable!("-n・-s は引数を必ず取る");
                };
                set_signal(&mut signum, g.arg_at(p), utf8)?;
            }
            b'L' | b't' | b'l' => {
                if c != b'l' {
                    table = true;
                }
                if list {
                    return Err(ArgError::one("multiple -l or -t options specified"));
                }
                list = true;
            }
            _ => unreachable!("short_option が受け付けた文字だけが来る"),
        }
    }

    let operands = g.argv.split_off(g.optind.min(g.argv.len()));
    match signum {
        Some(_) if list => Err(ArgError::one("cannot combine signal with -l or -t")),
        _ if list => Ok(Command::List {
            table,
            operands: (!operands.is_empty()).then_some(operands),
        }),
        _ if operands.is_empty() => Err(ArgError::one("no process ID specified")),
        signum => Ok(Command::Send {
            signum: signum.unwrap_or(SIGTERM),
            pids: operands,
        }),
    }
}

/// SIGTERM の番号 (Windows の MSVC の `signal.h` でも 15)。
const SIGTERM: i32 = 15;

/// `-s`・`-n`・`-SIGNAL` の値を設定する。2 回目なら `multiple signals specified`。
fn set_signal(signum: &mut Option<i32>, s: &[u8], utf8: bool) -> Result<(), ArgError> {
    if signum.is_some() {
        return Err(ArgError::one(format!(
            "{}: multiple signals specified",
            locale_quote_bytes(s, utf8)
        )));
    }
    *signum = Some(parse_signal(s, utf8)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_env(args: &[&str], posixly_correct: bool) -> Result<Command, ArgError> {
        parse(
            args.iter().map(|s| s.as_bytes().to_vec()),
            posixly_correct,
            false,
        )
    }

    fn run(args: &[&str]) -> Result<Command, ArgError> {
        run_env(args, false)
    }

    fn send(signum: i32, pids: &[&str]) -> Result<Command, ArgError> {
        Ok(Command::Send {
            signum,
            pids: pids.iter().map(|s| s.as_bytes().to_vec()).collect(),
        })
    }

    fn list(table: bool, operands: Option<&[&str]>) -> Result<Command, ArgError> {
        Ok(Command::List {
            table,
            operands: operands.map(|o| o.iter().map(|s| s.as_bytes().to_vec()).collect()),
        })
    }

    fn error(args: &[&str]) -> String {
        String::from_utf8_lossy(&run(args).unwrap_err().0).into_owned()
    }

    #[test]
    fn signals() {
        assert_eq!(run(&["1"]), send(15, &["1"]));
        // INT (2)・TERM (15)・0 は全ターゲット (Windows の MSVC の表を含む) で同じ番号
        assert_eq!(run(&["-2", "1", "2"]), send(2, &["1", "2"]));
        assert_eq!(run(&["-INT", "1"]), send(2, &["1"]));
        assert_eq!(run(&["-SIGTERM", "1"]), send(15, &["1"]));
        assert_eq!(run(&["-s", "int", "1"]), send(2, &["1"]));
        assert_eq!(run(&["-sINT", "1"]), send(2, &["1"]));
        assert_eq!(run(&["-n", "2", "1"]), send(2, &["1"]));
        assert_eq!(run(&["--signal=2", "1"]), send(2, &["1"]));
        assert_eq!(run(&["--sig", "2", "1"]), send(2, &["1"]));
        assert_eq!(run(&["-0", "1"]), send(0, &["1"]));
        assert_eq!(run(&["-130", "1"]), send(2, &["1"]));
        assert_eq!(run(&["--", "1"]), send(15, &["1"]));
        // オプションはオペランドの後ろにあってもよい
        assert_eq!(run(&["1", "-s", "15", "2"]), send(15, &["1", "2"]));
    }

    #[cfg(unix)]
    #[test]
    fn unix_signals() {
        assert_eq!(run(&["-9", "1", "2"]), send(9, &["1", "2"]));
        assert_eq!(run(&["-HUP", "1"]), send(1, &["1"]));
        assert_eq!(run(&["-SIGKILL", "1"]), send(9, &["1"]));
        assert_eq!(run(&["-1", "-2"]), send(1, &["-2"]));
        assert_eq!(error(&["-9", "-l"]), "cannot combine signal with -l or -t");
        assert_eq!(
            error(&["-9", "-s", "1", "2"]),
            "'1': multiple signals specified"
        );
    }

    #[test]
    fn negative_pids() {
        // 2 つ目以降の引数の `-N` からは PID
        assert_eq!(run(&["-s", "15", "-2", "3"]), send(15, &["-2", "3"]));
        assert_eq!(run(&["-2", "-3"]), send(2, &["-3"]));
        assert_eq!(run(&["--", "-2"]), send(15, &["-2"]));
        // 並べ替えの途中で止めるので、前のオペランドは捨てられる (GNU と同じ)
        assert_eq!(run(&["3", "-2"]), send(15, &["-2"]));
        assert_eq!(run(&["3", "-s", "2", "-2", "4"]), send(2, &["-2", "4"]));
        // POSIXLY_CORRECT では最初のオペランドで止まる
        assert_eq!(run_env(&["3", "-2"], true), send(15, &["3", "-2"]));
    }

    #[test]
    fn lists() {
        assert_eq!(run(&["-l"]), list(false, None));
        assert_eq!(
            run(&["--list", "9", "HUP"]),
            list(false, Some(&["9", "HUP"]))
        );
        assert_eq!(run(&["-t"]), list(true, None));
        assert_eq!(run(&["-L", "1"]), list(true, Some(&["1"])));
        assert_eq!(run(&["--tab"]), list(true, None));
        assert_eq!(run(&["1", "-l"]), list(false, Some(&["1"])));
        assert_eq!(run(&["-l", "-9"]), list(false, Some(&["-9"])));
        assert_eq!(run(&["-l", "--", "-9"]), list(false, Some(&["-9"])));
    }

    #[test]
    fn errors() {
        assert_eq!(error(&[]), "no process ID specified");
        assert_eq!(error(&["-15"]), "no process ID specified");
        assert_eq!(error(&["-l", "-t"]), "multiple -l or -t options specified");
        assert_eq!(error(&["-2", "-l"]), "cannot combine signal with -l or -t");
        assert_eq!(
            error(&["-l", "-INT"]),
            "cannot combine signal with -l or -t"
        );
        assert_eq!(
            error(&["-2", "-s", "15", "2"]),
            "'15': multiple signals specified"
        );
        assert_eq!(error(&["-s", "FOO", "1"]), "'FOO': invalid signal");
        assert_eq!(error(&["-FOO", "1"]), "'FOO': invalid signal");
        assert_eq!(error(&["-9x", "1"]), "'9x': invalid signal");
        assert_eq!(error(&["-l9"]), "invalid option -- 9");
        assert_eq!(error(&["-lHUP"]), "invalid option -- H");
        assert_eq!(error(&["-a"]), "invalid option -- 'a'");
        assert_eq!(error(&["-s"]), "option requires an argument -- 's'");
        assert_eq!(
            error(&["--signal"]),
            "option '--signal' requires an argument"
        );
        assert_eq!(
            error(&["--list=1"]),
            "option '--list' doesn't allow an argument"
        );
        assert_eq!(error(&["--foo=1"]), "unrecognized option '--foo=1'");
        assert_eq!(
            error(&["--=1"]),
            "option '--=1' is ambiguous; possibilities: '--list' '--signal' '--table' \
             '--help' '--version'"
        );
        assert_eq!(run(&["--help", "-a"]), Ok(Command::Help));
        assert_eq!(run(&["--v"]), Ok(Command::Version));
    }
}
