//! 木の走査と大きさの集計 (GNU du の `process_file`・`du_files`・`print_size`)。

use std::collections::HashSet;
use std::hash::{BuildHasherDefault, Hasher};

use fsh_common::filemode::{s_isdir, s_islnk, s_isreg};
use fsh_common::fts::{self, Action, DevIno, Entry, Follow, Info, Stat};
use fsh_common::human;
use fsh_common::out::StickyOut;
use fsh_common::quote::{locale_quote, shell_quote, Style};
use fsh_common::{io_error_message, is_broken_pipe};

use crate::args::{Options, TimeType};
use fsh_common::datetime;
use fsh_common::strftime::{self, Time};

const PROG: &str = "du";

/// 時刻 (秒とナノ秒)。`(i64::MIN, -1)` は「まだ無い」。
type Timespec = (i64, i64);

const NO_TIME: Timespec = (i64::MIN, -1);

/// 1 つのディレクトリ (またはファイル) の集計 (`struct duinfo`)。
#[derive(Clone, Copy, Debug)]
struct DuInfo {
    size: u64,
    inodes: u64,
    tmax: Timespec,
}

impl DuInfo {
    /// `duinfo_init`。
    const EMPTY: DuInfo = DuInfo {
        size: 0,
        inodes: 0,
        tmax: NO_TIME,
    };

    /// `calloc` で 0 にした値 (GNU は最初に確保した段をこの値のまま使う)。
    const ZERO: DuInfo = DuInfo {
        size: 0,
        inodes: 0,
        tmax: (0, 0),
    };

    /// `duinfo_add`。大きさは `u64::MAX` で飽和する。
    fn add(&mut self, b: &DuInfo) {
        self.size = self.size.saturating_add(b.size);
        self.inodes = self.inodes.wrapping_add(b.inodes);
        if self.tmax < b.tmax {
            self.tmax = b.tmax;
        }
    }
}

/// 深さごとの集計 (`struct dulevel`)。
#[derive(Clone, Copy, Debug)]
struct DuLevel {
    /// そのディレクトリの中の項目の合計。
    ent: DuInfo,
    /// サブディレクトリの中の合計。
    subdir: DuInfo,
}

/// (デバイス, i-node 番号) 用の軽いハッシュ関数 (FxHash と同じ混ぜ方)。
#[derive(Default)]
struct DevInoHasher(u64);

impl Hasher for DevInoHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u64(u64::from(b));
        }
    }

    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
}

type DevInoSet = HashSet<DevIno, BuildHasherDefault<DevInoHasher>>;

/// 標準出力 (書き込みに失敗したら、以降は書かずに覚えておく)。
struct Output {
    out: StickyOut,
    /// EPIPE 以外の書き込みエラーが起きた。
    failed: bool,
}

impl Output {
    /// 書き込みエラーを調べる。EPIPE ならその場で静かに終了する。
    fn check(&mut self) {
        if self.out.failed() && !self.failed {
            match self.out.finish() {
                Err(e) if is_broken_pipe(&e) => fsh_common::closeout::exit(0),
                _ => self.failed = true,
            }
        }
    }
}

/// 走査の状態 (GNU du の大域変数)。
pub struct Du {
    o: Box<Options>,
    utf8: bool,
    /// 複数回現れうるので、すべてのファイルを `di_files` で調べる (`hash_all`)。
    hash_all: bool,
    di_files: DevInoSet,
    /// ローカルのマウントポイント (最初の輪で読む)。
    di_mnt: Option<HashSet<DevIno>>,
    prev_level: usize,
    /// 深さごとの集計 (空なら未確保。GNU の `n_alloc == 0`)。
    dulvl: Vec<DuLevel>,
    /// すべての引数の合計 (`tot_dui`)。
    tot: DuInfo,
    /// 中へ進んだディレクトリのデバイスと i-node 番号 (深さで添字付け。輪の中のマウントポイントの
    /// 判定に使う。GNU の `fts_parent` の鎖)。
    ancestors: Vec<DevIno>,
    out: Output,
    /// 1 行分の作業領域。
    line: Vec<u8>,
}

impl Du {
    pub fn new(o: Box<Options>, utf8: bool, hash_all: bool) -> Self {
        let file = fsh_common::stdout_file();
        let out = match file {
            Ok(f) => StickyOut::new(PROG, f),
            Err(_) => {
                // 標準出力の記述子を複製できない (記述子が足りない等。閉じた標準出力は
                // fsh_common::stdfds が埋めるのでここには来ず、書き込みで失敗する)
                fsh_common::report_close_stdout_write_error(PROG);
                fsh_common::closeout::exit(1);
            }
        };
        #[cfg(unix)]
        if o.time.is_some() {
            // 地方時を初期化する (TZ を読み込む)
            datetime::tzset();
        }
        Du {
            o,
            utf8,
            hash_all,
            di_files: DevInoSet::default(),
            di_mnt: None,
            prev_level: 0,
            dulvl: Vec::new(),
            tot: DuInfo::EMPTY,
            ancestors: Vec::new(),
            out: Output { out, failed: false },
            line: Vec::with_capacity(256),
        }
    }

