//! `id` / `groups`: ユーザーとグループの情報を表示する (GNU coreutils 互換)。
//!
//! GNU と同じく、グループの一覧の表示 ([`print_group_list`]。GNU の `group-list.c`) を 2 つの
//! コマンドで共有する。`groups` は別のクレート (`crates/groups`) から [`run_groups`] を呼ぶ。
//!
//! ユーザー・グループのデータベースとプロセスの ID は `sys` にある (Unix は `getpwnam_r` 等、
//! Windows はアクセストークンで近似する)。

mod args;
#[cfg_attr(unix, path = "sys_unix.rs")]
#[cfg_attr(windows, path = "sys_windows.rs")]
mod sys;

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Write};

use args::{Command, IdOptions, ParseError};
use fsh_common::quote::locale_quote_bytes;
use fsh_common::xstrtol::{xstrtoumax, Status, ERANGE_MESSAGE};
use fsh_common::{io_error_message, is_broken_pipe, locale, osstr};

/// 変えない・無い ID (C の `(uid_t) -1`)。
const NO_ID: u32 = u32::MAX;

/// ユーザーのデータベースの 1 件 (`struct passwd` の使う部分)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Passwd {
    pub name: Vec<u8>,
    pub uid: u32,
    pub gid: u32,
}

/// 表示するユーザーの実 ID と実効 ID。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ids {
    pub ruid: u32,
    pub euid: u32,
    pub rgid: u32,
    pub egid: u32,
}

const ID_HELP: &str = "\
Usage: id [OPTION]... [USER]...
Print user and group information for each specified USER,
or (when USER omitted) for the current process.

  -a             ignore, for compatibility with other versions
  -Z, --context  print only the security context of the process
  -g, --group    print only the effective group ID
  -G, --groups   print all group IDs
  -n, --name     print a name instead of a number, for -ugG
  -r, --real     print the real ID instead of the effective ID, with -ugG
  -u, --user     print only the effective user ID
  -z, --zero     delimit entries with NUL characters, not whitespace;
                   not permitted in default format
      --help        display this help and exit
      --version     output version information and exit

Without any OPTION, print some useful set of identified information.

fast-shell: <https://github.com/EnSharper/fast-shell>
";

const GROUPS_HELP: &str = "\
Usage: groups [OPTION]... [USERNAME]...
Print group memberships for each USERNAME or, if no USERNAME is specified, for
the current process (which may differ if the groups database has changed).
      --help        display this help and exit
      --version     output version information and exit

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// 標準出力 (GNU の完全バッファの `stdout` と `close_stdout`)。
///
/// 出力は少ないので、エラーメッセージの表示 ([`Stdout::error`]) と終了時にだけ書き出す。
/// 書き込みに失敗したら覚えておき ([`Stdout::failed`])、終了時に `write error` を表示する。
struct Stdout {
    prog: &'static str,
    file: io::Result<File>,
    buf: Vec<u8>,
    /// 書き出しに失敗したか (GNU の `ferror`)。EPIPE は含めない。
    failed: bool,
}

impl Stdout {
    fn new(prog: &'static str) -> Self {
        Stdout {
            prog,
            file: fsh_common::stdout_file(),
            buf: Vec::with_capacity(256),
            failed: false,
        }
    }

    fn write(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    fn push(&mut self, b: u8) {
        self.buf.push(b);
    }

    fn write_num(&mut self, n: u32) {
        self.buf.extend_from_slice(n.to_string().as_bytes());
    }

    /// 溜めている出力を書き出す。失敗したら (EPIPE 以外の) エラーを返す。
    fn flush_inner(&mut self) -> io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let r = match &mut self.file {
            Ok(f) => f.write_all(&self.buf),
            Err(e) => Err(io::Error::new(e.kind(), e.to_string())),
        };
        // GNU の stdio と同じく、失敗しても溜めた分は捨てる
        self.buf.clear();
        match r {
            Err(e) if is_broken_pipe(&e) => Ok(()),
            r => r,
        }
    }

    fn flush(&mut self) {
        if self.flush_inner().is_err() {
            self.failed = true;
        }
    }

    /// 溜めている出力を書き出してから `prog: msg` を標準エラーに表示する (GNU の `error`)。
    fn error(&mut self, msg: &[u8]) {
        self.flush();
        fsh_common::report_error_bytes(self.prog, msg);
    }

