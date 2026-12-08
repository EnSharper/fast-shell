//! 一覧の作成と表示 (ls.c の `main` の後半・`print_dir`・`gobble_file`・`sort_files`・
//! `print_current_files` とその下請け)。
//!
//! GNU の構造 (ファイルの表 `cwd_file`、並べた順 `sorted_file`、後で表示するディレクトリの
//! スタック `pending_dirs`) をそのまま移植する。出力はバッファに溜めて書き出し、`--dired` の
//! 位置は書いたバイト数から色の指定のバイト数を引いて求める。

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, Write};

use fsh_common::datetime::tm::Tz;
use fsh_common::filemode::{
    filemodestring, s_isblk, s_ischr, s_isdir, s_isfifo, s_islnk, s_isreg, s_issock, S_ISGID,
    S_ISUID, S_ISVTX, S_IWOTH, S_IXUGO,
};
use fsh_common::human::human_readable_to;

use fsh_common::quote::{locale_quote_bytes, shell_quote, Style};
use fsh_common::width::mbswidth;
use fsh_common::{io_error_message, is_broken_pipe, report_error_bytes};

use crate::args::{Config, Deref, Format, IgnoreMode, IndicatorStyle, SortType};
use crate::colors::{self, Colors, Ind};
use crate::glob::Glob;
use crate::sys::{self, Dir, Locale};
use crate::timefmt::TimeFormat;
use crate::{FileKind, Stat, TimeType, Ts};
use fsh_common::quotearg::{quotearg_buffer, QuotingStyle, QUOTING_STYLE_ARGS};

/// `LS_MINOR_PROBLEM`・`LS_FAILURE`。
const LS_MINOR_PROBLEM: u8 = 1;
pub(crate) const LS_FAILURE: u8 = 2;

/// 列の最小の幅 (名前 1 文字と区切りの空白 2 つ)。
const MIN_COLUMN_WIDTH: usize = 3;

/// 書き出す目安のバッファの大きさ。
const FLUSH_SIZE: usize = fsh_common::OUT_BUF_SIZE;

/// ACL・セキュリティコンテキストの有無 (`enum acl_type`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum AclType {
    #[default]
    None,
    LsmContextOnly,
    Yes,
}

/// 1 つのファイル (`struct fileinfo`)。
#[derive(Default)]
struct FileInfo {
    name: Vec<u8>,
    linkname: Option<Vec<u8>>,
    absolute_name: Option<Vec<u8>>,
    stat: Stat,
    filetype: FileKind,
    linkmode: u32,
    /// セキュリティコンテキスト (`None` は `?`)。
    scontext: Option<Vec<u8>>,
    stat_ok: bool,
    linkok: bool,
    acl_type: AclType,
    /// 引用が要るか (-1 は不明)。
    quoted: i8,
    /// 名前の表示幅 (0 は未計算)。
    width: usize,
}

impl FileInfo {
    fn is_directory(&self) -> bool {
        matches!(self.filetype, FileKind::Directory | FileKind::ArgDirectory)
    }

    fn is_linked_directory(&self) -> bool {
        self.is_directory() || s_isdir(self.linkmode)
    }

    /// 並べ替えに使う時刻 (生成時刻を取れなければ GNU と同じく -1 秒 -1 ナノ秒)。
    fn when(&self) -> Ts {
        if !self.stat_ok {
            return Ts::default();
        }
        self.stat.when.unwrap_or(Ts { sec: -1, nsec: -1 })
    }
}

/// 後で表示するディレクトリ (`struct pending`)。`name` が `None` は `-R` の印。
struct Pending {
    name: Option<Vec<u8>>,
    realname: Option<Vec<u8>>,
    command_line_arg: bool,
}

/// 標準出力 (書き込みのエラーは最初のものを覚えて以降を捨てる)。
struct Output {
    file: Option<File>,
    buf: Vec<u8>,
    /// 書き出したバイト数。
    written: u64,
    /// 色の指定のバイト数 (`--dired` の位置に数えない)。
    uncounted: u64,
    error: Option<io::Error>,
}

impl Output {
    #[inline]
    fn pos(&self) -> u64 {
        self.written + self.buf.len() as u64 - self.uncounted
    }

    fn flush_inner(&mut self) -> Result<(), ()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let n = self.buf.len() as u64;
        if self.error.is_none() {
            let r = match &mut self.file {
                Some(f) => f.write_all(&self.buf),
                None => Err(io::Error::from_raw_os_error(9)),
            };
            if let Err(e) = r {
                if is_broken_pipe(&e) {
                    return Err(());
                }
                self.error = Some(e);
            }
        }
        self.written += n;
        self.buf.clear();
        Ok(())
    }
}

/// 一覧の状態。
struct Ls<'a> {
    prog: &'static str,
    c: &'a Config,
    utf8: bool,
    use_strcoll: bool,
    colors: Option<Box<Colors>>,
    out: Output,
    tf: TimeFormat,
    files: Vec<FileInfo>,
    sorted: Vec<usize>,
    cwd_some_quoted: bool,
    any_has_acl: bool,
    inode_number_width: usize,
    block_size_width: usize,
    nlink_width: usize,
    scontext_width: usize,
    owner_width: usize,
    group_width: usize,
    author_width: usize,
    major_device_number_width: usize,
    minor_device_number_width: usize,
    file_size_width: usize,
    pending: Vec<Pending>,
    active_dirs: Option<HashSet<(u64, u64)>>,
    dev_ino_stack: Vec<(u64, u64)>,
    exit_status: u8,
    current_time: Ts,
    users: HashMap<u32, Option<Vec<u8>>>,
    groups: HashMap<u32, Option<Vec<u8>>>,
    dired_pos: Vec<u64>,
    subdired_pos: Vec<u64>,
    first_dir: bool,
    print_dir_name: bool,
    used_color: bool,
    check_symlink_mode: bool,
    format_needs_stat: bool,
    format_needs_type: bool,
    dereference: Deref,
    hostname: Vec<u8>,
    scontext_unsupported_dev: Option<u64>,
    acl_unsupported_dev: Option<u64>,
    long_time_width: Option<usize>,
    column_info: Vec<ColumnInfo>,
    max_idx: usize,
    tabsize: u64,
    scratch: Vec<u8>,
    /// SELinux が有効か (`is_selinux_enabled`)。
    selinux_enabled: bool,
    line: Vec<u8>,
    tmp: Vec<u8>,
    tm: fsh_common::datetime::tm::Tm,
}

#[derive(Clone, Default)]
struct ColumnInfo {
    valid_len: bool,
    line_len: usize,
    col_arr: Vec<usize>,
}

/// GNU の `file_name_concat (dir, base, NULL)`。
fn file_name_concat(dir: &[u8], base: &[u8]) -> Vec<u8> {
    let dirbase_start = last_component_start(dir);
    let dirbase = &dir[dirbase_start..];
    let dirbaselen = base_len(dirbase);
    let dirlen = dirbase_start + dirbaselen;
    let mut out = Vec::with_capacity(dirlen + 1 + base.len());
    out.extend_from_slice(&dir[..dirlen]);
    let mut base = base;
    if dirbaselen != 0 {
        if dir[dirlen - 1] != b'/' && base.first() != Some(&b'/') {
            out.push(b'/');
        }
    } else {
        while base.first() == Some(&b'/') {
            base = &base[1..];
        }
    }
    out.extend_from_slice(base);
    out
}

/// gnulib の `last_component` の位置。
fn last_component_start(name: &[u8]) -> usize {
    let mut i = 0;
    while i < name.len() && name[i] == b'/' {
        i += 1;
    }
    let mut base = i;
    let mut saw_slash = false;
    while i < name.len() {
        if name[i] == b'/' {
            saw_slash = true;
        } else if saw_slash {
            base = i;
            saw_slash = false;
        }
        i += 1;
    }
    base
}

/// gnulib の `base_len`。
fn base_len(name: &[u8]) -> usize {
    let mut len = name.len();
    while len > 1 && name[len - 1] == b'/' {
        len -= 1;
    }
    len
}

/// gnulib の `dot_or_dotdot` を `last_component` に使ったもの。
fn basename_is_dot_or_dotdot(name: &[u8]) -> bool {
    let base = &name[last_component_start(name)..];
    if base.first() == Some(&b'.') {
        let i = 1 + usize::from(base.get(1) == Some(&b'.'));
        match base.get(i) {
            None => true,
            Some(&c) => c == b'/',
        }
    } else {
        false
    }
}

/// `attach (dest, dirname, name)`。
fn attach(dirname: &[u8], name: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(dirname.len() + 1 + name.len());
    if dirname != b"." {
        out.extend_from_slice(dirname);
        if !dirname.is_empty() && !dirname.ends_with(b"/") {
            out.push(b'/');
        }
    }
    out.extend_from_slice(name);
    out
}

/// `human_readable` の結果を `out` に加える。単位の変換だけで書ける場合 (`-h` 等が無く、単位が
/// 互いに割り切れる) は直接書く (gnulib と同じく切り上げ)。
#[inline]
fn human(out: &mut Vec<u8>, n: u64, opts: u32, from: u64, to: u64) {
    if opts == 0 {
        if from == to {
            push_num(out, n);
            return;
        }
        if to > from && to % from == 0 {
            let d = to / from;
            push_num(out, n / d + u64::from(n % d != 0));
            return;
        }
        if from > to && from % to == 0 {
            if let Some(v) = n.checked_mul(from / to) {
                push_num(out, v);
                return;
            }
        }
    }
    human_readable_to(out, n, opts, from, to);
}

