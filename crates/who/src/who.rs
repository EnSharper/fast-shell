//! `who`: ログインしているユーザーなど utmp の記録を表示する (GNU coreutils 9.4 の `who.c`)。

use std::ffi::{OsStr, OsString};

use fsh_common::getopt::{Arg, HasArg, LongOpt, Parser, ShortOpt, UsageError};
use fsh_common::osstr;
use fsh_common::quote::locale_quote_bytes;

use crate::utmp::{self, Utmp};
use crate::{sys, Stdout, TimeFormat};

const PROG: &str = "who";

/// アイドル時間の欄の幅 (`IDLESTR_LEN`)。
const IDLESTR_LEN: usize = 6;

fn help() -> String {
    format!(
        "\
Usage: who [OPTION]... [ FILE | ARG1 ARG2 ]
Print information about users who are currently logged in.

  -a, --all         same as -b -d --login -p -r -t -T -u
  -b, --boot        time of last system boot
  -d, --dead        print dead processes
  -H, --heading     print line of column headings
  -l, --login       print system login processes
      --lookup      attempt to canonicalize hostnames via DNS
  -m                only hostname and user associated with stdin
  -p, --process     print active processes spawned by init
  -q, --count       all login names and number of users logged on
  -r, --runlevel    print current runlevel
  -s, --short       print only name, line, and time (default)
  -t, --time        print last system clock change
  -T, -w, --mesg    add user's message status as +, - or ?
  -u, --users       list users logged in
      --message     same as -T
      --writable    same as -T
{}
If FILE is not specified, use {}.  {} as FILE is common.
If ARG1 ARG2 given, -m presumed: 'am i' or 'mom likes' are usual.
{}",
        crate::HELP_VERSION,
        utmp::UTMP_FILE,
        utmp::WTMP_FILE,
        crate::HELP_FOOTER
    )
}

/// オプション (GNU の `who.c` の大域変数)。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Options {
    do_lookup: bool,
    short_list: bool,
    short_output: bool,
    include_idle: bool,
    include_heading: bool,
    include_mesg: bool,
    include_exit: bool,
    need_boottime: bool,
    need_deadprocs: bool,
    need_login: bool,
    need_initspawn: bool,
    need_clockchange: bool,
    need_runlevel: bool,
    need_users: bool,
    my_line_only: bool,
}

/// 読む utmp のファイル。
#[derive(Clone, Debug, PartialEq, Eq)]
enum Source {
    /// 既定のファイル (プロセスの無い記録を除く)。
    Default,
    /// 指定されたファイル。
    File(OsString),
}

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Run(Options, Source),
    Help,
    Version,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    All,
    Boot,
    Dead,
    Heading,
    Login,
    Lookup,
    MyLine,
    Process,
    Count,
    Runlevel,
    Short,
    Time,
    Mesg,
    Users,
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

/// GNU の `"abdlmpqrstuwHT"`。
const SHORT_OPTS: [ShortOpt<Opt>; 14] = [
    short(b'a', Opt::All),
    short(b'b', Opt::Boot),
    short(b'd', Opt::Dead),
    short(b'l', Opt::Login),
    short(b'm', Opt::MyLine),
    short(b'p', Opt::Process),
    short(b'q', Opt::Count),
    short(b'r', Opt::Runlevel),
    short(b's', Opt::Short),
    short(b't', Opt::Time),
    short(b'u', Opt::Users),
    short(b'w', Opt::Mesg),
    short(b'H', Opt::Heading),
    short(b'T', Opt::Mesg),
];

/// GNU の `longopts` (省略形の曖昧さの表示はこの順)。
const LONG_OPTS: [LongOpt<Opt>; 17] = [
    long("all", Opt::All),
    long("boot", Opt::Boot),
    long("count", Opt::Count),
    long("dead", Opt::Dead),
    long("heading", Opt::Heading),
    long("login", Opt::Login),
    long("lookup", Opt::Lookup),
    long("message", Opt::Mesg),
    long("mesg", Opt::Mesg),
    long("process", Opt::Process),
    long("runlevel", Opt::Runlevel),
    long("short", Opt::Short),
    long("time", Opt::Time),
    long("users", Opt::Users),
    long("writable", Opt::Mesg),
    long("help", Opt::Help),
    long("version", Opt::Version),
];