    /// GNU の `close_stdout`。書き込みに失敗していたら `write error` を表示して偽を返す。
    fn close(mut self) -> bool {
        match self.flush_inner() {
            Err(e) => {
                fsh_common::report_error(
                    self.prog,
                    format!("write error: {}", io_error_message(&e)),
                );
                false
            }
            Ok(()) if self.failed => {
                fsh_common::report_close_stdout_write_error(self.prog);
                false
            }
            Ok(()) => true,
        }
    }
}

/// `msg` の後ろに、`errno` が 0 でなければ `: 理由` を付ける (GNU の `error (0, errno, ...)`)。
fn with_errno(mut msg: Vec<u8>, errno: Option<&str>) -> Vec<u8> {
    if let Some(e) = errno {
        msg.extend_from_slice(b": ");
        msg.extend_from_slice(e.as_bytes());
    }
    msg
}

/// エラー番号の文言 (0 なら `None`)。
fn errno_message(errno: i32) -> Option<String> {
    (errno != 0).then(|| io_error_message(&io::Error::from_raw_os_error(errno)))
}

/// `getpwuid` (エラー番号は捨てる)。
fn getpwuid(uid: u32) -> Option<Passwd> {
    sys::getpwuid(uid).ok().flatten()
}

/// 表示の共通の設定と状態。
struct Printer {
    out: Stdout,
    utf8: bool,
    /// 終了コードが 0 か (GNU の `ok`)。
    ok: bool,
}

impl Printer {
    /// GNU の `print_group`。`use_name` で名前が引けなければエラーを表示して数字を出力する。
    fn print_group(&mut self, gid: u32, use_name: bool) -> bool {
        let mut name = None;
        let mut ok = true;
        if use_name {
            name = sys::group_name(gid);
            if name.is_none() {
                self.out
                    .error(format!("cannot find name for group ID {gid}").as_bytes());
                ok = false;
            }
        }
        match name {
            Some(n) => self.out.write(&n),
            None => self.out.write_num(gid),
        }
        ok
    }

    /// GNU の `print_group_list`。重複を除いたグループの一覧を `delim` で区切って出力する。
    fn print_group_list(
        &mut self,
        username: Option<&[u8]>,
        ids: Ids,
        use_names: bool,
        delim: u8,
    ) -> bool {
        let mut ok = true;
        let mut pw_gid = None;
        if username.is_some() {
            match getpwuid(ids.ruid) {
                Some(pw) => pw_gid = Some(pw.gid),
                None => ok = false,
            }
        }
        if !self.print_group(ids.rgid, use_names) {
            ok = false;
        }
        if ids.egid != ids.rgid {
            self.out.push(delim);
            if !self.print_group(ids.egid, use_names) {
                ok = false;
            }
        }
        let groups = match xgetgroups(username, pw_gid.unwrap_or(ids.egid)) {
            Ok(g) => g,
            Err(e) => {
                self.report_groups_error(username, &e);
                return false;
            }
        };
        for g in groups {
            if g != ids.rgid && g != ids.egid {
                self.out.push(delim);
                if !self.print_group(g, use_names) {
                    ok = false;
                }
            }
        }
        ok
    }

    fn report_groups_error(&mut self, username: Option<&[u8]>, e: &io::Error) {
        let msg = match username {
            Some(u) => format!(
                "failed to get groups for user {}: {}",
                locale_quote_bytes(u, self.utf8),
                io_error_message(e)
            ),
            None => format!(
                "failed to get groups for the current process: {}",
                io_error_message(e)
            ),
        };
        self.out.error(msg.as_bytes());
    }
}

/// gnulib の `mgetgroups`。`username` を指定したら `getgrouplist` (重複は除かない)、
/// しなければ `gid` (`NO_ID` でなければ) と `getgroups` の結果を並べ、隣り合う重複と
/// 先頭と同じものを除く。
fn xgetgroups(username: Option<&[u8]>, gid: u32) -> io::Result<Vec<u32>> {
    if let Some(name) = username {
        return sys::getgrouplist(name, gid);
    }
    let mut g = Vec::new();
    if gid != NO_ID {
        g.push(gid);
    }
    g.extend(sys::getgroups()?);
    dedup_groups(&mut g);
    Ok(g)
}