/// `unsigned_file_size`。
fn unsigned_file_size(size: i64) -> u64 {
    size as u64
}

/// 10 進の桁数。
fn digits(mut n: u64) -> usize {
    let mut d = 1;
    while n >= 10 {
        n /= 10;
        d += 1;
    }
    d
}

fn push_num(out: &mut Vec<u8>, n: u64) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    let mut n = n;
    loop {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(&buf[i..]);
}

/// `printf ("%*ju", width, n)`。
fn push_num_right(out: &mut Vec<u8>, n: u64, width: usize) {
    let d = digits(n);
    if width > d {
        out.resize(out.len() + width - d, b' ');
    }
    push_num(out, n);
}

/// `printf ("%*s", width, s)`。
fn push_right(out: &mut Vec<u8>, s: &[u8], width: usize) {
    let w = s.len();
    if width > w {
        out.resize(out.len() + width - w, b' ');
    }
    out.extend_from_slice(s);
}

/// RFC 3986 で引用しない文字か。
fn rfc3986(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'~' | b'-' | b'.' | b'_')
}

/// `file_escape`。
fn file_escape(out: &mut Vec<u8>, s: &[u8], path: bool) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for &c in s {
        if path && c == b'/' {
            out.push(b'/');
        } else if rfc3986(c) {
            out.push(c);
        } else {
            out.extend_from_slice(&[b'%', HEX[usize::from(c >> 4)], HEX[usize::from(c & 15)]]);
        }
    }
}

/// `printf` の `%s` に当たる、NUL を含まない名前 (表示用)。
fn quote_af(name: &[u8], utf8: bool) -> String {
    shell_quote(name, Style::Always, utf8)
}

pub fn run(
    prog: &'static str,
    c: &Config,
    locale: &Locale,
    getenv: &dyn Fn(&str) -> Option<Vec<u8>>,
) -> u8 {
    let utf8 = locale.utf8;
    let mut print_with_color = c.print_with_color;
    let mut colors = None;
    if print_with_color {
        let posix = getenv("POSIXLY_CORRECT").is_some();
        let fnmatch = |p: &[u8], s: &[u8]| Glob::new(p, false, utf8, posix).matches(s);
        match colors::parse(getenv, &fnmatch, utf8) {
            colors::Parsed::Colors(cl) => colors = Some(cl),
            colors::Parsed::NoColor { messages } => {
                for m in messages {
                    report_error_bytes(prog, &m);
                }
                print_with_color = false;
            }
        }
    }
    let mut tabsize = c.tabsize;
    if print_with_color {
        tabsize = 0;
    }
    let mut check_symlink_mode = false;
    if c.directories_first {
        check_symlink_mode = true;
    } else if let Some(cl) = &colors {
        if cl.is_colored(Ind::Orphan)
            || (cl.is_colored(Ind::Exec) && cl.symlink_as_referent)
            || (cl.is_colored(Ind::Missing) && c.format == Format::Long)
        {
            check_symlink_mode = true;
        }
    }
    let dereference = if c.dereference == Deref::Undefined {
        if c.immediate_dirs
            || c.indicator_style == IndicatorStyle::Classify
            || c.format == Format::Long
        {
            Deref::Never
        } else {
            Deref::CommandLineSymlinkToDir
        }
    } else {
        c.dereference
    };
    let format_needs_stat = matches!(c.sort_type, SortType::Time | SortType::Size)
        || c.format == Format::Long
        || c.print_scontext
        || c.print_block_size;
    let format_needs_type = !format_needs_stat
        && (c.recursive
            || print_with_color
            || c.indicator_style != IndicatorStyle::None
            || c.directories_first);
    let tz_name = getenv("TZ");
    let abmon = if c.format == Format::Long && c.abformat {
        sys::abmon()
    } else {
        None
    };
    let tf = TimeFormat::new(
        c.long_time_format.clone(),
        abmon.as_ref(),
        utf8,
        Tz::new(tz_name.as_deref()),
    );
    let line_length = c.line_length as usize;
    let mut max_idx = line_length / MIN_COLUMN_WIDTH;
    max_idx += usize::from(line_length % MIN_COLUMN_WIDTH != 0);

    let file = fsh_common::stdout_file().ok();
    let mut ls = Ls {
        prog,
        c,
        utf8,
        use_strcoll: locale.use_strcoll,
        colors: if print_with_color { colors } else { None },
        out: Output {
            file,
            buf: Vec::with_capacity(FLUSH_SIZE * 2),
            written: 0,
            uncounted: 0,
            error: None,
        },
        tf,
        files: Vec::new(),
        sorted: Vec::new(),
        cwd_some_quoted: false,
        any_has_acl: false,
        inode_number_width: 0,
        block_size_width: 0,
        nlink_width: 0,
        scontext_width: 0,
        owner_width: 0,
        group_width: 0,
        author_width: 0,
        major_device_number_width: 0,
        minor_device_number_width: 0,
        file_size_width: 0,
        pending: Vec::new(),
        active_dirs: c.recursive.then(HashSet::new),
        dev_ino_stack: Vec::new(),
        exit_status: 0,
        current_time: Ts {
            sec: i64::MIN,
            nsec: -1,
        },
        users: HashMap::new(),
        groups: HashMap::new(),
        dired_pos: Vec::new(),
        subdired_pos: Vec::new(),
        first_dir: true,
        print_dir_name: true,
        used_color: false,
        check_symlink_mode,
        format_needs_stat,
        format_needs_type,
        dereference,
        hostname: if c.print_hyperlink {
            sys::hostname()
        } else {
            Vec::new()
        },
        scontext_unsupported_dev: None,
        acl_unsupported_dev: None,
        long_time_width: None,
        column_info: Vec::new(),
        max_idx,
        tabsize,
        scratch: Vec::new(),
        selinux_enabled: (c.format == Format::Long || c.print_scontext) && sys::selinux_enabled(),
        line: Vec::new(),
        tmp: Vec::new(),
        tm: fsh_common::datetime::tm::Tm::default(),
    };
    match ls.main() {
        Ok(()) => {}
        Err(()) => return ls.exit_status,
    }
    if ls.out.flush_inner().is_err() {
        return ls.exit_status;
    }
    if let Some(e) = ls.out.error.take() {
        // GNU の close_stdout は、最後の fclose で溜まった出力を書き直して同じ原因で失敗する
        fsh_common::report_error(prog, format!("write error: {}", io_error_message(&e)));
        return LS_FAILURE;
    }
    ls.exit_status
}

/// 書き込みが EPIPE で止まったことを表す。
type Res = Result<(), ()>;

