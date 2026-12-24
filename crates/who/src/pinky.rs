//! `pinky`: 軽量な finger。ユーザーの情報を表示する (GNU coreutils 9.4 の `pinky.c`)。

use std::collections::TryReserveError;
use std::ffi::{OsStr, OsString};
use std::io::Read;

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;

use crate::utmp::{self, Utmp};
use crate::{sys, Stdout, TimeFormat};

const PROG: &str = "pinky";

fn help() -> String {
    format!(
        "\
Usage: pinky [OPTION]... [USER]...

  -l              produce long format output for the specified USERs
  -b              omit the user's home directory and shell in long format
  -h              omit the user's project file in long format
  -p              omit the user's plan file in long format
  -s              do short format output, this is the default
  -f              omit the line of column headings in short format
  -w              omit the user's full name in short format
  -i              omit the user's full name and remote host in short format
  -q              omit the user's full name, remote host and idle time
                  in short format
{}
A lightweight 'finger' program;  print user information.
The utmp file will be {}.
{}",
        crate::HELP_VERSION,
        utmp::UTMP_FILE,
        crate::HELP_FOOTER
    )
}

/// オプション (GNU の `pinky.c` の大域変数)。
#[derive(Clone, Debug, PartialEq, Eq)]
struct Options {
    include_idle: bool,
    include_heading: bool,
    include_fullname: bool,
    include_project: bool,
    include_plan: bool,
    include_home_and_shell: bool,
    do_short_format: bool,
    include_where: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            include_idle: true,
            include_heading: true,
            include_fullname: true,
            include_project: true,
            include_plan: true,
            include_home_and_shell: true,
            do_short_format: true,
            include_where: true,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Run(Options, Vec<OsString>),
    Help,
    Version,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Short,
    NoHeading,
    NoFullName,
    NoFullNameWhere,
    Quick,
    NoHomeShell,
    NoProject,
    Long,
    NoPlan,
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

/// GNU の `"sfwiqbhlp"`。
const SHORT_OPTS: [ShortOpt<Opt>; 9] = [
    short(b's', Opt::Short),
    short(b'f', Opt::NoHeading),
    short(b'w', Opt::NoFullName),
    short(b'i', Opt::NoFullNameWhere),
    short(b'q', Opt::Quick),
    short(b'b', Opt::NoHomeShell),
    short(b'h', Opt::NoProject),
    short(b'l', Opt::Long),
    short(b'p', Opt::NoPlan),
];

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

/// 引数 (プログラム名を除く) を解析する。
fn parse<I>(args: I, posixly_correct: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut o = Options::default();
    let mut names = Vec::new();
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        let opt = match arg? {
            Arg::Operand(s) => {
                names.push(s);
                continue;
            }
            Arg::Opt(opt, _) => opt,
        };
        match opt {
            Opt::Short => o.do_short_format = true,
            Opt::Long => o.do_short_format = false,
            Opt::NoHeading => o.include_heading = false,
            Opt::NoFullName => o.include_fullname = false,
            Opt::NoFullNameWhere => {
                o.include_fullname = false;
                o.include_where = false;
            }
            Opt::Quick => {
                o.include_fullname = false;
                o.include_where = false;
                o.include_idle = false;
            }
            Opt::NoProject => o.include_project = false,
            Opt::NoPlan => o.include_plan = false,
            Opt::NoHomeShell => o.include_home_and_shell = false,
            Opt::Help => return Ok(Command::Help),
            Opt::Version => return Ok(Command::Version),
        }
    }
    if !o.do_short_format && names.is_empty() {
        return Err(UsageError(
            "no username specified; at least one must be specified when using -l".into(),
        ));
    }
    Ok(Command::Run(o, names))
}