/// gnulib の `mgetgroups` の重複の除去 (先頭と同じもの・直前に残したものと同じものを除く)。
fn dedup_groups(g: &mut Vec<u32>) {
    if g.len() < 2 {
        return;
    }
    let first = g[0];
    let mut w = 0;
    for i in 1..g.len() {
        let v = g[i];
        if v != first && v != g[w] {
            w += 1;
            g[w] = v;
        }
    }
    g.truncate(w + 1);
}

/// gnulib の `parse_user_spec` (グループを受け取らない形) の結果。
#[derive(Debug, PartialEq, Eq)]
enum UserSpec {
    /// 名前で引けた。
    Name(Passwd),
    /// 数字の UID。
    Number(u32),
    /// どちらでもない。`errno` は直後の `errno` の文言 (`strtoul` があふれたら `ERANGE`)。
    Invalid { errno: Option<String> },
}

fn parse_user_spec(spec: &[u8]) -> UserSpec {
    // `+` で始まれば名前を引かない
    if spec[0] != b'+' {
        if let Ok(Some(pw)) = sys::getpwnam(spec) {
            return UserSpec::Name(pw);
        }
    }
    // gnulib の `xstrtoul (u, NULL, 10, &tmp, "") == LONGINT_OK && tmp <= MAXUID &&
    // tmp != -1`。先頭の空白と `+` を許す
    let r = xstrtoumax(spec, Some(""));
    if r.status == Status::Ok && r.value < u64::from(NO_ID) {
        return UserSpec::Number(r.value as u32);
    }
    // xstrtoul は errno を 0 にしてから strtoul を呼ぶので、`unsigned long` の幅で数字列が
    // あふれたときだけ ERANGE が残る (負の数は strtoul の前に拒むので 0 のまま)
    let overflow = r.status != Status::Invalid
        && (r.digits_overflow
            || (std::mem::size_of::<std::ffi::c_ulong>() == 4 && r.value > u64::from(u32::MAX)));
    UserSpec::Invalid {
        errno: overflow.then(|| ERANGE_MESSAGE.to_owned()),
    }
}

/// id の処理。
struct Id {
    p: Printer,
    o: IdOptions,
    /// 複数のユーザーを指定した (`-zG` で記録を NUL 2 つで終える)。
    multiple_users: bool,
    /// セキュリティコンテキスト。
    context: Option<Vec<u8>>,
}

impl Id {
    /// GNU の `print_user`。
    fn print_user(&mut self, uid: u32) {
        let mut name = None;
        if self.o.use_name {
            name = getpwuid(uid).map(|pw| pw.name);
            if name.is_none() {
                self.p
                    .out
                    .error(format!("cannot find name for user ID {uid}").as_bytes());
                self.p.ok = false;
            }
        }
        match name {
            Some(n) => self.p.out.write(&n),
            None => self.p.out.write_num(uid),
        }
    }

    /// `(名前)` を付ける。
    fn paren_name(&mut self, name: Option<&[u8]>) {
        if let Some(n) = name {
            self.p.out.push(b'(');
            self.p.out.write(n);
            self.p.out.push(b')');
        }
    }

    /// GNU の `print_full_info`。
    fn print_full_info(&mut self, username: Option<&[u8]>, ids: Ids) {
        self.p.out.write(b"uid=");
        self.p.out.write_num(ids.ruid);
        let mut pwd = getpwuid(ids.ruid);
        self.paren_name(pwd.as_ref().map(|pw| pw.name.as_slice()));
        self.p.out.write(b" gid=");
        self.p.out.write_num(ids.rgid);
        self.paren_name(sys::group_name(ids.rgid).as_deref());
        if ids.euid != ids.ruid {
            self.p.out.write(b" euid=");
            self.p.out.write_num(ids.euid);
            pwd = getpwuid(ids.euid);
            self.paren_name(pwd.as_ref().map(|pw| pw.name.as_slice()));
        }
        if ids.egid != ids.rgid {
            self.p.out.write(b" egid=");
            self.p.out.write_num(ids.egid);
            self.paren_name(sys::group_name(ids.egid).as_deref());
        }
        let primary_group = if username.is_some() {
            pwd.map_or(NO_ID, |pw| pw.gid)
        } else {
            ids.egid
        };
        let groups = match xgetgroups(username, primary_group) {
            Ok(g) => g,
            Err(e) => {
                self.p.report_groups_error(username, &e);
                self.p.ok = false;
                return;
            }
        };
        if !groups.is_empty() {
            self.p.out.write(b" groups=");
        }
        for (i, &g) in groups.iter().enumerate() {
            if i > 0 {
                self.p.out.push(b',');
            }
            self.p.out.write_num(g);
            self.paren_name(sys::group_name(g).as_deref());
        }
        if let Some(ctx) = &self.context {
            self.p.out.write(b" context=");
            self.p.out.write(ctx);
        }
    }