    /// エラーメッセージを表示する (溜めている出力を先に書き出す)。
    pub fn error(&mut self, msg: impl std::fmt::Display) {
        if self.out.failed {
            fsh_common::report_error(PROG, msg);
        } else {
            self.out.out.report_error(msg);
            self.out.check();
        }
    }

    /// `quoteaf (name)`。
    fn quote_always(&self, name: &[u8]) -> String {
        shell_quote(name, Style::Always, self.utf8)
    }

    /// 1 つのコマンドラインの引数 `file` を処理する (`du_files`)。成功なら真。
    pub fn du_file(&mut self, file: &std::ffi::OsStr) -> bool {
        let opts = fts::Options {
            follow: self.o.follow,
            xdev: self.o.xdev,
            postorder: true,
            nostat: true,
        };
        let mut ok = true;
        let result = fts::walk([file], &opts, |ent| {
            let (action, r) = self.process_file(ent);
            ok &= r;
            action
        });
        if let Err(e) = result {
            let msg = format!(
                "fts_read failed: {}: {}",
                shell_quote(&e.path, Style::IfNeeded, self.utf8),
                io_error_message(&e.error)
            );
            self.error(msg);
            ok = false;
        }
        self.prev_level = 0;
        self.ancestors.clear();
        ok
    }

    /// `hash_ins`。初めて見たなら真。
    fn hash_ins(&mut self, di: DevIno) -> bool {
        // Windows ではデバイス・i-node 番号が無い (0) ため、ハードリンクを見分けない
        if cfg!(windows) {
            return true;
        }
        self.di_files.insert(di)
    }