/// 引数 (プログラム名を除く) を解析する。
fn parse<I>(args: I, posixly_correct: bool, utf8: bool) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut o = Options::default();
    let mut assumptions = true;
    let mut operands = Vec::new();
    for arg in Parser::new(args, &SHORT_OPTS, &LONG_OPTS, posixly_correct) {
        let opt = match arg? {
            Arg::Operand(s) => {
                operands.push(s);
                continue;
            }
            Arg::Opt(opt, _) => opt,
        };
        match opt {
            Opt::All => {
                o.need_boottime = true;
                o.need_deadprocs = true;
                o.need_login = true;
                o.need_initspawn = true;
                o.need_runlevel = true;
                o.need_clockchange = true;
                o.need_users = true;
                o.include_mesg = true;
                o.include_idle = true;
                o.include_exit = true;
                assumptions = false;
            }
            Opt::Boot => {
                o.need_boottime = true;
                assumptions = false;
            }
            Opt::Dead => {
                o.need_deadprocs = true;
                o.include_idle = true;
                o.include_exit = true;
                assumptions = false;
            }
            Opt::Heading => o.include_heading = true,
            Opt::Login => {
                o.need_login = true;
                o.include_idle = true;
                assumptions = false;
            }
            Opt::MyLine => o.my_line_only = true,
            Opt::Process => {
                o.need_initspawn = true;
                assumptions = false;
            }
            Opt::Count => o.short_list = true,
            Opt::Runlevel => {
                o.need_runlevel = true;
                o.include_idle = true;
                assumptions = false;
            }
            Opt::Short => o.short_output = true,
            Opt::Time => {
                o.need_clockchange = true;
                assumptions = false;
            }
            Opt::Mesg => o.include_mesg = true,
            Opt::Users => {
                o.need_users = true;
                o.include_idle = true;
                assumptions = false;
            }
            Opt::Lookup => o.do_lookup = true,
            Opt::Help => return Ok(Command::Help),
            Opt::Version => return Ok(Command::Version),
        }
    }
    if assumptions {
        o.need_users = true;
        o.short_output = true;
    }
    if o.include_exit {
        o.short_output = false;
    }
    let source = match operands.len() {
        0 => Source::Default,
        1 => Source::File(operands.swap_remove(0)),
        2 => {
            // `who am i` など
            o.my_line_only = true;
            Source::Default
        }
        _ => {
            return Err(UsageError(format!(
                "extra operand {}",
                locale_quote_bytes(&osstr::to_bytes(&operands[2]), utf8)
            )))
        }
    };
    Ok(Command::Run(o, source))
}

/// who のコマンド本体。終了コードを返す。
pub fn run_who() -> i32 {
    let (posixly_correct, args) = crate::start();
    match parse(args, posixly_correct, crate::utf8_locale()) {
        Ok(Command::Help) => crate::print_text(PROG, help().as_bytes()),
        Ok(Command::Version) => crate::print_text(PROG, crate::version_text(PROG).as_bytes()),
        Ok(Command::Run(o, source)) => run(&o, &source),
        Err(e) => crate::usage_error(PROG, &e),
    }
}

fn run(o: &Options, source: &Source) -> i32 {
    let time_format = TimeFormat::from_locale();
    let (file, mut options) = match source {
        Source::Default => (OsStr::new(utmp::UTMP_FILE), utmp::CHECK_PIDS),
        Source::File(f) => (f.as_os_str(), 0),
    };
    if o.short_list {
        options |= utmp::USER_PROCESS_ONLY;
    }
    let mut buf = Vec::new();
    let Ok(entries) = utmp::read_utmp(file, &mut buf, options) else {
        return crate::no_memory(PROG);
    };
    let mut who = Who {
        o,
        out: Stdout::new(PROG),
        time_format,
        now: None,
    };
    if o.short_list {
        who.list_entries(&entries);
    } else {
        who.scan_entries(&entries);
    }
    who.out.close()
}

struct Who<'a> {
    o: &'a Options,
    out: Stdout,
    time_format: TimeFormat,
    /// 最初にアイドル時間を求めたときの現在時刻。
    now: Option<i64>,
}