    /// GNU の `print_stuff`。
    fn print_stuff(&mut self, pw_name: Option<&[u8]>, ids: Ids) {
        let o = &self.o;
        if o.just_user {
            let uid = if o.use_real { ids.ruid } else { ids.euid };
            self.print_user(uid);
        } else if o.just_group {
            let gid = if o.use_real { ids.rgid } else { ids.egid };
            let use_name = o.use_name;
            self.p.ok &= self.p.print_group(gid, use_name);
        } else if o.just_group_list {
            let delim = if o.zero { b'\0' } else { b' ' };
            let use_name = o.use_name;
            self.p.ok &= self.p.print_group_list(pw_name, ids, use_name, delim);
        } else if o.just_context {
            self.p
                .out
                .write(self.context.as_deref().unwrap_or_default());
        } else {
            self.print_full_info(pw_name, ids);
        }
        if self.o.zero && self.o.just_group_list && self.multiple_users {
            self.p.out.write(b"\0\0");
        } else {
            self.p.out.push(if self.o.zero { b'\0' } else { b'\n' });
        }
    }

    fn run(&mut self, posixly_correct: bool) {
        let users = std::mem::take(&mut self.o.users);
        if users.is_empty()
            && (self.o.just_context || (self.o.default_format() && !posixly_correct))
        {
            if sys::selinux_enabled() {
                self.context = sys::getcon();
            }
            // 取得の失敗は -Z を指定したときだけ報告する
            if self.o.just_context && self.context.is_none() {
                // GNU は error (EXIT_FAILURE, ...) で終了する (それまでに出力は無い)
                self.p.out.error(b"can't get process context");
                self.p.ok = false;
                return;
            }
        }
        if users.is_empty() {
            let ids = sys::process_ids();
            self.print_stuff(None, ids);
            return;
        }
        self.multiple_users = users.len() > 1;
        // 空の指定ではそれまでの errno が残る (最初は起動時のもの)
        let mut errno = errno_message(sys::startup_errno());
        for spec in &users {
            let spec = osstr::to_bytes(spec);
            let mut found = None;
            if !spec.is_empty() {
                errno = None;
                match parse_user_spec(&spec) {
                    // 名前で指定したら指定したとおりの名前を使う
                    UserSpec::Name(pw) => found = Some((spec.to_vec(), pw)),
                    UserSpec::Number(uid) => match sys::getpwuid(uid) {
                        Ok(Some(pw)) => found = Some((pw.name.clone(), pw)),
                        Ok(None) => {}
                        Err(e) => errno = errno_message(e),
                    },
                    UserSpec::Invalid { errno: e } => errno = e,
                }
            }
            match found {
                None => {
                    let msg = format!("{}: no such user", locale_quote_bytes(&spec, self.p.utf8));
                    self.p
                        .out
                        .error(&with_errno(msg.into_bytes(), errno.as_deref()));
                    self.p.ok = false;
                }
                Some((pw_name, pw)) => {
                    let ids = Ids {
                        ruid: pw.uid,
                        euid: pw.uid,
                        rgid: pw.gid,
                        egid: pw.gid,
                    };
                    self.print_stuff(Some(&pw_name), ids);
                }
            }
        }
    }
}

/// `--version` の出力。
fn version(prog: &str) -> String {
    format!("{prog} (fast-shell) {}\n", env!("CARGO_PKG_VERSION"))
}

fn args() -> impl Iterator<Item = OsString> {
    std::env::args_os().skip(1)
}