impl Ls<'_> {
    fn main(&mut self) -> Res {
        let c = self.c;
        let n_files = c.files.len();
        if n_files == 0 {
            if c.immediate_dirs {
                self.gobble_file(b".", FileKind::Directory, true, b"", None);
            } else {
                self.queue_directory(Some(b".".to_vec()), None, true);
            }
        } else {
            for f in &c.files {
                let name = fsh_common::osstr::to_bytes(f);
                self.gobble_file(&name, FileKind::Unknown, true, b"", None);
            }
        }
        if !self.files.is_empty() {
            self.sort_files();
            if !c.immediate_dirs {
                self.extract_dirs_from_files(None, true);
            }
        }
        if !self.sorted.is_empty() {
            self.print_current_files()?;
            if !self.pending.is_empty() {
                self.dired_outbyte(b'\n');
            }
        } else if n_files <= 1 && self.pending.len() == 1 {
            self.print_dir_name = false;
        }
        while let Some(p) = self.pending.pop() {
            if self.active_dirs.is_some() && p.name.is_none() {
                if let Some(di) = self.dev_ino_stack.pop() {
                    if let Some(set) = &mut self.active_dirs {
                        set.remove(&di);
                    }
                }
                continue;
            }
            let name = p.name.unwrap_or_default();
            self.print_dir(&name, p.realname.as_deref(), p.command_line_arg)?;
            self.print_dir_name = true;
        }
        if self.used_color {
            if let Some(cl) = &self.colors {
                if !(cl.get(Ind::Left) == Some(b"\x1b[") && cl.get(Ind::Right) == Some(b"m")) {
                    self.restore_default_color();
                }
            }
        }
        if c.dired {
            self.dired_dump(true);
            self.dired_dump(false);
            let name = QUOTING_STYLE_ARGS
                .iter()
                .find(|(_, s)| *s == c.quoting_style)
                .map_or("literal", |(n, _)| n);
            self.out.buf.extend_from_slice(
                format!("//DIRED-OPTIONS// --quoting-style={name}\n").as_bytes(),
            );
        }
        Ok(())
    }

    fn dired_dump(&mut self, files: bool) {
        let (prefix, pos) = if files {
            ("//DIRED//", std::mem::take(&mut self.dired_pos))
        } else {
            ("//SUBDIRED//", std::mem::take(&mut self.subdired_pos))
        };
        if pos.is_empty() {
            return;
        }
        self.out.buf.extend_from_slice(prefix.as_bytes());
        for p in pos {
            self.out.buf.push(b' ');
            push_num(&mut self.out.buf, p);
        }
        self.out.buf.push(b'\n');
    }

    /// 溜めた出力が多ければ書き出す。
    #[inline]
    fn maybe_flush(&mut self) -> Res {
        if self.out.buf.len() >= FLUSH_SIZE {
            self.out.flush_inner()?;
        }
        Ok(())
    }

    /// エラーを表示する (GNU の `error` と同じく先に標準出力を書き出す)。
    fn error(&mut self, msg: &[u8]) {
        if self.out.flush_inner().is_err() {
            fsh_common::closeout::exit(i32::from(self.exit_status));
        }
        report_error_bytes(self.prog, msg);
    }

    fn set_exit_status(&mut self, serious: bool) {
        if serious {
            self.exit_status = LS_FAILURE;
        } else if self.exit_status == 0 {
            self.exit_status = LS_MINOR_PROBLEM;
        }
    }

    /// `file_failure`。
    fn file_failure(&mut self, serious: bool, what: &str, file: &[u8], e: &io::Error) {
        let msg = format!(
            "{what} {}: {}",
            quote_af(file, self.utf8),
            io_error_message(e)
        );
        self.error(msg.as_bytes());
        self.set_exit_status(serious);
    }

    fn queue_directory(
        &mut self,
        name: Option<Vec<u8>>,
        realname: Option<Vec<u8>>,
        command_line_arg: bool,
    ) {
        self.pending.push(Pending {
            name,
            realname,
            command_line_arg,
        });
    }

    fn clear_files(&mut self) {
        self.files.clear();
        self.sorted.clear();
        self.cwd_some_quoted = false;
        self.any_has_acl = false;
        self.inode_number_width = 0;
        self.block_size_width = 0;
        self.nlink_width = 0;
        self.owner_width = 0;
        self.group_width = 0;
        self.author_width = 0;
        self.scontext_width = 0;
        self.major_device_number_width = 0;
        self.minor_device_number_width = 0;
        self.file_size_width = 0;
    }

    #[inline]
    fn dired_outbyte(&mut self, b: u8) {
        self.out.buf.push(b);
    }

    #[inline]
    fn dired_indent(&mut self) {
        if self.c.dired {
            self.out.buf.extend_from_slice(b"  ");
        }
    }

    /// `print_dir`。
    fn print_dir(&mut self, name: &[u8], realname: Option<&[u8]>, command_line_arg: bool) -> Res {
        let c = self.c;
        let mut dir = match Dir::open(name) {
            Ok(d) => d,
            Err(e) => {
                self.file_failure(command_line_arg, "cannot open directory", name, &e);
                return Ok(());
            }
        };
        if self.active_dirs.is_some() {
            let di = match dir.dev_ino() {
                Ok(di) => di,
                Err(e) => {
                    self.file_failure(
                        command_line_arg,
                        "cannot determine device and inode of",
                        name,
                        &e,
                    );
                    return Ok(());
                }
            };
            let set = self.active_dirs.as_mut().expect("active_dirs");
            if !set.insert(di) {
                let msg = format!(
                    "{}: not listing already-listed directory",
                    shell_quote(name, Style::IfNeeded, self.utf8)
                );
                self.error(msg.as_bytes());
                self.set_exit_status(true);
                return Ok(());
            }
            self.dev_ino_stack.push(di);
        }

        self.clear_files();

        if c.recursive || self.print_dir_name {
            if !self.first_dir {
                self.dired_outbyte(b'\n');
            }
            self.first_dir = false;
            self.dired_indent();
            let mut absolute_name = None;
            if c.print_hyperlink {
                absolute_name = sys::canonicalize(name);
                if absolute_name.is_none() {
                    let e = io::Error::last_os_error();
                    self.file_failure(command_line_arg, "error canonicalizing", name, &e);
                }
            }
            let shown = realname.unwrap_or(name);
            self.quote_name(
                shown,
                QuoteOpts::Dirname,
                -1,
                None,
                true,
                Some(false),
                absolute_name.as_deref(),
            );
            self.out.buf.extend_from_slice(b":\n");
        }

        let streaming = c.format == Format::OnePerLine
            && c.sort_type == SortType::None
            && !c.print_block_size
            && !c.recursive;
        let mut total_blocks: u64 = 0;
        loop {
            let ent = match dir.read() {
                None => break,
                Some(Ok(ent)) => ent,
                Some(Err(e)) => {
                    let overflow = sys::is_eoverflow(&e);
                    self.file_failure(command_line_arg, "reading directory", name, &e);
                    if overflow {
                        continue;
                    }
                    break;
                }
            };
            if self.file_ignored(ent.name) {
                continue;
            }
            let entname = ent.name.to_vec();
            let kind = ent.kind;
            let blocks = self.gobble_file(&entname, kind, false, name, Some(&dir));
            total_blocks = total_blocks.wrapping_add(blocks);
            if streaming {
                self.sort_files();
                self.print_current_files()?;
                self.clear_files();
            }
        }
        if let Err(e) = dir.close() {
            self.file_failure(command_line_arg, "closing directory", name, &e);
        }

        self.sort_files();
        if c.recursive {
            self.extract_dirs_from_files(Some(name), false);
        }
        if c.format == Format::Long || c.print_block_size {
            self.dired_indent();
            let buf = &mut self.out.buf;
            buf.extend_from_slice(b"total ");
            human(
                buf,
                total_blocks,
                c.human_output_opts,
                512,
                c.output_block_size,
            );
            buf.push(c.eolbyte);
        }
        if !self.sorted.is_empty() {
            self.print_current_files()?;
        }
        self.maybe_flush()
    }

    /// `file_ignored`。
    fn file_ignored(&self, name: &[u8]) -> bool {
        let c = self.c;
        (c.ignore_mode != IgnoreMode::Minimal
            && name.first() == Some(&b'.')
            && (c.ignore_mode == IgnoreMode::Default
                || !{
                    let i = 1 + usize::from(name.get(1) == Some(&b'.'));
                    i < name.len()
                }))
            || (c.ignore_mode == IgnoreMode::Default
                && c.hide_patterns.iter().any(|p| p.matches(name)))
            || c.ignore_patterns.iter().any(|p| p.matches(name))
    }

    fn is_colored(&self, i: Ind) -> bool {
        self.colors.as_ref().is_some_and(|cl| cl.is_colored(i))
    }

    /// `needs_quoting`。
    fn needs_quoting(&mut self, name: &[u8]) -> bool {
        let c = self.c;
        let mut buf = std::mem::take(&mut self.scratch);
        buf.clear();
        quotearg_buffer(
            &mut buf,
            name,
            c.quoting_style,
            &c.filename_these_too,
            self.utf8,
        );
        let r = buf.first() != name.first() || buf.len() != name.len();
        self.scratch = buf;
        r
    }

    fn user_name(&mut self, uid: u32) -> Option<&[u8]> {
        self.users
            .entry(uid)
            .or_insert_with(|| sys::user_name(uid))
            .as_deref()
    }

    fn group_name(&mut self, gid: u32) -> Option<&[u8]> {
        self.groups
            .entry(gid)
            .or_insert_with(|| sys::group_name(gid))
            .as_deref()
    }

    /// `format_user_width`・`format_group_width`。
    fn owner_width_of(&mut self, id: u32, group: bool) -> usize {
        let utf8 = self.utf8;
        if self.c.numeric_ids {
            return digits(u64::from(id));
        }
        let name = if group {
            self.group_name(id)
        } else {
            self.user_name(id)
        };
        match name {
            Some(n) => mbswidth(n, utf8).max(0) as usize,
            None => digits(u64::from(id)),
        }
    }

    /// `gobble_file`。ファイルを表に加え、ブロック数を返す。
    #[expect(
        clippy::too_many_lines,
        reason = "GNU の gobble_file の構造をそのまま移植している"
    )]
    fn gobble_file(
        &mut self,
        name: &[u8],
        kind: FileKind,
        command_line_arg: bool,
        dirname: &[u8],
        dir: Option<&Dir>,
    ) -> u64 {
        let c = self.c;
        let mut blocks = 0;
        let mut f = FileInfo {
            filetype: kind,
            quoted: -1,
            ..FileInfo::default()
        };
        if !self.cwd_some_quoted && c.align_variable_outer_quotes {
            let q = self.needs_quoting(name);
            f.quoted = i8::from(q);
            if q {
                self.cwd_some_quoted = true;
            }
        }

        let print_with_color = self.colors.is_some();
        let need_stat = command_line_arg
            || c.print_hyperlink
            || self.format_needs_stat
            || (kind == FileKind::Directory
                && print_with_color
                && (self.is_colored(Ind::OtherWritable)
                    || self.is_colored(Ind::Sticky)
                    || self.is_colored(Ind::StickyOtherWritable)))
            || ((c.print_inode || self.format_needs_type)
                && matches!(kind, FileKind::SymbolicLink | FileKind::Unknown)
                && (self.dereference == Deref::Always
                    || self
                        .colors
                        .as_ref()
                        .is_some_and(|cl| cl.symlink_as_referent)
                    || self.check_symlink_mode))
            || c.print_inode
            || (self.format_needs_type
                && (kind == FileKind::Unknown
                    || command_line_arg
                    || (kind == FileKind::Normal
                        && (c.indicator_style == IndicatorStyle::Classify
                            || (print_with_color
                                && (self.is_colored(Ind::Exec)
                                    || self.is_colored(Ind::Setuid)
                                    || self.is_colored(Ind::Setgid)
                                    || self.is_colored(Ind::Cap)))))));

        if need_stat {
            let full_name: Cow<[u8]> = if name.first() == Some(&b'/') || dirname.is_empty() {
                Cow::Borrowed(name)
            } else {
                Cow::Owned(attach(dirname, name))
            };
            // 相対の名前で取る (ディレクトリの記述子から。絶対パスはそのまま)
            let (sdir, sname) = if name.first() == Some(&b'/') {
                (None, name)
            } else {
                (dir, name)
            };
            if c.print_hyperlink {
                f.absolute_name = sys::canonicalize(&full_name);
                if f.absolute_name.is_none() {
                    let e = io::Error::last_os_error();
                    self.file_failure(command_line_arg, "error canonicalizing", &full_name, &e);
                }
            }
            let time = c.time_type;
            let (r, do_deref) = match self.dereference {
                Deref::Always => (sys::stat_at(sdir, sname, true, time), true),
                Deref::CommandLineArguments | Deref::CommandLineSymlinkToDir
                    if command_line_arg =>
                {
                    let r = sys::stat_at(sdir, sname, true, time);
                    if self.dereference == Deref::CommandLineArguments {
                        (r, true)
                    } else {
                        let need_lstat = match &r {
                            Err(e) => sys::is_enoent_or_eloop(e),
                            Ok(st) => !s_isdir(st.mode),
                        };
                        if need_lstat {
                            (sys::stat_at(sdir, sname, false, time), false)
                        } else {
                            (r, true)
                        }
                    }
                }
                _ => (sys::stat_at(sdir, sname, false, time), false),
            };
            let st = match r {
                Ok(st) => st,
                Err(e) => {
                    self.file_failure(command_line_arg, "cannot access", &full_name, &e);
                    if command_line_arg {
                        return 0;
                    }
                    f.name = name.to_vec();
                    self.files.push(f);
                    return 0;
                }
            };
            f.stat = st;
            f.stat_ok = true;

            if c.format == Format::Long || c.print_scontext {
                let mut have_scontext = false;
                let mut have_acl = false;
                let mut err: Option<io::Error> = None;
                // 拡張属性の一覧を 1 回で取り、`security.selinux` と ACL の有無を調べる (GNU は
                // lgetxattr と listxattr の 2 回)。取れなければ GNU と同じ順に個別に調べる
                let list = if self.scontext_unsupported_dev == Some(st.dev)
                    || self.acl_unsupported_dev == Some(st.dev)
                {
                    None
                } else {
                    sys::list_xattr(&full_name, do_deref).ok()
                };
                let con = match &list {
                    // SELinux が有効なら、一覧に無くても LSM がラベルを返しうる (FUSE・NFS 等) ので
                    // 一覧から判断しない
                    Some(l)
                        if !self.selinux_enabled && !sys::xattr_listed(l, b"security.selinux") =>
                    {
                        Err(sys::enodata())
                    }
                    _ if self.scontext_unsupported_dev == Some(st.dev) => {
                        Err(io::Error::from(io::ErrorKind::Unsupported))
                    }
                    _ => sys::getfilecon(&full_name, do_deref),
                };
                match con {
                    Ok(con) => {
                        have_scontext = con.as_slice() != b"unlabeled";
                        f.scontext = Some(con);
                    }
                    Err(e) => {
                        if sys::errno_unsupported(&e) {
                            self.scontext_unsupported_dev = Some(st.dev);
                        }
                        f.scontext = None;
                        if !(sys::errno_unsupported(&e)
                            || e.kind() == io::ErrorKind::Unsupported
                            || sys::is_enodata(&e))
                        {
                            err = Some(e);
                        }
                    }
                }
                if err.is_none()
                    && c.format == Format::Long
                    && !s_islnk(st.mode)
                    && self.acl_unsupported_dev != Some(st.dev)
                {
                    let a = match &list {
                        Some(l) => sys::acl_from_list(l, &full_name, s_isdir(st.mode)),
                        None => sys::file_has_acl(&full_name, s_isdir(st.mode)),
                    };
                    // file_has_acl_cache: 対応しないことを表すエラーならデバイスを覚える
                    if a.n <= 0 && a.errno.as_ref().is_some_and(sys::errno_unsupported) {
                        self.acl_unsupported_dev = Some(st.dev);
                    }
                    if a.n < 0 {
                        err = a.errno;
                    } else {
                        have_acl = a.n > 0;
                    }
                }
                f.acl_type = match (have_scontext, have_acl) {
                    (false, false) => AclType::None,
                    (true, false) => AclType::LsmContextOnly,
                    _ => AclType::Yes,
                };
                self.any_has_acl |= f.acl_type != AclType::None;
                if let Some(e) = err {
                    let msg = format!(
                        "{}: {}",
                        shell_quote(&full_name, Style::IfNeeded, self.utf8),
                        io_error_message(&e)
                    );
                    self.error(msg.as_bytes());
                }
            }

            if s_islnk(st.mode) && (c.format == Format::Long || self.check_symlink_mode) {
                match sys::read_link_at(sdir, sname) {
                    Ok(l) => f.linkname = Some(l),
                    Err(e) => {
                        self.file_failure(
                            command_line_arg,
                            "cannot read symbolic link",
                            &full_name,
                            &e,
                        );
                    }
                }
                if let Some(l) = &f.linkname {
                    if f.quoted == 0 {
                        let l = l.clone();
                        if self.needs_quoting(&l) {
                            f.quoted = -1;
                        }
                    }
                }
                if f.linkname.is_some()
                    && (c.indicator_style >= IndicatorStyle::FileType || self.check_symlink_mode)
                {
                    if let Ok(ls) = sys::stat_at(sdir, sname, true, TimeType::Mtime) {
                        f.linkok = true;
                        f.linkmode = ls.mode;
                    }
                }
            }

            f.filetype = if s_islnk(st.mode) {
                FileKind::SymbolicLink
            } else if s_isdir(st.mode) {
                if command_line_arg && !c.immediate_dirs {
                    FileKind::ArgDirectory
                } else {
                    FileKind::Directory
                }
            } else {
                FileKind::Normal
            };

            blocks = st.blocks;
            if c.format == Format::Long || c.print_block_size {
                let mut b = std::mem::take(&mut self.scratch);
                b.clear();
                human(
                    &mut b,
                    blocks,
                    c.human_output_opts,
                    512,
                    c.output_block_size,
                );
                self.block_size_width = self.block_size_width.max(b.len());
                self.scratch = b;
            }
            if c.format == Format::Long {
                if c.print_owner {
                    let w = self.owner_width_of(st.uid, false);
                    self.owner_width = self.owner_width.max(w);
                }
                if c.print_group {
                    let w = self.owner_width_of(st.gid, true);
                    self.group_width = self.group_width.max(w);
                }
                if c.print_author {
                    let w = self.owner_width_of(st.uid, false);
                    self.author_width = self.author_width.max(w);
                }
            }
            if c.print_scontext {
                let len = f.scontext.as_ref().map_or(1, Vec::len);
                self.scontext_width = self.scontext_width.max(len);
            }
            if c.format == Format::Long {
                self.nlink_width = self.nlink_width.max(digits(st.nlink));
                if s_ischr(st.mode) || s_isblk(st.mode) {
                    let ma = digits(sys::major(st.rdev));
                    let mi = digits(sys::minor(st.rdev));
                    self.major_device_number_width = self.major_device_number_width.max(ma);
                    self.minor_device_number_width = self.minor_device_number_width.max(mi);
                    let len = self.major_device_number_width + 2 + self.minor_device_number_width;
                    self.file_size_width = self.file_size_width.max(len);
                } else {
                    let mut b = std::mem::take(&mut self.scratch);
                    b.clear();
                    human(
                        &mut b,
                        unsigned_file_size(st.size),
                        c.file_human_output_opts,
                        1,
                        c.file_output_block_size,
                    );
                    self.file_size_width = self.file_size_width.max(b.len());
                    self.scratch = b;
                }
            }
        }
        if c.print_inode {
            self.inode_number_width = self.inode_number_width.max(digits(f.stat.ino));
        }
        f.name = name.to_vec();
        self.files.push(f);
        blocks
    }

    /// `extract_dirs_from_files`。
    fn extract_dirs_from_files(&mut self, dirname: Option<&[u8]>, command_line_arg: bool) {
        let ignore_dot_and_dot_dot = dirname.is_some();
        if let Some(d) = dirname {
            if self.active_dirs.is_some() {
                self.queue_directory(None, Some(d.to_vec()), false);
            }
        }
        for i in (0..self.sorted.len()).rev() {
            let f = &self.files[self.sorted[i]];
            if f.is_directory() && (!ignore_dot_and_dot_dot || !basename_is_dot_or_dotdot(&f.name))
            {
                let name = match dirname {
                    Some(d) if f.name.first() != Some(&b'/') => file_name_concat(d, &f.name),
                    _ => f.name.clone(),
                };
                let realname = f.linkname.clone();
                self.queue_directory(Some(name), realname, command_line_arg);
            }
        }
        let files = &self.files;
        self.sorted
            .retain(|&i| files[i].filetype != FileKind::ArgDirectory);
    }

    /// 名前の比較 (`xstrcoll` か `strcmp`)。
    fn name_cmp(
        use_strcoll: bool,
        failed: &mut Option<(Vec<u8>, Vec<u8>, io::Error)>,
    ) -> impl FnMut(&[u8], &[u8]) -> Ordering + '_ {
        move |a, b| {
            if !use_strcoll {
                return a.cmp(b);
            }
            match sys::strcoll(a, b) {
                Ok(o) => o,
                Err(e) => {
                    if failed.is_none() {
                        *failed = Some((a.to_vec(), b.to_vec(), e));
                    }
                    a.cmp(b)
                }
            }
        }
    }

    /// `sort_files`。
    fn sort_files(&mut self) {
        let c = self.c;
        self.sorted.clear();
        self.sorted.extend(0..self.files.len());
        // 名前の幅を覚えておく (`update_current_files_info`)
        if c.sort_type == SortType::Width
            || (c.line_length != 0 && matches!(c.format, Format::ManyPerLine | Format::Horizontal))
        {
            for i in 0..self.files.len() {
                let w = self.fileinfo_name_width(i);
                self.files[i].width = w;
            }
        }
        if c.sort_type == SortType::None {
            return;
        }
        let mut failed = None;
        let use_strcoll = self.use_strcoll && c.sort_type != SortType::Version;
        self.sort_with(use_strcoll, &mut failed);
        if let Some((a, b, e)) = failed {
            let msg = format!(
                "cannot compare file names {} and {}: {}",
                locale_quote_bytes(&a, self.utf8),
                locale_quote_bytes(&b, self.utf8),
                io_error_message(&e)
            );
            self.error(msg.as_bytes());
            self.set_exit_status(false);
            self.sorted.clear();
            self.sorted.extend(0..self.files.len());
            let mut none = None;
            self.sort_with(false, &mut none);
        }
    }

    fn sort_with(&mut self, use_strcoll: bool, failed: &mut Option<(Vec<u8>, Vec<u8>, io::Error)>) {
        let c = self.c;
        let files = &self.files;
        let mut cmp = Self::name_cmp(use_strcoll, failed);
        let sort_type = c.sort_type;
        let key = |a: &FileInfo, b: &FileInfo, cmp: &mut dyn FnMut(&[u8], &[u8]) -> Ordering| {
            match sort_type {
                SortType::Name => cmp(&a.name, &b.name),
                SortType::Extension => {
                    let ext = |n: &[u8]| -> usize {
                        n.iter().rposition(|&ch| ch == b'.').unwrap_or(n.len())
                    };
                    let (ea, eb) = (&a.name[ext(&a.name)..], &b.name[ext(&b.name)..]);
                    cmp(ea, eb).then_with(|| cmp(&a.name, &b.name))
                }
                SortType::Width => a.width.cmp(&b.width).then_with(|| cmp(&a.name, &b.name)),
                SortType::Size => b
                    .stat
                    .size
                    .cmp(&a.stat.size)
                    .then_with(|| cmp(&a.name, &b.name)),
                SortType::Version => fsh_common::filevercmp::filevercmp(&a.name, &b.name)
                    .then_with(|| a.name.cmp(&b.name)),
                SortType::Time => b.when().cmp(&a.when()).then_with(|| cmp(&a.name, &b.name)),
                SortType::None => Ordering::Equal,
            }
        };
        let reverse = c.sort_reverse;
        let dirs_first = c.directories_first;
        if !use_strcoll && !dirs_first && sort_type == SortType::Name {
            // よくある場合 (名前のバイト順) は比較を直接書く
            if reverse {
                self.sorted
                    .sort_by(|&ia, &ib| files[ib].name.cmp(&files[ia].name));
            } else {
                self.sorted
                    .sort_by(|&ia, &ib| files[ia].name.cmp(&files[ib].name));
            }
            return;
        }
        self.sorted.sort_by(|&ia, &ib| {
            let (a, b) = (&files[ia], &files[ib]);
            if dirs_first {
                let d = b.is_linked_directory().cmp(&a.is_linked_directory());
                if d != Ordering::Equal {
                    return d;
                }
            }
            if reverse {
                key(b, a, &mut cmp)
            } else {
                key(a, b, &mut cmp)
            }
        });
    }

    /// `fileinfo_name_width`。
    fn fileinfo_name_width(&mut self, i: usize) -> usize {
        let f = &self.files[i];
        if f.width != 0 {
            return f.width;
        }
        let quoted = f.quoted;
        let name = std::mem::take(&mut self.files[i].name);
        let (_, width, pad) = self.quote_name_buf(&name, QuoteOpts::Filename, quoted, true);
        self.files[i].name = name;
        width + usize::from(pad)
    }

    /// `quote_name_buf`。引用した名前を `self.scratch` に置き (引用が要らなければ空のまま)、
    /// (引用したか, 表示幅, 前に空白を入れるか) を返す。
    fn quote_name_buf(
        &mut self,
        name: &[u8],
        opts: QuoteOpts,
        needs_general_quoting: i8,
        want_width: bool,
    ) -> (bool, usize, bool) {
        let c = self.c;
        let utf8 = self.utf8;
        let qs = c.quoting_style;
        let these_too: &[u8] = match opts {
            QuoteOpts::Filename => &c.filename_these_too,
            QuoteOpts::Dirname => b":",
        };
        let needs_further_quoting = c.qmark_funny_chars
            && matches!(
                qs,
                QuotingStyle::Shell | QuotingStyle::ShellAlways | QuotingStyle::Literal
            );
        let mut buf = std::mem::take(&mut self.scratch);
        buf.clear();
        let quoted;
        let mut use_buf = false;
        // literal の引用は何も変えない (`quote_these_too` も使われない)
        if needs_general_quoting != 0 && qs != QuotingStyle::Literal {
            quotearg_buffer(&mut buf, name, qs, these_too, utf8);
            quoted = buf.first() != name.first() || buf.len() != name.len();
            use_buf = true;
        } else {
            quoted = false;
            if needs_further_quoting {
                buf.extend_from_slice(name);
                use_buf = true;
            }
        }
        let mut displayed_width = 0;
        if needs_further_quoting {
            if utf8 {
                let src = std::mem::take(&mut buf);
                let mut i = 0;
                while i < src.len() {
                    let ch = src[i];
                    if (0x20..0x7f).contains(&ch) {
                        buf.push(ch);
                        displayed_width += 1;
                        i += 1;
                        continue;
                    }
                    match decode_utf8(&src[i..]) {
                        Utf8::Invalid => {
                            buf.push(b'?');
                            displayed_width += 1;
                            i += 1;
                        }
                        Utf8::Incomplete => {
                            buf.push(b'?');
                            displayed_width += 1;
                            i = src.len();
                        }
                        Utf8::Char(ch, len) => {
                            match char_width(ch) {
                                Some(w) => {
                                    buf.extend_from_slice(&src[i..i + len]);
                                    displayed_width += w;
                                }
                                None => {
                                    buf.push(b'?');
                                    displayed_width += 1;
                                }
                            }
                            i += len;
                        }
                    }
                }
            } else {
                for b in &mut buf {
                    if !(0x20..0x7f).contains(b) {
                        *b = b'?';
                    }
                }
                displayed_width = buf.len();
            }
        } else if want_width {
            let s: &[u8] = if use_buf { &buf } else { name };
            displayed_width = if utf8 {
                mbswidth(s, true).max(0) as usize
            } else {
                s.iter().filter(|b| (0x20..0x7f).contains(*b)).count()
            };
        }
        if !use_buf {
            buf.clear();
        }
        self.scratch = buf;
        let pad = c.align_variable_outer_quotes && self.cwd_some_quoted && !quoted;
        (use_buf, displayed_width, pad)
    }

    /// `quote_name`。表示したバイト数 (前の空白を含む) を返す。`stack` は `--dired` の位置を
    /// 記録する先 (`Some(true)` は名前、`Some(false)` はディレクトリの見出し)。
    #[expect(clippy::too_many_arguments, reason = "GNU の quote_name と同じ引数")]
    fn quote_name(
        &mut self,
        name: &[u8],
        opts: QuoteOpts,
        needs_general_quoting: i8,
        color: Option<ColorRef>,
        allow_pad: bool,
        stack: Option<bool>,
        absolute_name: Option<&[u8]>,
    ) -> usize {
        let (use_buf, _, pad) = self.quote_name_buf(name, opts, needs_general_quoting, false);
        let buf = std::mem::take(&mut self.scratch);
        let text: &[u8] = if use_buf { &buf } else { name };
        let len = text.len();
        if pad && allow_pad {
            self.dired_outbyte(b' ');
        }
        if let Some(col) = color {
            self.print_color_indicator(col);
        }
        let mut skip_quotes = false;
        if let Some(abs) = absolute_name {
            if self.c.align_variable_outer_quotes && self.cwd_some_quoted && !pad {
                skip_quotes = true;
                self.out.buf.push(text[0]);
            }
            let out = &mut self.out.buf;
            out.extend_from_slice(b"\x1b]8;;file://");
            let host = self.hostname.clone();
            file_escape(out, &host, false);
            if abs.first() != Some(&b'/') {
                out.push(b'/');
            }
            file_escape(out, abs, true);
            out.push(7);
        }
        let pos = self.out.pos();
        if let Some(files) = stack {
            if self.c.dired {
                if files {
                    self.dired_pos.push(pos);
                } else {
                    self.subdired_pos.push(pos);
                }
            }
        }
        let s = usize::from(skip_quotes);
        self.out.buf.extend_from_slice(&text[s..len - s]);
        if let Some(files) = stack {
            if self.c.dired {
                // GNU は引用符を省いたときも `len` だけ進める
                let end = pos + len as u64;
                if files {
                    self.dired_pos.push(end);
                } else {
                    self.subdired_pos.push(end);
                }
            }
        }
        if absolute_name.is_some() {
            self.out.buf.extend_from_slice(b"\x1b]8;;\x07");
            if skip_quotes {
                self.out.buf.push(text[len - 1]);
            }
        }
        self.scratch = buf;
        len + usize::from(pad)
    }

    /// `print_name_with_quoting`。
    fn print_name_with_quoting(
        &mut self,
        fi: usize,
        symlink_target: bool,
        stack: Option<bool>,
        start_col: usize,
    ) -> usize {
        let color = if self.colors.is_some() {
            self.get_color_indicator(fi, symlink_target)
        } else {
            None
        };
        let used_color_this_time =
            self.colors.is_some() && (color.is_some() || self.is_colored(Ind::Norm));
        let f = &mut self.files[fi];
        let name = if symlink_target {
            f.linkname.take().unwrap_or_default()
        } else {
            std::mem::take(&mut f.name)
        };
        let abs = f.absolute_name.take();
        let quoted = f.quoted;
        let len = self.quote_name(
            &name,
            QuoteOpts::Filename,
            quoted,
            color,
            !symlink_target,
            stack,
            abs.as_deref(),
        );
        let f = &mut self.files[fi];
        if symlink_target {
            f.linkname = Some(name);
        } else {
            f.name = name;
        }
        f.absolute_name = abs;
        if used_color_this_time {
            self.prep_non_filename_text();
            let ll = self.c.line_length as usize;
            if ll != 0 && start_col / ll != (start_col + len).saturating_sub(1) / ll {
                self.put_indicator(Ind::ClrToEol);
            }
        }
        len
    }

    fn put_color_bytes(&mut self, s: &[u8]) {
        self.out.buf.extend_from_slice(s);
        self.out.uncounted += s.len() as u64;
    }

    /// `put_indicator`。
    fn put_indicator(&mut self, i: Ind) {
        if !self.used_color {
            self.used_color = true;
            self.prep_non_filename_text();
        }
        let s = self
            .colors
            .as_ref()
            .and_then(|cl| cl.get(i))
            .unwrap_or_default()
            .to_vec();
        self.put_color_bytes(&s);
    }

    fn put_seq(&mut self, s: &[u8]) {
        if !self.used_color {
            self.used_color = true;
            self.prep_non_filename_text();
        }
        self.put_color_bytes(s);
    }

    /// `prep_non_filename_text`。
    fn prep_non_filename_text(&mut self) {
        if self
            .colors
            .as_ref()
            .is_some_and(|cl| cl.get(Ind::End).is_some())
        {
            self.put_indicator(Ind::End);
        } else {
            self.put_indicator(Ind::Left);
            self.put_indicator(Ind::Reset);
            self.put_indicator(Ind::Right);
        }
    }

    fn restore_default_color(&mut self) {
        self.put_indicator(Ind::Left);
        self.put_indicator(Ind::Right);
    }

    fn set_normal_color(&mut self) {
        if self.is_colored(Ind::Norm) {
            self.put_indicator(Ind::Left);
            self.put_indicator(Ind::Norm);
            self.put_indicator(Ind::Right);
        }
    }

    /// `print_color_indicator`。
    fn print_color_indicator(&mut self, col: ColorRef) {
        if self.is_colored(Ind::Norm) {
            self.restore_default_color();
        }
        self.put_indicator(Ind::Left);
        let seq = {
            let cl = self.colors.as_ref().expect("colors");
            match col {
                ColorRef::Ind(i) => cl.get(i).unwrap_or_default().to_vec(),
                ColorRef::Ext(k) => cl.exts[k].seq.clone(),
            }
        };
        self.put_seq(&seq);
        self.put_indicator(Ind::Right);
    }

    /// `get_color_indicator`。
    fn get_color_indicator(&self, fi: usize, symlink_target: bool) -> Option<ColorRef> {
        let cl = self.colors.as_ref()?;
        let f = &self.files[fi];
        let (name, mode, linkok): (&[u8], u32, i8) = if symlink_target {
            (
                f.linkname.as_deref().unwrap_or_default(),
                f.linkmode,
                if f.linkok { 0 } else { -1 },
            )
        } else {
            let mode = if cl.symlink_as_referent && f.linkok {
                f.linkmode
            } else {
                f.stat.mode
            };
            (&f.name, mode, i8::from(f.linkok))
        };
        let mut ty = if linkok == -1 && cl.is_colored(Ind::Missing) {
            Ind::Missing
        } else if !f.stat_ok {
            match f.filetype {
                FileKind::Unknown => Ind::Orphan,
                FileKind::Fifo => Ind::Fifo,
                FileKind::CharDev => Ind::Chr,
                FileKind::Directory | FileKind::ArgDirectory => Ind::Dir,
                FileKind::BlockDev => Ind::Blk,
                FileKind::Normal | FileKind::Whiteout => Ind::File,
                FileKind::SymbolicLink => Ind::Link,
                FileKind::Sock => Ind::Sock,
            }
        } else if s_isreg(mode) {
            if mode & S_ISUID != 0 && cl.is_colored(Ind::Setuid) {
                Ind::Setuid
            } else if mode & S_ISGID != 0 && cl.is_colored(Ind::Setgid) {
                Ind::Setgid
            } else if mode & S_IXUGO != 0 && cl.is_colored(Ind::Exec) {
                // has_capability は常に偽 (libcap を使わない GNU と同じ)
                Ind::Exec
            } else if f.stat.nlink > 1 && cl.is_colored(Ind::MultiHardlink) {
                Ind::MultiHardlink
            } else {
                Ind::File
            }
        } else if s_isdir(mode) {
            if mode & S_ISVTX != 0 && mode & S_IWOTH != 0 && cl.is_colored(Ind::StickyOtherWritable)
            {
                Ind::StickyOtherWritable
            } else if mode & S_IWOTH != 0 && cl.is_colored(Ind::OtherWritable) {
                Ind::OtherWritable
            } else if mode & S_ISVTX != 0 && cl.is_colored(Ind::Sticky) {
                Ind::Sticky
            } else {
                Ind::Dir
            }
        } else if s_islnk(mode) {
            Ind::Link
        } else if s_isfifo(mode) {
            Ind::Fifo
        } else if s_issock(mode) {
            Ind::Sock
        } else if s_isblk(mode) {
            Ind::Blk
        } else if s_ischr(mode) {
            Ind::Chr
        } else {
            Ind::Orphan
        };
        let mut ext = None;
        if ty == Ind::File {
            ext = cl.ext_color(name);
        }
        if ty == Ind::Link && linkok == 0 && (cl.symlink_as_referent || cl.is_colored(Ind::Orphan))
        {
            ty = Ind::Orphan;
        }
        match ext {
            Some(k) => Some(ColorRef::Ext(k)),
            None => cl.get(ty).map(|_| ColorRef::Ind(ty)),
        }
    }

    /// `get_type_indicator`。
    fn type_indicator(&self, stat_ok: bool, mode: u32, ty: FileKind) -> u8 {
        let style = self.c.indicator_style;
        if if stat_ok {
            s_isreg(mode)
        } else {
            ty == FileKind::Normal
        } {
            if stat_ok && style == IndicatorStyle::Classify && mode & S_IXUGO != 0 {
                b'*'
            } else {
                0
            }
        } else if if stat_ok {
            s_isdir(mode)
        } else {
            matches!(ty, FileKind::Directory | FileKind::ArgDirectory)
        } {
            b'/'
        } else if style == IndicatorStyle::Slash {
            0
        } else if if stat_ok {
            s_islnk(mode)
        } else {
            ty == FileKind::SymbolicLink
        } {
            b'@'
        } else if if stat_ok {
            s_isfifo(mode)
        } else {
            ty == FileKind::Fifo
        } {
            b'|'
        } else if if stat_ok {
            s_issock(mode)
        } else {
            ty == FileKind::Sock
        } {
            b'='
        } else {
            0
        }
    }

    fn print_type_indicator(&mut self, stat_ok: bool, mode: u32, ty: FileKind) -> bool {
        let ch = self.type_indicator(stat_ok, mode, ty);
        if ch != 0 {
            self.dired_outbyte(ch);
        }
        ch != 0
    }

    /// `format_inode`。
    fn format_inode(f: &FileInfo, out: &mut Vec<u8>) {
        if f.stat_ok && f.stat.ino != 0 {
            push_num(out, f.stat.ino);
        } else {
            out.push(b'?');
        }
    }

    fn blocks_str(&self, f: &FileInfo, out: &mut Vec<u8>) {
        if f.stat_ok {
            human(
                out,
                f.stat.blocks,
                self.c.human_output_opts,
                512,
                self.c.output_block_size,
            );
        } else {
            out.push(b'?');
        }
    }

    /// `print_file_name_and_frills`。
    fn print_file_name_and_frills(&mut self, fi: usize, start_col: usize) -> usize {
        let c = self.c;
        self.set_normal_color();
        let commas = c.format == Format::WithCommas;
        if c.print_inode {
            let mut t = Vec::new();
            Self::format_inode(&self.files[fi], &mut t);
            let w = if commas { 0 } else { self.inode_number_width };
            push_right(&mut self.out.buf, &t, w);
            self.out.buf.push(b' ');
        }
        if c.print_block_size {
            let mut t = Vec::new();
            self.blocks_str(&self.files[fi], &mut t);
            let w = if commas { 0 } else { self.block_size_width };
            push_right(&mut self.out.buf, &t, w);
            self.out.buf.push(b' ');
        }
        if c.print_scontext {
            let s = self.files[fi]
                .scontext
                .clone()
                .unwrap_or_else(|| b"?".to_vec());
            let w = if commas { 0 } else { self.scontext_width };
            push_right(&mut self.out.buf, &s, w);
            self.out.buf.push(b' ');
        }
        let mut width = self.print_name_with_quoting(fi, false, None, start_col);
        if c.indicator_style != IndicatorStyle::None {
            let f = &self.files[fi];
            let (ok, mode, ty) = (f.stat_ok, f.stat.mode, f.filetype);
            width += usize::from(self.print_type_indicator(ok, mode, ty));
        }
        width
    }

    /// `length_of_file_name_and_frills`。
    fn length_of_file_name_and_frills(&mut self, fi: usize) -> usize {
        let c = self.c;
        let commas = c.format == Format::WithCommas;
        let mut len = 0;
        if c.print_inode {
            len += 1 + if commas {
                digits(self.files[fi].stat.ino)
            } else {
                self.inode_number_width
            };
        }
        if c.print_block_size {
            len += 1 + if commas {
                let mut t = Vec::new();
                self.blocks_str(&self.files[fi], &mut t);
                t.len()
            } else {
                self.block_size_width
            };
        }
        if c.print_scontext {
            len += 1 + if commas {
                self.files[fi].scontext.as_ref().map_or(1, Vec::len)
            } else {
                self.scontext_width
            };
        }
        len += self.fileinfo_name_width(fi);
        if c.indicator_style != IndicatorStyle::None {
            let f = &self.files[fi];
            len += usize::from(self.type_indicator(f.stat_ok, f.stat.mode, f.filetype) != 0);
        }
        len
    }

    /// `print_current_files`。
    fn print_current_files(&mut self) -> Res {
        let c = self.c;
        match c.format {
            Format::OnePerLine => {
                for k in 0..self.sorted.len() {
                    let fi = self.sorted[k];
                    self.print_file_name_and_frills(fi, 0);
                    self.out.buf.push(c.eolbyte);
                    self.maybe_flush()?;
                }
            }
            Format::ManyPerLine => {
                if c.line_length == 0 {
                    self.print_with_separator(b' ')?;
                } else {
                    self.print_many_per_line()?;
                }
            }
            Format::Horizontal => {
                if c.line_length == 0 {
                    self.print_with_separator(b' ')?;
                } else {
                    self.print_horizontal()?;
                }
            }
            Format::WithCommas => self.print_with_separator(b',')?,
            Format::Long => {
                for k in 0..self.sorted.len() {
                    let fi = self.sorted[k];
                    self.set_normal_color();
                    self.print_long_format(fi);
                    self.out.buf.push(c.eolbyte);
                    self.maybe_flush()?;
                }
            }
        }
        Ok(())
    }

    /// `long_time_expected_width`。
    fn long_time_expected_width(&mut self) -> usize {
        if let Some(w) = self.long_time_width {
            return w;
        }
        let mut w = 0;
        let mut tm = fsh_common::datetime::tm::Tm::default();
        if sys::localtime_into(0, &mut tm) {
            let mut buf = Vec::new();
            if let Some(n) = self.tf.format(&mut buf, &tm, 0, 0, false) {
                if n != 0 {
                    w = mbswidth(&buf, self.utf8).max(0) as usize;
                }
            }
        }
        self.long_time_width = Some(w);
        w
    }

    /// `format_user_or_group` (名前があれば名前と空白、無ければ番号を右に揃える)。
    fn format_user_or_group(
        out: &mut Vec<u8>,
        name: Option<&[u8]>,
        id: u64,
        width: usize,
        utf8: bool,
    ) {
        match name {
            Some(n) => {
                out.extend_from_slice(n);
                let w = mbswidth(n, utf8).max(0) as usize;
                let pad = width.saturating_sub(w);
                out.resize(out.len() + pad + 1, b' ');
            }
            None => {
                let mut t = Vec::new();
                push_num(&mut t, id);
                push_right(out, &t, width);
                out.push(b' ');
            }
        }
    }

    fn format_owner(&mut self, id: u32, width: usize, stat_ok: bool, group: bool) {
        let utf8 = self.utf8;
        let name: Option<&[u8]> = if !stat_ok {
            Some(b"?")
        } else if self.c.numeric_ids {
            None
        } else if group {
            self.groups
                .entry(id)
                .or_insert_with(|| sys::group_name(id))
                .as_deref()
        } else {
            self.users
                .entry(id)
                .or_insert_with(|| sys::user_name(id))
                .as_deref()
        };
        Self::format_user_or_group(&mut self.out.buf, name, u64::from(id), width, utf8);
    }

    /// `print_long_format`。
    #[expect(
        clippy::too_many_lines,
        reason = "GNU の print_long_format の構造をそのまま移植している"
    )]
    fn print_long_format(&mut self, fi: usize) {
        let c = self.c;
        let utf8 = self.utf8;
        let f = &self.files[fi];
        let stat_ok = f.stat_ok;
        let st = f.stat;
        let filetype = f.filetype;
        let mut modebuf: [u8; 11] = if stat_ok {
            filemodestring(st.mode)
        } else {
            let mut m = [b'?'; 11];
            m[0] = b"?pcdb-lswd"[filetype as usize];
            m
        };
        let mode_len = if !self.any_has_acl {
            10
        } else {
            match f.acl_type {
                AclType::LsmContextOnly => modebuf[10] = b'.',
                AclType::Yes => modebuf[10] = b'+',
                AclType::None => {}
            }
            11
        };
        let (when, btime_ok) = match st.when {
            Some(t) => (t, true),
            None => (Ts { sec: -1, nsec: -1 }, c.time_type != TimeType::Btime),
        };

        let mut p = std::mem::take(&mut self.line);
        let mut t = std::mem::take(&mut self.tmp);
        p.clear();
        if c.print_inode {
            if stat_ok && st.ino != 0 {
                push_num_right(&mut p, st.ino, self.inode_number_width);
            } else {
                push_right(&mut p, b"?", self.inode_number_width);
            }
            p.push(b' ');
        }
        if c.print_block_size {
            t.clear();
            self.blocks_str(f, &mut t);
            push_right(&mut p, &t, self.block_size_width);
            p.push(b' ');
        }
        p.extend_from_slice(&modebuf[..mode_len]);
        p.push(b' ');
        if stat_ok {
            push_num_right(&mut p, st.nlink, self.nlink_width);
        } else {
            push_right(&mut p, b"?", self.nlink_width);
        }
        p.push(b' ');

        self.dired_indent();
        if c.print_owner || c.print_group || c.print_author || c.print_scontext {
            self.out.buf.extend_from_slice(&p);
            p.clear();
            if c.print_owner {
                self.format_owner(st.uid, self.owner_width, stat_ok, false);
            }
            if c.print_group {
                self.format_owner(st.gid, self.group_width, stat_ok, true);
            }
            if c.print_author {
                self.format_owner(st.uid, self.author_width, stat_ok, false);
            }
            if c.print_scontext {
                let s = self.files[fi].scontext.as_deref().unwrap_or(b"?");
                Self::format_user_or_group(
                    &mut self.out.buf,
                    Some(s),
                    0,
                    self.scontext_width,
                    utf8,
                );
            }
        }

        if stat_ok && (s_ischr(st.mode) || s_isblk(st.mode)) {
            let blanks_width = self.file_size_width as isize
                - (self.major_device_number_width + 2 + self.minor_device_number_width) as isize;
            push_num_right(
                &mut p,
                sys::major(st.rdev),
                self.major_device_number_width + blanks_width.max(0) as usize,
            );
            p.extend_from_slice(b", ");
            push_num_right(&mut p, sys::minor(st.rdev), self.minor_device_number_width);
            p.push(b' ');
        } else {
            t.clear();
            if stat_ok {
                human(
                    &mut t,
                    unsigned_file_size(st.size),
                    c.file_human_output_opts,
                    1,
                    c.file_output_block_size,
                );
            } else {
                t.push(b'?');
            }
            push_right(&mut p, &t, self.file_size_width);
            p.push(b' ');
        }

        let mut done = false;
        if stat_ok && btime_ok && sys::localtime_into(when.sec, &mut self.tm) {
            if self.current_time < when {
                self.current_time = Ts::from_now();
            }
            let six_months_ago = Ts {
                sec: self.current_time.sec - 31_556_952 / 2,
                nsec: self.current_time.nsec,
            };
            let recent = six_months_ago < when && when < self.current_time;
            let start = p.len();
            match self
                .tf
                .format(&mut p, &self.tm, when.sec, when.nsec, recent)
            {
                Some(_) => {
                    p.push(b' ');
                    done = true;
                }
                None => p.truncate(start),
            }
        }
        if !done {
            let w = self.long_time_expected_width();
            t.clear();
            if !stat_ok || !btime_ok {
                t.push(b'?');
            } else {
                t.extend_from_slice(when.sec.to_string().as_bytes());
            }
            push_right(&mut p, &t, w);
            p.push(b' ');
        }
        self.tmp = t;
        self.out.buf.extend_from_slice(&p);
        let start_col = p.len();
        self.line = p;
        let w = self.print_name_with_quoting(fi, false, Some(true), start_col);
        let f = &self.files[fi];
        if f.filetype == FileKind::SymbolicLink {
            if f.linkname.is_some() {
                let linkmode = f.linkmode;
                self.out.buf.extend_from_slice(b" -> ");
                self.print_name_with_quoting(fi, true, None, start_col + w + 4);
                if c.indicator_style != IndicatorStyle::None {
                    self.print_type_indicator(true, linkmode, FileKind::Unknown);
                }
            }
        } else if c.indicator_style != IndicatorStyle::None {
            let (ok, mode, ty) = (f.stat_ok, f.stat.mode, f.filetype);
            self.print_type_indicator(ok, mode, ty);
        }
    }

    /// `print_many_per_line`。
    fn print_many_per_line(&mut self) -> Res {
        let n = self.sorted.len();
        let cols = self.calculate_columns(true);
        let rows = n / cols + usize::from(n % cols != 0);
        for row in 0..rows {
            let mut col = 0;
            let mut filesno = row;
            let mut pos = 0;
            loop {
                let fi = self.sorted[filesno];
                let name_length = self.length_of_file_name_and_frills(fi);
                let max_name_length = self.column_info[cols - 1].col_arr[col];
                col += 1;
                self.print_file_name_and_frills(fi, pos);
                filesno += rows;
                if filesno >= n {
                    break;
                }
                self.indent(pos + name_length, pos + max_name_length);
                pos += max_name_length;
            }
            self.out.buf.push(self.c.eolbyte);
            self.maybe_flush()?;
        }
        Ok(())
    }

    /// `print_horizontal`。
    fn print_horizontal(&mut self) -> Res {
        let n = self.sorted.len();
        let mut pos = 0;
        let cols = self.calculate_columns(false);
        let fi = self.sorted[0];
        let mut name_length = self.length_of_file_name_and_frills(fi);
        let mut max_name_length = self.column_info[cols - 1].col_arr[0];
        self.print_file_name_and_frills(fi, 0);
        for filesno in 1..n {
            let col = filesno % cols;
            if col == 0 {
                self.out.buf.push(self.c.eolbyte);
                self.maybe_flush()?;
                pos = 0;
            } else {
                self.indent(pos + name_length, pos + max_name_length);
                pos += max_name_length;
            }
            let fi = self.sorted[filesno];
            self.print_file_name_and_frills(fi, pos);
            name_length = self.length_of_file_name_and_frills(fi);
            max_name_length = self.column_info[cols - 1].col_arr[col];
        }
        self.out.buf.push(self.c.eolbyte);
        self.maybe_flush()
    }

    /// `print_with_separator`。
    fn print_with_separator(&mut self, sep: u8) -> Res {
        let line_length = self.c.line_length as usize;
        let mut pos: usize = 0;
        for filesno in 0..self.sorted.len() {
            let fi = self.sorted[filesno];
            let len = if line_length != 0 {
                self.length_of_file_name_and_frills(fi)
            } else {
                0
            };
            if filesno != 0 {
                let separator = if line_length == 0
                    || (pos + len + 2 < line_length && pos <= usize::MAX - len - 2)
                {
                    pos += 2;
                    b' '
                } else {
                    pos = 0;
                    self.c.eolbyte
                };
                self.out.buf.push(sep);
                self.out.buf.push(separator);
            }
            self.print_file_name_and_frills(fi, pos);
            pos += len;
            self.maybe_flush()?;
        }
        self.out.buf.push(self.c.eolbyte);
        Ok(())
    }

    /// `indent`。
    fn indent(&mut self, mut from: usize, to: usize) {
        let tabsize = self.tabsize as usize;
        while from < to {
            if tabsize != 0 && to / tabsize > (from + 1) / tabsize {
                self.out.buf.push(b'\t');
                from += tabsize - from % tabsize;
            } else {
                self.out.buf.push(b' ');
                from += 1;
            }
        }
    }

    /// `init_column_info` と `calculate_columns`。
    fn calculate_columns(&mut self, by_columns: bool) -> usize {
        let n = self.sorted.len();
        let line_length = self.c.line_length as usize;
        let max_cols = if 0 < self.max_idx && self.max_idx < n {
            self.max_idx
        } else {
            n
        };
        if self.column_info.len() < max_cols {
            self.column_info.resize(max_cols, ColumnInfo::default());
        }
        for (i, ci) in self.column_info[..max_cols].iter_mut().enumerate() {
            ci.valid_len = true;
            ci.line_len = (i + 1) * MIN_COLUMN_WIDTH;
            ci.col_arr.clear();
            ci.col_arr.resize(i + 1, MIN_COLUMN_WIDTH);
        }
        for filesno in 0..n {
            let fi = self.sorted[filesno];
            let name_length = self.length_of_file_name_and_frills(fi);
            for (i, ci) in self.column_info[..max_cols].iter_mut().enumerate() {
                if ci.valid_len {
                    let idx = if by_columns {
                        filesno / ((n + i) / (i + 1))
                    } else {
                        filesno % (i + 1)
                    };
                    let real_length = name_length + if idx == i { 0 } else { 2 };
                    if ci.col_arr[idx] < real_length {
                        ci.line_len += real_length - ci.col_arr[idx];
                        ci.col_arr[idx] = real_length;
                        ci.valid_len = ci.line_len < line_length;
                    }
                }
            }
        }
        let mut cols = max_cols;
        while 1 < cols {
            if self.column_info[cols - 1].valid_len {
                break;
            }
            cols -= 1;
        }
        cols
    }
}