impl Who<'_> {
    /// GNU の `print_line`。各欄を幅をそろえて並べ、末尾の空白を除いて 1 行にする。
    #[expect(
        clippy::too_many_arguments,
        reason = "GNU の print_line の引数に合わせる"
    )]
    fn print_line(
        &mut self,
        user: &[u8],
        state: u8,
        line: &[u8],
        time: &[u8],
        idle: &[u8],
        pid: &[u8],
        comment: &[u8],
        exitstr: &[u8],
    ) {
        let o = self.o;
        let mut b = Vec::with_capacity(96);
        crate::pad_right(&mut b, user, 8);
        if o.include_mesg {
            b.push(b' ');
            b.push(state);
        }
        b.push(b' ');
        crate::pad_right(&mut b, line, 12);
        b.push(b' ');
        crate::pad_right(&mut b, time, self.time_format.width());
        if o.include_idle && !o.short_output && idle.len() < IDLESTR_LEN + 1 {
            b.push(b' ');
            crate::pad_right(&mut b, idle, 6);
        }
        // `pid_t` の 10 進数の最大の長さ (INT_STRLEN_BOUND) 未満のときだけ
        if !o.short_output && pid.len() < 12 {
            b.push(b' ');
            crate::pad_left(&mut b, pid, 10);
        }
        b.push(b' ');
        crate::pad_right(&mut b, comment, 8);
        if o.include_exit {
            b.push(b' ');
            crate::pad_right(&mut b, exitstr, 12);
        }
        let n = b.iter().rposition(|&c| c != b' ').map_or(0, |i| i + 1);
        b.truncate(n);
        b.push(b'\n');
        self.out.write(&b);
    }

    /// アイドル時間 (GNU の `idle_string`)。起動時刻 `boottime` より前・未来・1 日以上前は `old`。
    fn idle_string(&mut self, when: i64, boottime: i64) -> Vec<u8> {
        let now = *self.now.get_or_insert_with(sys::now);
        if boottime < when && when <= now {
            let secs = now - when;
            if secs < 24 * 60 * 60 {
                if secs < 60 {
                    return b"  .  ".to_vec();
                }
                return format!("{:02}:{:02}", secs / 3600, secs % 3600 / 60).into_bytes();
            }
        }
        b" old ".to_vec()
    }

    fn time_string(&self, ut: &Utmp<'_>) -> Vec<u8> {
        self.time_format.format(ut.sec)
    }

    /// GNU の `print_user`。
    fn print_user(&mut self, ut: &Utmp<'_>, boottime: i64) {
        let st = sys::tty_stat(crate::device_name(&ut.line));
        let mesg = match st {
            Some(s) if s.group_writable => b'+',
            Some(_) => b'-',
            None => b'?',
        };
        let last_change = st.map_or(0, |s| s.atime);
        let idle = if last_change != 0 {
            let mut s = self.idle_string(last_change, boottime);
            s.truncate(IDLESTR_LEN);
            s
        } else {
            b"  ?".to_vec()
        };
        let mut hoststr = Vec::new();
        if !ut.host.is_empty() {
            let (host, display) = crate::split_display(&ut.host);
            let canon = if !host.is_empty() && self.o.do_lookup {
                sys::canon_host(host)
            } else {
                None
            };
            hoststr.push(b'(');
            hoststr.extend_from_slice(canon.as_deref().unwrap_or(host));
            if let Some(d) = display {
                hoststr.push(b':');
                hoststr.extend_from_slice(d);
            }
            hoststr.push(b')');
        }
        let time = self.time_string(ut);
        let pid = ut.pid.to_string();
        self.print_line(
            &ut.user,
            mesg,
            &ut.line,
            &time,
            &idle,
            pid.as_bytes(),
            &hoststr,
            b"",
        );
    }

    fn print_boottime(&mut self, ut: &Utmp<'_>) {
        let time = self.time_string(ut);
        self.print_line(b"", b' ', b"system boot", &time, b"", b"", b"", b"");
    }

    fn print_deadprocs(&mut self, ut: &Utmp<'_>) {
        let comment = [b"id=", &*ut.id].concat();
        let exitstr = format!("term={} exit={}", ut.termination, ut.exit);
        let time = self.time_string(ut);
        let pid = ut.pid.to_string();
        self.print_line(
            b"",
            b' ',
            &ut.line,
            &time,
            b"",
            pid.as_bytes(),
            &comment,
            exitstr.as_bytes(),
        );
    }

    fn print_login(&mut self, ut: &Utmp<'_>) {
        let comment = [b"id=", &*ut.id].concat();
        let time = self.time_string(ut);
        let pid = ut.pid.to_string();
        self.print_line(
            b"LOGIN",
            b' ',
            &ut.line,
            &time,
            b"",
            pid.as_bytes(),
            &comment,
            b"",
        );
    }

    fn print_initspawn(&mut self, ut: &Utmp<'_>) {
        let comment = [b"id=", &*ut.id].concat();
        let time = self.time_string(ut);
        let pid = ut.pid.to_string();
        self.print_line(
            b"",
            b' ',
            &ut.line,
            &time,
            b"",
            pid.as_bytes(),
            &comment,
            b"",
        );
    }

    fn print_clockchange(&mut self, ut: &Utmp<'_>) {
        let time = self.time_string(ut);
        self.print_line(b"", b' ', b"clock change", &time, b"", b"", b"", b"");
    }

    /// GNU の `print_runlevel`。`ut_pid` は `前の runlevel * 256 + 今の runlevel`。
    fn print_runlevel(&mut self, ut: &Utmp<'_>) {
        // C と同じく 0 に向かって切り捨ててから unsigned char にする
        let last = (ut.pid / 256) as u8;
        let curr = (ut.pid % 256) as u8;
        let mut runlevline = b"run-level ".to_vec();
        // `%c` の NUL は文字列の終わりになる
        if curr != 0 {
            runlevline.push(curr);
        }
        let comment = if (0x20..0x7f).contains(&last) {
            vec![
                b'l',
                b'a',
                b's',
                b't',
                b'=',
                if last == b'N' { b'S' } else { last },
            ]
        } else {
            Vec::new()
        };
        let time = self.time_string(ut);
        self.print_line(b"", b' ', &runlevline, &time, b"", b"", &comment, b"");
    }

    /// GNU の `list_entries_who` (`-q`)。
    fn list_entries(&mut self, entries: &[Utmp<'_>]) {
        let mut b = Vec::new();
        let mut n = 0u64;
        for ut in entries.iter().filter(|u| u.is_user_process()) {
            if n > 0 {
                b.push(b' ');
            }
            b.extend_from_slice(ut.trimmed_name());
            n += 1;
            if b.len() >= fsh_common::OUT_BUF_SIZE {
                self.out.write(&b);
                b.clear();
            }
        }
        b.extend_from_slice(format!("\n# users={n}\n").as_bytes());
        self.out.write(&b);
    }

    fn print_heading(&mut self) {
        self.print_line(
            b"NAME", b' ', b"LINE", b"TIME", b"IDLE", b"PID", b"COMMENT", b"EXIT",
        );
    }

    /// GNU の `scan_entries`。
    fn scan_entries(&mut self, entries: &[Utmp<'_>]) {
        let o = self.o;
        let mut boottime = i64::MIN;
        if o.include_heading {
            self.print_heading();
        }
        let mut my_line = None;
        if o.my_line_only {
            let Some(name) = sys::stdin_ttyname() else {
                return;
            };
            my_line = Some(match name.strip_prefix(b"/dev/") {
                Some(rest) => rest.to_vec(),
                None => name,
            });
        }
        for ut in entries {
            if my_line.as_deref().is_none_or(|l| l == &*ut.line) {
                if o.need_users && ut.is_user_process() {
                    self.print_user(ut, boottime);
                } else if o.need_runlevel && ut.ut_type == utmp::RUN_LVL {
                    self.print_runlevel(ut);
                } else if o.need_boottime && ut.ut_type == utmp::BOOT_TIME {
                    self.print_boottime(ut);
                } else if o.need_clockchange && ut.ut_type == utmp::NEW_TIME {
                    self.print_clockchange(ut);
                } else if o.need_initspawn && ut.ut_type == utmp::INIT_PROCESS {
                    self.print_initspawn(ut);
                } else if o.need_login && ut.ut_type == utmp::LOGIN_PROCESS {
                    self.print_login(ut);
                } else if o.need_deadprocs && ut.ut_type == utmp::DEAD_PROCESS {
                    self.print_deadprocs(ut);
                }
            }
            if ut.ut_type == utmp::BOOT_TIME {
                boottime = ut.sec;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, UsageError> {
        parse(args.iter().map(OsString::from), false, false)
    }

    fn opts(args: &[&str]) -> Options {
        match run(args) {
            Ok(Command::Run(o, _)) => o,
            r => panic!("{r:?}"),
        }
    }

    #[test]
    fn defaults() {
        let o = opts(&[]);
        assert!(o.need_users && o.short_output && !o.include_idle);
        let o = opts(&["-T"]);
        assert!(o.need_users && o.short_output && o.include_mesg);
        let o = opts(&["-u"]);
        assert!(o.need_users && !o.short_output && o.include_idle);
        let o = opts(&["-d", "-s"]);
        assert!(!o.short_output && o.include_exit);
        let o = opts(&["-a"]);
        assert!(o.need_boottime && o.need_clockchange && o.include_mesg && !o.short_output);
    }

    #[test]
    fn operands() {
        assert_eq!(
            run(&["f"]),
            Ok(Command::Run(opts(&[]), Source::File("f".into())))
        );
        let Ok(Command::Run(o, Source::Default)) = run(&["am", "i"]) else {
            panic!()
        };
        assert!(o.my_line_only);
        assert_eq!(
            run(&["a", "b", "c", "d"]),
            Err(UsageError("extra operand 'c'".into()))
        );
    }

    #[test]
    fn options() {
        assert_eq!(run(&["--hel"]), Ok(Command::Help));
        assert_eq!(
            run(&["-x", "--help"]),
            Err(UsageError("invalid option -- 'x'".into()))
        );
        assert_eq!(
            run(&["--l"]),
            Err(UsageError(
                "option '--l' is ambiguous; possibilities: '--login' '--lookup'".into()
            ))
        );
        // 同じ意味の別名だけなら曖昧にしない
        assert!(opts(&["--me"]).include_mesg);
        assert!(opts(&["--looku"]).do_lookup);
    }
}