/// `id` の本体。終了コードを返す。
pub fn run_id() -> i32 {
    const PROG: &str = "id";
    // 他のコマンドと同じく SIGPIPE を無視し、読み手が終了したら EPIPE で静かに終了する
    fsh_common::signal::ignore_sigpipe();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let utf8 = locale::ctype_is_utf8();
    let parsed = args::parse_id(args(), posixly_correct, sys::selinux_enabled());
    let mut out = Stdout::new(PROG);
    let ok = match parsed {
        Ok(Command::Help) => {
            out.write(ID_HELP.as_bytes());
            true
        }
        Ok(Command::Version) => {
            out.write(version(PROG).as_bytes());
            true
        }
        Ok(Command::Run(o)) => {
            let mut id = Id {
                p: Printer {
                    out,
                    utf8,
                    ok: true,
                },
                o,
                multiple_users: false,
                context: None,
            };
            id.run(posixly_correct);
            out = id.p.out;
            id.p.ok
        }
        Err(ParseError::Usage(e)) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
        Err(ParseError::Fatal(msg)) => {
            fsh_common::report_error(PROG, msg);
            return 1;
        }
    };
    let closed = out.close();
    if ok && closed {
        0
    } else {
        1
    }
}

/// `groups` の本体。終了コードを返す。
pub fn run_groups() -> i32 {
    const PROG: &str = "groups";
    fsh_common::signal::ignore_sigpipe();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let utf8 = locale::ctype_is_utf8();
    let mut p = Printer {
        out: Stdout::new(PROG),
        utf8,
        ok: true,
    };
    match args::parse_groups(args(), posixly_correct) {
        Ok(Command::Help) => p.out.write(GROUPS_HELP.as_bytes()),
        Ok(Command::Version) => p.out.write(version(PROG).as_bytes()),
        Ok(Command::Run(users)) if users.is_empty() => {
            let ids = sys::process_ids();
            p.ok &= p.print_group_list(None, ids, true, b' ');
            p.out.push(b'\n');
        }
        Ok(Command::Run(users)) => {
            for user in &users {
                let user = osstr::to_bytes(user);
                let Ok(Some(pw)) = sys::getpwnam(&user) else {
                    let msg = format!("{}: no such user", locale_quote_bytes(&user, utf8));
                    p.out.error(msg.as_bytes());
                    p.ok = false;
                    continue;
                };
                let ids = Ids {
                    ruid: pw.uid,
                    euid: pw.uid,
                    rgid: pw.gid,
                    egid: pw.gid,
                };
                p.out.write(&user);
                p.out.write(b" : ");
                p.ok &= p.print_group_list(Some(&user), ids, true, b' ');
                p.out.push(b'\n');
            }
        }
        Err(e) => {
            fsh_common::getopt::report_usage_error(PROG, &e);
            return 1;
        }
    }
    let ok = p.ok;
    if p.out.close() && ok {
        0
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_spec_overflow() {
        let erange = || UserSpec::Invalid {
            errno: Some(ERANGE_MESSAGE.to_owned()),
        };
        let none = || UserSpec::Invalid { errno: None };
        for s in [
            "99999999999999999999",
            "18446744073709551616",
            "99999999999999999999x",
            " 99999999999999999999",
            "+99999999999999999999",
        ] {
            assert_eq!(parse_user_spec(s.as_bytes()), erange(), "{s}");
        }
        for s in ["-99999999999999999999", "+", "+x", "4294967295"] {
            assert_eq!(parse_user_spec(s.as_bytes()), none(), "{s}");
        }
        // unsigned long が 64 ビットなら収まる (UID としては範囲外)
        let wide = if std::mem::size_of::<std::ffi::c_ulong>() == 8 {
            none()
        } else {
            erange()
        };
        for s in ["18446744073709551615", "4294967296", "4294967296x"] {
            assert_eq!(parse_user_spec(s.as_bytes()), wide, "{s}");
        }
        assert_eq!(parse_user_spec(b"+7"), UserSpec::Number(7));
    }

    #[test]
    fn dedup() {
        let cases: [(&[u32], &[u32]); 6] = [
            (&[], &[]),
            (&[5], &[5]),
            (&[5, 5], &[5]),
            (&[5, 1, 5, 2], &[5, 1, 2]),
            (&[5, 1, 1, 2, 1], &[5, 1, 2, 1]),
            (&[0, 0, 1, 0, 2, 2], &[0, 1, 2]),
        ];
        for (input, want) in cases {
            let mut g = input.to_vec();
            dedup_groups(&mut g);
            assert_eq!(g, want, "{input:?}");
        }
    }
}