/// pinky のコマンド本体。終了コードを返す。
pub fn run_pinky() -> i32 {
    let (posixly_correct, args) = crate::start();
    match parse(args, posixly_correct) {
        Ok(Command::Help) => crate::print_text(PROG, help().as_bytes()),
        Ok(Command::Version) => crate::print_text(PROG, crate::version_text(PROG).as_bytes()),
        Ok(Command::Run(o, names)) => {
            let names: Vec<Vec<u8>> = names
                .iter()
                .map(|n| osstr::to_bytes(n).into_owned())
                .collect();
            let mut pinky = Pinky {
                o: &o,
                out: Stdout::new(PROG),
                now: None,
            };
            if o.do_short_format {
                if pinky.short_pinky(&names).is_err() {
                    return crate::no_memory(PROG);
                }
            } else {
                for name in &names {
                    pinky.print_long_entry(name);
                }
            }
            pinky.out.close()
        }
        Err(e) => crate::usage_error(PROG, &e),
    }
}

/// `gecos` の名前の部分 (最初の `,` の手前) の `&` をユーザー名 (先頭を大文字にする) に
/// 置き換える (GNU の `create_fullname`)。
fn create_fullname(gecos: &[u8], user: &[u8]) -> Vec<u8> {
    let gecos = match gecos.iter().position(|&b| b == b',') {
        Some(i) => &gecos[..i],
        None => gecos,
    };
    let mut r = Vec::with_capacity(gecos.len());
    for &c in gecos {
        if c == b'&' {
            if let Some((&first, rest)) = user.split_first() {
                r.push(first.to_ascii_uppercase());
                r.extend_from_slice(rest);
            }
        } else {
            r.push(c);
        }
    }
    r
}

struct Pinky<'a> {
    o: &'a Options,
    out: Stdout,
    /// 最初にアイドル時間を求めたときの現在時刻。
    now: Option<i64>,
}