/// 引用の設定の種類 (`filename_quoting_options`・`dirname_quoting_options`)。
#[derive(Clone, Copy, PartialEq, Eq)]
enum QuoteOpts {
    Filename,
    Dirname,
}

/// 色の指定の参照。
#[derive(Clone, Copy)]
enum ColorRef {
    Ind(Ind),
    Ext(usize),
}

impl Ts {
    fn from_now() -> Ts {
        let t = fsh_common::datetime::gettime();
        Ts {
            sec: t.sec,
            nsec: t.nsec,
        }
    }
}

enum Utf8 {
    Char(char, usize),
    Invalid,
    Incomplete,
}

fn decode_utf8(s: &[u8]) -> Utf8 {
    let len = match s[0] {
        0x00..=0x7f => 1,
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return Utf8::Invalid,
    };
    let avail = s.len().min(len);
    match std::str::from_utf8(&s[..avail]) {
        Ok(t) if avail == len => Utf8::Char(t.chars().next().unwrap_or('\0'), len),
        Ok(_) => Utf8::Incomplete,
        Err(e) if e.error_len().is_none() => Utf8::Incomplete,
        Err(_) => Utf8::Invalid,
    }
}

/// `wcwidth` の近似 (制御文字は表示できない)。
fn char_width(c: char) -> Option<usize> {
    if c.is_control() {
        return None;
    }
    let w = mbswidth(c.encode_utf8(&mut [0; 4]).as_bytes(), true);
    Some(w.max(0) as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concat() {
        assert_eq!(file_name_concat(b"a", b"b"), b"a/b");
        assert_eq!(file_name_concat(b"a/", b"b"), b"a/b");
        assert_eq!(file_name_concat(b"a//", b"b"), b"a/b");
        assert_eq!(file_name_concat(b"/", b"b"), b"/b");
        assert_eq!(file_name_concat(b"//", b"b"), b"//b");
        assert_eq!(file_name_concat(b".", b"b"), b"./b");
    }

    #[test]
    fn dots() {
        assert!(basename_is_dot_or_dotdot(b"."));
        assert!(basename_is_dot_or_dotdot(b"a/.."));
        assert!(basename_is_dot_or_dotdot(b"./"));
        assert!(!basename_is_dot_or_dotdot(b"..."));
        assert!(!basename_is_dot_or_dotdot(b".a"));
    }

    #[test]
    fn attach_dot() {
        assert_eq!(attach(b".", b"x"), b"x");
        assert_eq!(attach(b"d", b"x"), b"d/x");
        assert_eq!(attach(b"d/", b"x"), b"d/x");
    }
}