    /// 1 つの項目を処理する (`process_file`)。fts への指示と、成功したかを返す。
    fn process_file(&mut self, ent: &mut Entry<'_>) -> (Action, bool) {
        let mut ok = true;
        let level = ent.level();
        let is_dir_type;
        match ent.info() {
            Info::DirNotRead(e) => {
                let msg = format!(
                    "cannot read directory {}: {}",
                    self.quote_always(ent.path()),
                    io_error_message(e)
                );
                self.ancestors.truncate(level);
                self.error(msg);
                ok = false;
                is_dir_type = true;
            }
            Info::DirPost => {
                self.ancestors.truncate(level);
                is_dir_type = true;
            }
            Info::Error(e) => {
                // 読み込みの途中で失敗したディレクトリの post-order の訪問。GNU はここでも除外と
                // ハードリンクの判定をし、pre-order で記録した自分自身に当たって読み飛ばし、
                // 深さの記録がずれて abort しうる。除外とハードリンクは pre-order で判定済みなので
                // 判定せずに数える
                let msg = format!(
                    "{}: {}",
                    shell_quote(ent.path(), Style::IfNeeded, self.utf8),
                    io_error_message(e)
                );
                self.ancestors.truncate(level);
                self.error(msg);
                ok = false;
                is_dir_type = false;
            }
            _ => {
                let mut excluded = self.o.exclude.excluded(ent.path());
                if !excluded {
                    if matches!(ent.info(), Info::NoStatNeeded) {
                        ent.restat();
                    }
                    match ent.info() {
                        Info::NoStat(e) => {
                            let msg = format!(
                                "cannot access {}: {}",
                                self.quote_always(ent.path()),
                                io_error_message(e)
                            );
                            self.error(msg);
                            return (Action::Continue, false);
                        }
                        Info::DanglingSymlink => {
                            let msg = format!("cannot access {}", self.quote_always(ent.path()));
                            self.error(msg);
                            return (Action::Continue, false);
                        }
                        _ => {}
                    }
                    let st = ent.stat().expect("stat できた項目");
                    if self.o.xdev && level > 0 && ent.root_dev() != st.dev() {
                        excluded = true;
                    }
                }
                let skip = excluded || {
                    let st = ent.stat().expect("stat できた項目");
                    let (mode, nlink, di) = (st.mode(), st.nlink(), st.dev_ino());
                    !self.o.count_links
                        && (self.hash_all || (!s_isdir(mode) && nlink > 1))
                        && !self.hash_ins(di)
                };
                if skip {
                    // 除いたディレクトリの中へは進まない
                    return match ent.info() {
                        Info::Dir => (Action::Skip, true),
                        _ => (Action::Continue, true),
                    };
                }
                match ent.info() {
                    Info::Dir => {
                        let st = ent.stat().expect("stat できた項目");
                        self.ancestors.truncate(level);
                        self.ancestors.push(st.dev_ino());
                        return (Action::Continue, true);
                    }
                    Info::Cycle => {
                        let st = ent.stat().expect("stat できた項目");
                        let di = st.dev_ino();
                        if self.cycle_warning_required(level) && !self.mount_point_in_cycle(di) {
                            let msg = format!(
                                "WARNING: Circular directory structure.\n\
                                 This almost certainly means that you have a corrupted file system.\n\
                                 NOTIFY YOUR SYSTEM MANAGER.\n\
                                 The following directory is part of the cycle:\n  {}\n",
                                shell_quote(ent.path(), Style::IfNeeded, self.utf8)
                            );
                            self.error(msg);
                            return (Action::Continue, false);
                        }
                        return (Action::Continue, true);
                    }
                    _ => {}
                }
                is_dir_type = false;
            }
        }

        let st = ent.stat().expect("stat できた項目");
        let size = if self.o.apparent_size {
            if s_isreg(st.mode()) || s_islnk(st.mode()) {
                st.size().max(0) as u64
            } else {
                0
            }
        } else {
            st.blocks().wrapping_mul(512)
        };
        let dui = DuInfo {
            size,
            inodes: 1,
            tmax: stat_time(st, self.o.time.as_ref().map_or(TimeType::Mtime, |t| t.0)),
        };
        let mut dui_to_print = dui;

        if self.dulvl.is_empty() {
            self.dulvl = vec![
                DuLevel {
                    ent: DuInfo::ZERO,
                    subdir: DuInfo::ZERO,
                };
                level + 10
            ];
        } else if level == self.prev_level {
            // 最もよくある場合
        } else if level > self.prev_level {
            // 降りる: 間の段をすべて初期化する
            if self.dulvl.len() <= level {
                self.dulvl.resize(
                    level * 2,
                    DuLevel {
                        ent: DuInfo::EMPTY,
                        subdir: DuInfo::EMPTY,
                    },
                );
            }
            for l in &mut self.dulvl[self.prev_level + 1..=level] {
                l.ent = DuInfo::EMPTY;
                l.subdir = DuInfo::EMPTY;
            }
        } else {
            // 昇る: 子 (prev_level) の合計を親へ伝える
            let prev = self.prev_level;
            assert_eq!(level, prev - 1, "深さは 1 段ずつ昇る");
            let child = self.dulvl[prev];
            dui_to_print.add(&child.ent);
            if !self.o.separate_dirs {
                dui_to_print.add(&child.subdir);
            }
            self.dulvl[level].subdir.add(&child.ent);
            self.dulvl[level].subdir.add(&child.subdir);
        }
        self.prev_level = level;

        if !(self.o.separate_dirs && is_dir_type) {
            self.dulvl[level].ent.add(&dui);
        }
        self.tot.add(&dui);

        // GNU は size_t の深さと idx_t の上限を比べるため、負の上限は符号なしの大きな値になる
        let within = (level as u64) <= (self.o.max_depth as u64);
        if ((is_dir_type || self.o.all) && within) || level == 0 {
            let v = if self.o.inodes {
                dui_to_print.inodes
            } else {
                dui_to_print.size
            };
            let t = self.o.threshold;
            let show = if t < 0 {
                v <= t.unsigned_abs()
            } else {
                v >= t as u64
            };
            if show {
                let path = ent.path();
                self.print_size(&dui_to_print, path);
            }
        }
        (Action::Continue, ok)
    }

    /// `cycle_warning_required`: リンクを辿らない (`-P`)、またはコマンドラインのものだけ辿り
    /// (`-H`) コマンドラインの引数でない場合。
    fn cycle_warning_required(&self, level: usize) -> bool {
        match self.o.follow {
            Follow::Physical => true,
            Follow::CommandLine => level != 0,
            Follow::Logical => false,
        }
    }

    /// `mount_point_in_fts_cycle`: 輪の項目 (デバイスと i-node 番号が `di`) から、同じ祖先の
    /// 手前までのディレクトリにマウントポイントがあるか。
    fn mount_point_in_cycle(&mut self, di: DevIno) -> bool {
        let mnt = self.di_mnt.get_or_insert_with(crate::mounts::mount_points);
        if mnt.contains(&di) {
            return true;
        }
        let start = self
            .ancestors
            .iter()
            .rposition(|a| *a == di)
            .map_or(0, |k| k + 1);
        self.ancestors[start..].iter().any(|a| mnt.contains(a))
    }