impl Pinky<'_> {
    /// アイドル時間 (GNU の `idle_string`)。1 分未満は空白、1 日以上は日数。
    fn idle_string(&mut self, when: i64) -> Vec<u8> {
        let now = *self.now.get_or_insert_with(sys::now);
        let secs = now.wrapping_sub(when);
        if secs < 60 {
            b"     ".to_vec()
        } else if secs < 24 * 60 * 60 {
            format!("{:02}:{:02}", secs / 3600, secs % 3600 / 60).into_bytes()
        } else {
            format!("{}d", secs / (24 * 60 * 60)).into_bytes()
        }
    }

    fn print_heading(&mut self, time_format: TimeFormat) {
        let mut b = Vec::new();
        crate::pad_right(&mut b, b"Login", 8);
        if self.o.include_fullname {
            b.push(b' ');
            crate::pad_right(&mut b, b"Name", 19);
        }
        b.push(b' ');
        crate::pad_right(&mut b, b" TTY", 9);
        if self.o.include_idle {
            b.push(b' ');
            crate::pad_right(&mut b, b"Idle", 6);
        }
        b.push(b' ');
        crate::pad_right(&mut b, b"When", time_format.width());
        if self.o.include_where {
            b.extend_from_slice(b" Where");
        }
        b.push(b'\n');
        self.out.write(&b);
    }

    /// GNU の `print_entry`。
    fn print_entry(&mut self, ut: &Utmp<'_>, time_format: TimeFormat) {
        let st = sys::tty_stat(crate::device_name(&ut.line));
        let mesg = match st {
            Some(s) if s.group_writable => b' ',
            Some(_) => b'*',
            None => b'?',
        };
        let last_change = st.map_or(0, |s| s.atime);

        let mut b = Vec::with_capacity(96);
        crate::pad_right(&mut b, &ut.user, 8);
        if self.o.include_fullname {
            b.push(b' ');
            match sys::getpwnam(&ut.user) {
                None => crate::pad_left(&mut b, b"        ???", 19),
                Some(pw) => {
                    let mut name = create_fullname(&pw.gecos, &pw.name);
                    // `%-19.19s`: 19 バイトで切る
                    name.truncate(19);
                    crate::pad_right(&mut b, &name, 19);
                }
            }
        }
        b.push(b' ');
        b.push(mesg);
        crate::pad_right(&mut b, &ut.line, 8);
        if self.o.include_idle {
            b.push(b' ');
            if last_change != 0 {
                let idle = self.idle_string(last_change);
                crate::pad_right(&mut b, &idle, 6);
            } else {
                crate::pad_right(&mut b, b"?????", 6);
            }
        }
        b.push(b' ');
        b.extend_from_slice(&time_format.format(ut.sec));
        if self.o.include_where && !ut.host.is_empty() {
            let (host, display) = crate::split_display(&ut.host);
            let canon = if host.is_empty() {
                None
            } else {
                sys::canon_host(host)
            };
            b.push(b' ');
            b.extend_from_slice(canon.as_deref().unwrap_or(host));
            if let Some(d) = display {
                b.push(b':');
                b.extend_from_slice(d);
            }
        }
        b.push(b'\n');
        self.out.write(&b);
    }

    /// GNU の `short_pinky`・`scan_entries`。
    fn short_pinky(&mut self, names: &[Vec<u8>]) -> Result<(), TryReserveError> {
        let mut buf = Vec::new();
        let entries = utmp::read_utmp(
            OsStr::new(utmp::UTMP_FILE),
            &mut buf,
            utmp::USER_PROCESS_ONLY,
        )?;
        let time_format = TimeFormat::from_locale();
        if self.o.include_heading {
            self.print_heading(time_format);
        }
        for ut in entries.iter().filter(|u| u.is_user_process()) {
            if names.is_empty() || names.iter().any(|n| **n == *ut.user) {
                self.print_entry(ut, time_format);
            }
        }
        Ok(())
    }

    /// GNU の `print_long_entry`。
    fn print_long_entry(&mut self, name: &[u8]) {
        let pw = sys::getpwnam(name);
        let mut b = b"Login name: ".to_vec();
        crate::pad_right(&mut b, name, 28);
        b.extend_from_slice(b"In real life: ");
        let Some(pw) = pw else {
            b.extend_from_slice(b" ???\n");
            self.out.write(&b);
            return;
        };
        b.push(b' ');
        b.extend_from_slice(&create_fullname(&pw.gecos, &pw.name));
        b.push(b'\n');
        if self.o.include_home_and_shell {
            b.extend_from_slice(b"Directory: ");
            crate::pad_right(&mut b, &pw.dir, 29);
            b.extend_from_slice(b"Shell: ");
            b.push(b' ');
            b.extend_from_slice(&pw.shell);
            b.push(b'\n');
        }
        self.out.write(&b);
        if self.o.include_project {
            self.print_file(&pw.dir, b"/.project", b"Project: ");
        }
        if self.o.include_plan {
            self.print_file(&pw.dir, b"/.plan", b"Plan:\n");
        }
        self.out.write(b"\n");
    }

    /// `dir` + `base` のファイルを開けたら、`label` に続けて中身をそのまま書く
    /// (読み込みエラーはそこまでの分で止める。GNU の `fopen`・`fread`)。
    fn print_file(&mut self, dir: &[u8], base: &[u8], label: &[u8]) {
        let path = osstr::from_bytes(&[dir, base].concat());
        let Ok(mut f) = std::fs::File::open(&path) else {
            return;
        };
        self.out.write(label);
        let mut chunk = [0u8; 8192];
        loop {
            match f.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => self.out.write(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, UsageError> {
        parse(args.iter().map(OsString::from), false)
    }

    #[test]
    fn fullname() {
        assert_eq!(create_fullname(b"& Smith,room,1", b"bob"), b"Bob Smith");
        assert_eq!(create_fullname(b"&&", b"Al"), b"AlAl");
        assert_eq!(create_fullname(b"x&", b""), b"x");
        assert_eq!(create_fullname(b"", b"bob"), b"");
    }

    #[test]
    fn options() {
        let Ok(Command::Run(o, names)) = run(&["-q", "a", "b"]) else {
            panic!()
        };
        assert!(!o.include_fullname && !o.include_where && !o.include_idle);
        assert_eq!(names, ["a", "b"]);
        assert_eq!(
            run(&["-l"]),
            Err(UsageError(
                "no username specified; at least one must be specified when using -l".into()
            ))
        );
        assert!(matches!(run(&["-l", "-s"]), Ok(Command::Run(_, _))));
        assert_eq!(
            run(&["-x"]),
            Err(UsageError("invalid option -- 'x'".into()))
        );
        assert_eq!(run(&["--h"]), Ok(Command::Help));
    }
}