    /// `-c` が指定されたか。
    pub fn has_total(&self) -> bool {
        self.o.total
    }

    /// 合計の行を書く。
    pub fn print_size_total(&mut self) {
        let tot = self.tot;
        self.print_size(&tot, b"total");
    }

    /// 大きさ (と時刻) と名前を 1 行に書く (`print_size`)。
    fn print_size(&mut self, dui: &DuInfo, name: &[u8]) {
        let n = if self.o.inodes { dui.inodes } else { dui.size };
        let mut line = std::mem::take(&mut self.line);
        line.clear();
        if n == u64::MAX {
            line.extend_from_slice(b"Infinity");
        } else if self.o.human_opts == 0 {
            // 切り上げの整数の割り算 (human_readable の整数の経路と同じ結果)
            let bs = self.o.block_size;
            let q = n / bs + u64::from(n % bs != 0);
            push_u64(&mut line, q);
        } else {
            human::human_readable_to(&mut line, n, self.o.human_opts, 1, self.o.block_size);
        }
        if let Some((_, format)) = &self.o.time {
            line.push(b'\t');
            let (sec, nsec) = dui.tmax;
            match datetime::localtime_os(sec) {
                Some(tm) => {
                    let t = Time {
                        tm: &tm,
                        ns: nsec as i32,
                        tz: None,
                        secs: Some(sec),
                    };
                    strftime::fprintftime(&mut line, format, &t);
                }
                None => {
                    let s = sec.to_string();
                    self.out.out.write(&line);
                    line.clear();
                    let msg = format!("time {} is out of range", locale_quote(&s, self.utf8));
                    self.error(msg);
                    line.extend_from_slice(s.as_bytes());
                }
            }
        }
        line.push(b'\t');
        line.extend_from_slice(name);
        line.push(if self.o.nul { 0 } else { b'\n' });
        if !self.out.failed {
            self.out.out.write(&line);
            self.out.check();
        }
        self.line = line;
    }

    /// 終了時に出力を書き出す。書き込みに失敗していたら偽。
    pub fn finish(&mut self) -> bool {
        if self.out.failed {
            return false;
        }
        match self.out.out.finish() {
            Ok(()) => true,
            Err(e) if is_broken_pipe(&e) => fsh_common::closeout::exit(0),
            Err(_) => false,
        }
    }
}

/// `n` を 10 進数で書く。
fn push_u64(out: &mut Vec<u8>, mut n: u64) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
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

/// `stat` の結果の時刻。
#[cfg(unix)]
#[allow(
    clippy::unnecessary_cast,
    reason = "time_t・c_long の幅はターゲットで異なる (64 ビットでは不要な変換になり、expect が合わない)"
)]
fn stat_time(st: &Stat, t: TimeType) -> Timespec {
    let r = st.as_raw();
    match t {
        TimeType::Mtime => (r.st_mtime as i64, r.st_mtime_nsec as i64),
        TimeType::Atime => (r.st_atime as i64, r.st_atime_nsec as i64),
        TimeType::Ctime => (r.st_ctime as i64, r.st_ctime_nsec as i64),
    }
}

/// `stat` の結果の時刻 (Windows では `ctime` に作成時刻を使う。MSVC の `stat` と同じ)。
#[cfg(windows)]
fn stat_time(st: &Stat, t: TimeType) -> Timespec {
    let m = st.metadata();
    let v = match t {
        TimeType::Mtime => m.modified(),
        TimeType::Atime => m.accessed(),
        TimeType::Ctime => m.created(),
    };
    match v {
        Ok(v) => {
            let ts = datetime::Timespec::from_system_time(v);
            (ts.sec, i64::from(ts.nsec))
        }
        Err(_) => (0, 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duinfo_add_saturates() {
        let mut a = DuInfo {
            size: u64::MAX - 1,
            inodes: 1,
            tmax: (5, 0),
        };
        a.add(&DuInfo {
            size: 10,
            inodes: 2,
            tmax: (5, 1),
        });
        assert_eq!((a.size, a.inodes, a.tmax), (u64::MAX, 3, (5, 1)));
        let mut e = DuInfo::EMPTY;
        e.add(&DuInfo::ZERO);
        assert_eq!(e.tmax, (0, 0));
    }

    #[test]
    fn integers() {
        let mut v = Vec::new();
        push_u64(&mut v, 0);
        v.push(b' ');
        push_u64(&mut v, u64::MAX);
        assert_eq!(v, b"0 18446744073709551615");
    }
}
