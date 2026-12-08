//! ファイルとディレクトリのコピーの本体 (GNU の copy.c・cp-hash.c・force-link.c の移植)。
//!
//! cp・mv (別のファイルシステムへの移動)・install で共有する。[`Copier`] がコピーの設定
//! ([`CpOptions`])・コピーしたファイルの表 (ハードリンクの保存に使う GNU の `src_to_dest`)・
//! コマンドラインのファイルの表 (`dest_info`・`src_info`)・表示を持ち、[`Copier::copy`]
//! (GNU の `copy`) でコマンドラインの 1 つのファイルをコピーする。
//!
//! 名前の扱いは GNU と同じ: コピー元は現在のディレクトリからの名前、作る先は表示用の名前
//! `dst_name` と、ディレクトリ `dst_dir` からの相対名 `dst_name[rel_off..]` の組で表す。

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io;

use fsh_common::backup::{self, BackupType};
use fsh_common::filemode::{
    s_isdir, s_islnk, s_isreg, s_issock, strmode, S_IRWXG, S_IRWXO, S_IRWXU, S_IRWXUGO, S_ISGID,
    S_ISUID, S_ISVTX, S_IWGRP, S_IWOTH, S_IWUSR,
};
use fsh_common::filename::{base_len, dir_name, dot_or_dotdot, file_name_concat, last_component};
use fsh_common::out::Out;
use fsh_common::quote::{locale_quote_bytes, shell_quote, Style};
use fsh_common::{io_error_message, is_broken_pipe};

use crate::options::{CpOptions, Dereference, Interactive, ReflinkType, SparseType};
use crate::sys::{self, Dir, Stat};

/// `S_IRUSR | S_IWUSR | S_IRGRP | S_IWGRP | S_IROTH | S_IWOTH` (GNU の `MODE_RW_UGO`)。
const MODE_RW_UGO: u32 = 0o666;
/// GNU の `CHMOD_MODE_BITS`。
const CHMOD_MODE_BITS: u32 = 0o7777;

/// `--debug` の表示の値 (GNU の `enum copy_debug_val`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    windows,
    expect(dead_code, reason = "穴の探索の値は Windows では使わない")
)]
pub(crate) enum DebugVal {
    Unknown,
    No,
    Yes,
    External,
    ExternalInternal,
    Avoided,
    Unsupported,
}

impl DebugVal {
    fn as_str(self) -> &'static str {
        match self {
            DebugVal::No => "no",
            DebugVal::Yes => "yes",
            DebugVal::Avoided => "avoided",
            DebugVal::Unsupported => "unsupported",
            _ => "unknown",
        }
    }

    fn sparse_str(self) -> &'static str {
        match self {
            DebugVal::No => "no",
            DebugVal::Yes => "zeros",
            DebugVal::External => "SEEK_HOLE",
            DebugVal::ExternalInternal => "SEEK_HOLE + zeros",
            _ => "unknown",
        }
    }
}

/// 最後にコピーしたファイルの `--debug` の情報 (GNU の `struct copy_debug`)。
#[derive(Clone, Copy, Debug)]
pub(crate) struct CopyDebug {
    pub offload: DebugVal,
    pub reflink: DebugVal,
    pub sparse_detection: DebugVal,
}

/// 内容のコピーのエラー (表示する文面の種類)。
#[derive(Debug)]
#[cfg_attr(
    windows,
    expect(dead_code, reason = "Windows の内容のコピーは読み書きのエラーだけ返す")
)]
pub(crate) enum DataError {
    /// `error reading SRC`。
    Read(io::Error),
    /// `error writing DST`。
    Write(io::Error),
    /// `error copying SRC to DST`。
    Copy(io::Error),
    /// `cannot lseek DST`。
    LseekDst(io::Error),
    /// `cannot lseek SRC`。
    LseekSrc(io::Error),
    /// `error deallocating DST`。
    Dealloc(io::Error),
    /// `DST: write failed`。
    WriteFailed(io::Error),
    /// `failed to extend DST`。
    Extend(io::Error),
    /// `overflow reading SRC`。
    Overflow,
}

/// 拡張属性のコピーのエラー (libattr の `error_context` に渡すもの)。
#[derive(Debug)]
#[cfg_attr(
    not(target_os = "linux"),
    expect(dead_code, reason = "拡張属性は Linux でだけコピーする")
)]
pub(crate) enum AttrError {
    /// `listing attributes of SRC`。
    List(io::Error),
    /// `getting attribute NAME of SRC`。
    Get(Vec<u8>, io::Error),
    /// `setting attribute NAME for DST`。
    Set(Vec<u8>, io::Error),
    /// `setting attributes for DST`。
    SetAll(io::Error),
}

impl AttrError {
    fn error(&self) -> &io::Error {
        match self {
            AttrError::List(e)
            | AttrError::Get(_, e)
            | AttrError::Set(_, e)
            | AttrError::SetAll(e) => e,
        }
    }
}

/// 表示 (標準出力への `-v` 等の表示と、標準エラー出力へのエラーメッセージ)。
#[derive(Debug)]
pub struct Reporter {
    pub prog: &'static str,
    pub utf8: bool,
    out: Option<Out>,
    /// 標準出力が端末なら行ごとに書き出す (stdio の行バッファ)。
    line_buffered: bool,
    /// 終了時の書き出しより前に起きた最初の書き込みエラー。
    write_error: Option<io::Error>,
}

impl Reporter {
    /// `use_stdout` が偽なら標準出力を使わない。その場合、標準出力への表示 (`-v`・`--debug`・
    /// `removed 'X'` 等) はすべて捨てる (`--debug` は `-v` を含むので、`x.verbose` を渡せばよい)。
    pub fn new(prog: &'static str, utf8: bool, use_stdout: bool) -> Reporter {
        let (out, write_error, line_buffered) = match use_stdout.then(fsh_common::stdout_file) {
            None => (None, None, false),
            Some(Ok(file)) => {
                use std::io::IsTerminal;
                let tty = file.is_terminal();
                (Some(Out::new(prog, file)), None, tty)
            }
            Some(Err(e)) => (None, Some(e), false),
        };
        Reporter {
            prog,
            utf8,
            out,
            line_buffered,
            write_error,
        }
    }

    /// gnulib の `quoteaf`。
    pub fn q(&self, s: &[u8]) -> String {
        shell_quote(s, Style::Always, self.utf8)
    }

    /// gnulib の `quotef`。
    pub fn qf(&self, s: &[u8]) -> String {
        shell_quote(s, Style::IfNeeded, self.utf8)
    }

    /// gnulib の `quote`。
    pub fn ql(&self, s: &[u8]) -> String {
        locale_quote_bytes(s, self.utf8)
    }

    /// エラーメッセージを表示する (溜めた標準出力を先に書き出す。GNU の `error`)。
    pub fn error(&mut self, msg: impl std::fmt::Display) {
        match &mut self.out {
            Some(out) => out.report_error(msg),
            None => fsh_common::report_error(self.prog, msg),
        }
    }

    /// `MSG: 理由` を表示する (GNU の `error (0, errno, ...)`)。
    pub fn error_io(&mut self, msg: impl std::fmt::Display, e: &io::Error) {
        self.error(format_args!("{msg}: {}", io_error_message(e)));
    }

    /// 標準出力に書く (GNU の `printf`)。
    pub fn print(&mut self, data: &[u8]) {
        let Some(out) = &mut self.out else {
            return;
        };
        let mut r = out.write(data);
        if self.line_buffered && data.contains(&b'\n') {
            r = r.and_then(|()| out.flush());
        }
        if let Err(e) = r {
            self.write_error.get_or_insert(e);
        }
    }

    /// 問い合わせを標準エラー出力に書く (GNU の `fprintf (stderr, ...)`)。
    pub fn prompt(&mut self, msg: &str) {
        fsh_common::closeout::write_stderr(msg.as_bytes());
    }

    /// 終了時の標準出力の書き出し (GNU の `close_stdout`)。成功なら真。
    pub fn finish(&mut self) -> bool {
        let last = match &mut self.out {
            Some(out) => out.flush(),
            None => Ok(()),
        };
        match (last, self.write_error.take()) {
            (Ok(()), None) => true,
            (Err(e), _) => self.write_failure(&e),
            (Ok(()), Some(e)) if is_broken_pipe(&e) => true,
            (Ok(()), Some(e)) if self.out.is_none() => self.write_failure(&e),
            (Ok(()), Some(_)) => {
                fsh_common::report_close_stdout_write_error(self.prog);
                false
            }
        }
    }

    fn write_failure(&self, e: &io::Error) -> bool {
        if is_broken_pipe(e) {
            return true;
        }
        fsh_common::report_error(self.prog, format!("write error: {}", io_error_message(e)));
        false
    }
}

/// 名前と i ノードの組の集合 (gnulib の `file-set.c` の `record_file`・`seen_file` と、
/// `triple_hash`・`triple_compare` の表。GNU の `dest_info`)。
#[derive(Debug, Default)]
pub struct DestInfo(HashSet<(Vec<u8>, u64, u64)>);

impl DestInfo {
    pub fn record(&mut self, name: &[u8], st: &Stat) {
        self.0.insert((name.to_vec(), st.dev, st.ino));
    }

    pub fn seen(&self, name: &[u8], st: &Stat) -> bool {
        // 確保を避けるため、まず i ノードで絞る必要は無い (名前の写しは短い)
        self.0.contains(&(name.to_vec(), st.dev, st.ino))
    }
}

/// コマンドラインのコピー元の表 (GNU の `src_info`。`triple_hash_no_name`・`triple_compare`:
/// i ノードが等しく、同じディレクトリの同じ名前なら同じとみなす)。
#[derive(Debug, Default)]
pub struct SrcInfo(HashMap<(u64, u64), Vec<Vec<u8>>>);

impl SrcInfo {
    pub fn record(&mut self, name: &[u8], st: &Stat) {
        let names = self.0.entry((st.dev, st.ino)).or_default();
        if !names
            .iter()
            .any(|n| same_nameat(&Dir::cwd(), n, &Dir::cwd(), name))
        {
            names.push(name.to_vec());
        }
    }

    pub fn seen(&self, name: &[u8], st: &Stat) -> bool {
        self.0.get(&(st.dev, st.ino)).is_some_and(|names| {
            names
                .iter()
                .any(|n| same_nameat(&Dir::cwd(), n, &Dir::cwd(), name))
        })
    }
}

/// gnulib の `same_nameat`: 最後の要素が等しく、親ディレクトリが同じか。
pub fn same_nameat(sdir: &Dir, source: &[u8], ddir: &Dir, dest: &[u8]) -> bool {
    let sb = last_component(source);
    let db = last_component(dest);
    if sb[..base_len(sb)] != db[..base_len(db)] {
        return false;
    }
    let (Ok(s), Ok(d)) = (
        sys::fstatat(sdir, &dir_name(source), false),
        sys::fstatat(ddir, &dir_name(dest), false),
    ) else {
        return false;
    };
    s.same_inode(&d)
}

/// GNU の `subst_suffix`: `s` の `s[off..]` を `new` に置き換える。
fn subst_suffix(s: &[u8], off: usize, new: &[u8]) -> Vec<u8> {
    let mut r = s[..off].to_vec();
    r.extend_from_slice(new);
    r
}

/// 作る先の有無についてわかっていること (GNU の `copy` の `nonexistent_dst`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DstState {
    /// 不明 (`0`)。調べる。
    Unknown,
    /// ぶら下がったシンボリックリンクとしても無い (正の値)。
    Missing,
    /// 無いか、ぶら下がったシンボリックリンクとしてだけありうる (負の値)。
    MissingOrDanglingSymlink,
}

/// [`Copier::copy`] の結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CopyResult {
    /// 成功した。
    pub ok: bool,
    /// ディレクトリを自分自身の中へコピー (移動) しようとした (GNU の `copy_into_self`)。
    pub copy_into_self: bool,
    /// (mv) 名前の変更だけで済んだ、または移動しなかったが元を消してはいけない
    /// (GNU の `rename_succeeded`)。
    pub rename_succeeded: bool,
}

/// コピーの本体の状態。
pub struct Copier {
    /// コピーの設定。
    pub x: CpOptions,
    /// 表示。
    pub rep: Reporter,
    /// 問い合わせの応答の読み手。
    pub input: fsh_common::yesno::Input,
    /// コピー元のデバイスと i ノードから、作った先の名前への表 (GNU の cp-hash.c)。
    src_to_dest: HashMap<(u64, u64), Vec<u8>>,
    /// コマンドラインのファイルについて作った先の表 (GNU の `dest_info`。`None` は使わない)。
    pub dest_info: Option<DestInfo>,
    /// コマンドラインのコピー元の表 (GNU の `src_info`)。
    pub src_info: Option<SrcInfo>,
    umask: Option<u32>,
    top_level_src_name: Vec<u8>,
    top_level_dst_name: Vec<u8>,
    /// コピー元の祖先のディレクトリ (GNU の `struct dir_list`)。
    ancestors: Vec<(u64, u64)>,
    buf: Vec<u8>,
    debug: CopyDebug,
    rng: u64,
    /// クローンに対応していないとわかったコピー元と作る先のデバイスの組と、その `errno`
    /// (`--reflink=auto` のときだけ使う。作る先のファイルシステムの性質で決まる `EOPNOTSUPP`・
    /// `ENOTTY` だけ覚え、同じ組では `FICLONE` を呼ばずに同じ失敗とする。`EXDEV` は bind mount
    /// (Linux 5.18 未満)・overlayfs などで同じデバイスの組でも結果が変わりうるので覚えない)。
    clone_unsupported: Option<(u64, u64, i32)>,
    /// `copy_reg` でコピー元を開けたか (`--debug` の表示の有無)。
    source_opened: bool,
}

impl std::fmt::Debug for Copier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // データのバッファは表示しない
        f.debug_struct("Copier")
            .field("x", &self.x)
            .field("rep", &self.rep)
            .field("src_to_dest", &self.src_to_dest)
            .field("dest_info", &self.dest_info)
            .field("src_info", &self.src_info)
            .field("umask", &self.umask)
            .field("ancestors", &self.ancestors)
            .field("clone_unsupported", &self.clone_unsupported)
            .finish_non_exhaustive()
    }
}

impl Copier {
    pub fn new(x: CpOptions, rep: Reporter) -> Copier {
        Copier {
            x,
            rep,
            input: fsh_common::yesno::Input::default(),
            src_to_dest: HashMap::new(),
            dest_info: None,
            src_info: None,
            umask: None,
            top_level_src_name: Vec::new(),
            top_level_dst_name: Vec::new(),
            ancestors: Vec::new(),
            buf: Vec::new(),
            debug: CopyDebug {
                offload: DebugVal::Unknown,
                reflink: DebugVal::Unknown,
                sparse_detection: DebugVal::Unknown,
            },
            rng: 0,
            clone_unsupported: None,
            source_opened: false,
        }
    }

    /// GNU の `dest_info_init`。
    pub fn dest_info_init(&mut self) {
        self.dest_info = Some(DestInfo::default());
    }

    /// GNU の `src_info_init`。
    pub fn src_info_init(&mut self) {
        self.src_info = Some(SrcInfo::default());
    }

    /// GNU の `cached_umask`。
    pub fn cached_umask(&mut self) -> u32 {
        *self.umask.get_or_insert_with(sys::umask)
    }

    fn q(&self, s: &[u8]) -> String {
        self.rep.q(s)
    }

    /// `PRE'NAME'POST` (と `: 理由`) を表示する (エラーの経路の書式をここに集め、再帰する
    /// `copy_internal` のスタックを小さくする)。
    #[cold]
    #[inline(never)]
    fn fail_q(&mut self, pre: &str, name: &[u8], post: &str, e: Option<&io::Error>) {
        let msg = format!("{pre}{}{post}", self.q(name));
        match e {
            Some(e) => self.err_io(msg, e),
            None => self.err(msg),
        }
    }

    /// `PRE'A'MID'B'POST` (と `: 理由`) を表示する。
    #[cold]
    #[inline(never)]
    #[allow(clippy::too_many_arguments, reason = "書式の部品")]
    fn fail_qq(
        &mut self,
        pre: &str,
        a: &[u8],
        mid: &str,
        b: &[u8],
        post: &str,
        e: Option<&io::Error>,
    ) {
        let msg = format!("{pre}{}{mid}{}{post}", self.q(a), self.q(b));
        match e {
            Some(e) => self.err_io(msg, e),
            None => self.err(msg),
        }
    }

    fn err(&mut self, msg: impl std::fmt::Display) {
        self.rep.error(msg);
    }

    fn err_io(&mut self, msg: impl std::fmt::Display, e: &io::Error) {
        self.rep.error_io(msg, e);
    }

    /// GNU の `remember_copied`: 既に表にあればその名前を返す。
    #[inline(never)]
    fn remember_copied(&mut self, name: &[u8], ino: u64, dev: u64) -> Option<Vec<u8>> {
        match self.src_to_dest.entry((dev, ino)) {
            std::collections::hash_map::Entry::Occupied(e) => Some(e.get().clone()),
            std::collections::hash_map::Entry::Vacant(v) => {
                v.insert(name.to_vec());
                None
            }
        }
    }

    /// GNU の `src_to_dest_lookup`。
    fn src_to_dest_lookup(&self, ino: u64, dev: u64) -> Option<Vec<u8>> {
        self.src_to_dest.get(&(dev, ino)).cloned()
    }

    /// GNU の `forget_created`。
    pub fn forget_created(&mut self, ino: u64, dev: u64) {
        self.src_to_dest.remove(&(dev, ino));
    }

    /// GNU の `chown_failure_ok`。
    fn chown_failure_ok(&self, e: &io::Error) -> bool {
        let code = sys::errno(e);
        (code == sys::EPERM || code == sys::EINVAL) && !self.x.chown_privileges
    }

    /// GNU の `owner_failure_ok`。
    fn owner_failure_ok(&self, e: &io::Error) -> bool {
        let code = sys::errno(e);
        (code == sys::EPERM || code == sys::EINVAL) && !self.x.owner_privileges
    }

    /// GNU の `emit_verbose`: `'SRC' -> 'DST'` (バックアップすれば ` (backup: 'B')`)。
    #[inline(never)]
    fn emit_verbose(&mut self, src: &[u8], dst: &[u8], backup: Option<&[u8]>) {
        let mut line = format!("{} -> {}", self.q(src), self.q(dst));
        if let Some(b) = backup {
            line.push_str(&format!(" (backup: {})", self.q(b)));
        }
        line.push('\n');
        self.rep.print(line.as_bytes());
    }

    /// GNU の `emit_debug`。
    #[inline(never)]
    fn emit_debug(&mut self) {
        if !self.x.hard_link && !self.x.symbolic_link && self.x.data_copy_required {
            let line = format!(
                "copy offload: {}, reflink: {}, sparse detection: {}\n",
                self.debug.offload.as_str(),
                self.debug.reflink.as_str(),
                self.debug.sparse_detection.sparse_str()
            );
            self.rep.print(line.as_bytes());
        }
    }

    /// GNU の `copy`: コマンドラインの `src_name` を `dst_name` (`dst_dir` からの
    /// `dst_name[rel_off..]`) にコピーする。
    ///
    /// `dst_name[rel_off..]` は `dst_dir` からの相対名 (`dst_dir` が現在のディレクトリなら通常は
    /// `rel_off == 0`)。`rel_off` は `dst_name.len()` 以下でなければならない (超えると panic する)。
    /// `dst` は作る先の有無についてわかっていること。
    pub fn copy(
        &mut self,
        src_name: &[u8],
        dst_name: &[u8],
        dst_dir: &Dir,
        rel_off: usize,
        dst: DstState,
    ) -> CopyResult {
        debug_assert!(rel_off <= dst_name.len());
        debug_assert!(!(self.x.hard_link && self.x.symbolic_link));
        debug_assert!(
            !(self.x.reflink_mode == ReflinkType::Always && self.x.sparse_mode != SparseType::Auto)
        );
        self.top_level_src_name = src_name.to_vec();
        self.top_level_dst_name = dst_name.to_vec();
        self.ancestors.clear();
        let mut first_dir_created = false;
        let mut copy_into_self = false;
        let mut rename_succeeded = false;
        let nonexistent_dst = match dst {
            DstState::Unknown => 0,
            DstState::Missing => 1,
            DstState::MissingOrDanglingSymlink => -1,
        };
        let ok = self.copy_internal(
            src_name,
            dst_name,
            dst_dir,
            rel_off,
            nonexistent_dst,
            None,
            true,
            &mut first_dir_created,
            &mut copy_into_self,
            &mut rename_succeeded,
        );
        CopyResult {
            ok,
            copy_into_self,
            rename_succeeded,
        }
    }

    /// GNU の `should_dereference`。
    fn should_dereference(&self, command_line_arg: bool) -> bool {
        self.x.dereference == Dereference::Always
            || (self.x.dereference == Dereference::CommandLineArguments && command_line_arg)
    }

    /// GNU の `copy_internal`。
    #[allow(clippy::too_many_arguments, reason = "GNU の関数と同じ引数")]
    #[allow(
        clippy::cognitive_complexity,
        reason = "GNU の関数の構造をそのまま移植している"
    )]
    fn copy_internal(
        &mut self,
        src_name: &[u8],
        dst_name: &[u8],
        dst_dir: &Dir,
        rel_off: usize,
        mut nonexistent_dst: i32,
        parent: Option<&Stat>,
        command_line_arg: bool,
        first_dir_created: &mut bool,
        copy_into_self: &mut bool,
        rename_succeeded: &mut bool,
    ) -> bool {
        let dst_relname = &dst_name[rel_off..];
        let drelname: &[u8] = if dst_relname.is_empty() {
            b"."
        } else {
            dst_relname
        };
        let mut src_sb = Stat::default();
        let mut dst_sb = Stat::default();
        let mut src_mode: u32 = 0;
        let mut dst_mode: u32 = 0;
        let mut restore_dst_mode = false;
        let mut earlier_file: Option<Vec<u8>> = None;
        let mut dst_backup: Option<Vec<u8>> = None;
        let mut copied_as_regular = false;
        let mut dest_is_symlink = false;
        let mut have_dst_lstat = false;
        let mut new_dst = nonexistent_dst > 0;
        *copy_into_self = false;
        let mut rename_errno = self.x.rename_errno.unwrap_or(-1);
        let interactive = self.x.interactive;
        let no_or_skip = matches!(interactive, Interactive::AlwaysNo | Interactive::AlwaysSkip);

        if self.x.move_mode {
            if rename_errno < 0 {
                rename_errno =
                    match sys::renameat_noreplace(&Dir::cwd(), src_name, dst_dir, drelname) {
                        Ok(()) => 0,
                        Err(e) => sys::errno(&e),
                    };
            }
            let ok = rename_errno == 0;
            nonexistent_dst = i32::from(ok);
            *rename_succeeded = ok;
            new_dst = ok;
        }

        let need_src_stat = if rename_errno == 0 {
            !self.x.last_file
        } else {
            rename_errno != sys::EEXIST || !no_or_skip
        };
        if need_src_stat {
            let (name, dir, relname): (&[u8], Dir, &[u8]) = if rename_errno == 0 {
                (dst_name, Dir::cwd(), dst_name)
            } else {
                (src_name, Dir::cwd(), src_name)
            };
            let follow = self.x.dereference != Dereference::Never;
            let r = if rename_errno == 0 {
                sys::fstatat(dst_dir, drelname, follow)
            } else {
                sys::fstatat(&dir, relname, follow)
            };
            match r {
                Ok(st) => src_sb = st,
                Err(e) => {
                    self.fail_q("cannot stat ", name, "", Some(&e));
                    return false;
                }
            }
            src_mode = src_sb.mode;
            if s_isdir(src_mode) && !self.x.recursive {
                let msg = if self.x.install_mode {
                    format!("omitting directory {}", self.q(src_name))
                } else {
                    format!("-r not specified; omitting directory {}", self.q(src_name))
                };
                self.err(msg);
                return false;
            }
        }

        if command_line_arg && self.src_info.is_some() {
            let seen = !s_isdir(src_mode)
                && self.x.backup_type == BackupType::None
                && self
                    .src_info
                    .as_ref()
                    .is_some_and(|s| s.seen(src_name, &src_sb));
            if seen {
                self.fail_q(
                    "warning: source file ",
                    src_name,
                    " specified more than once",
                    None,
                );
                return true;
            }
            if let Some(s) = &mut self.src_info {
                s.record(src_name, &src_sb);
            }
        }

        let dereference = self.should_dereference(command_line_arg);

        if nonexistent_dst <= 0 {
            if !(rename_errno == sys::EEXIST && no_or_skip) {
                let use_lstat = (!s_isreg(src_mode)
                    && (!self.x.copy_as_regular || s_isdir(src_mode) || s_islnk(src_mode)))
                    || self.x.move_mode
                    || self.x.symbolic_link
                    || self.x.hard_link
                    || self.x.backup_type != BackupType::None
                    || self.x.unlink_dest_before_opening;
                if !use_lstat && nonexistent_dst < 0 {
                    new_dst = true;
                } else {
                    match sys::fstatat(dst_dir, drelname, !use_lstat) {
                        Ok(st) => {
                            dst_sb = st;
                            have_dst_lstat = use_lstat;
                            rename_errno = sys::EEXIST;
                        }
                        Err(e) => {
                            let code = sys::errno(&e);
                            if code == sys::ELOOP && self.x.unlink_dest_after_failed_open {
                                // 後で削除する
                            } else if code != sys::ENOENT {
                                self.fail_q("cannot stat ", dst_name, "", Some(&e));
                                return false;
                            } else {
                                new_dst = true;
                            }
                        }
                    }
                }
            }

            if rename_errno == sys::EEXIST {
                let mut return_now = false;
                let mut return_val = true;
                let mut skipped = false;

                if !no_or_skip
                    && !self.same_file_ok(
                        src_name,
                        &src_sb,
                        dst_dir,
                        drelname,
                        &dst_sb,
                        &mut return_now,
                    )
                {
                    self.fail_qq("", src_name, " and ", dst_name, " are the same file", None);
                    return false;
                }

                if self.x.update && !s_isdir(src_mode) {
                    // 時刻の比較 (gnulib の utimecmpat)。作る先のファイルシステムの時刻の精度は
                    // ナノ秒とみなす (README を参照)
                    if dst_sb.mtime >= src_sb.mtime {
                        *rename_succeeded = true;
                        earlier_file = self.remember_copied(dst_relname, src_sb.ino, src_sb.dev);
                        if let Some(earlier) = &earlier_file {
                            let earlier = earlier.clone();
                            if !self.create_hard_link(
                                None,
                                dst_dir,
                                &earlier,
                                dst_name,
                                dst_dir,
                                rel_off,
                                true,
                                self.x.verbose,
                                dereference,
                            ) {
                                return false;
                            }
                        }
                        skipped = true;
                    }
                }

                if !skipped {
                    if self.x.move_mode {
                        if self.abandon_move(dst_name, dst_dir, drelname, &dst_sb) {
                            *rename_succeeded = true;
                            skipped = true;
                            return_val = interactive == Interactive::AlwaysSkip;
                        }
                    } else if !s_isdir(src_mode)
                        && (no_or_skip
                            || (interactive == Interactive::AskUser
                                && !self.overwrite_ok(dst_name, dst_dir, dst_relname, &dst_sb)))
                    {
                        skipped = true;
                        return_val = interactive == Interactive::AlwaysSkip;
                    }
                }

                if skipped {
                    if interactive == Interactive::AlwaysNo {
                        self.fail_q("not replacing ", dst_name, "", None);
                    } else if self.x.debug {
                        let line = format!("skipped {}\n", self.q(dst_name));
                        self.rep.print(line.as_bytes());
                    }
                    return_now = true;
                }
                if return_now {
                    return return_val;
                }

                if !s_isdir(dst_sb.mode) {
                    if s_isdir(src_mode)
                        && !(self.x.move_mode && self.x.backup_type != BackupType::None)
                    {
                        self.fail_qq(
                            "cannot overwrite non-directory ",
                            dst_name,
                            " with directory ",
                            src_name,
                            "",
                            None,
                        );
                        return false;
                    }
                    if command_line_arg
                        && self.x.backup_type != BackupType::Numbered
                        && self
                            .dest_info
                            .as_ref()
                            .is_some_and(|d| d.seen(dst_relname, &dst_sb))
                    {
                        self.fail_qq(
                            "will not overwrite just-created ",
                            dst_name,
                            " with ",
                            src_name,
                            "",
                            None,
                        );
                        return false;
                    }
                }

                if !s_isdir(src_mode)
                    && s_isdir(dst_sb.mode)
                    && !(self.x.move_mode && self.x.backup_type != BackupType::None)
                {
                    self.fail_q(
                        "cannot overwrite directory ",
                        dst_name,
                        " with non-directory",
                        None,
                    );
                    return false;
                }

                if self.x.move_mode
                    && s_isdir(src_sb.mode)
                    && !s_isdir(dst_sb.mode)
                    && self.x.backup_type == BackupType::None
                {
                    let msg = format!(
                        "cannot move directory onto non-directory: {} -> {}",
                        self.rep.qf(src_name),
                        self.rep.qf(dst_name)
                    );
                    self.err(msg);
                    return false;
                }

                let srcbase = last_component(src_name);
                if self.x.backup_type != BackupType::None
                    && !dot_or_dotdot(srcbase)
                    && (self.x.move_mode || !s_isdir(dst_sb.mode))
                {
                    if self.x.backup_type != BackupType::Numbered
                        && self.source_is_dst_backup(srcbase, &src_sb, dst_dir, dst_relname)
                    {
                        let what = if self.x.move_mode { "moved" } else { "copied" };
                        let msg = format!(
                            "backing up {} might destroy source;  {} not {what}",
                            self.q(dst_name),
                            self.q(src_name)
                        );
                        self.err(msg);
                        return false;
                    }
                    let mut fs = dst_dir.backup_fs();
                    match backup::backup_file_rename(
                        &mut fs,
                        dst_relname,
                        self.x.backup_type,
                        &self.x.backup_suffix,
                    ) {
                        Ok(tmp) => dst_backup = Some(subst_suffix(dst_name, rel_off, &tmp)),
                        Err(e) if sys::errno(&e) == sys::ENOENT => {}
                        Err(e) => {
                            self.fail_q("cannot backup ", dst_name, "", Some(&e));
                            return false;
                        }
                    }
                    new_dst = true;
                } else if !s_isdir(dst_sb.mode)
                    && !self.x.move_mode
                    && (self.x.unlink_dest_before_opening
                        || (self.x.data_copy_required
                            && ((self.x.preserve_links && 1 < dst_sb.nlink)
                                || (self.x.dereference == Dereference::Never
                                    && !s_isreg(src_sb.mode)))))
                {
                    if let Err(e) = sys::unlinkat(dst_dir, dst_relname, false) {
                        if sys::errno(&e) != sys::ENOENT {
                            self.fail_q("cannot remove ", dst_name, "", Some(&e));
                            return false;
                        }
                    }
                    new_dst = true;
                    if self.x.verbose {
                        let line = format!("removed {}\n", self.q(dst_name));
                        self.rep.print(line.as_bytes());
                    }
                }
            }
        }

        // この実行で作ったシンボリックリンクを通してコピーしない
        if command_line_arg
            && self.dest_info.is_some()
            && !self.x.move_mode
            && self.x.backup_type == BackupType::None
        {
            let dst_lstat = if have_dst_lstat {
                Some(dst_sb)
            } else {
                sys::fstatat(dst_dir, drelname, false).ok()
            };
            if let Some(st) = dst_lstat {
                if s_islnk(st.mode)
                    && self
                        .dest_info
                        .as_ref()
                        .is_some_and(|d| d.seen(dst_relname, &st))
                {
                    self.fail_qq(
                        "will not copy ",
                        src_name,
                        " through just-created symlink ",
                        dst_name,
                        "",
                        None,
                    );
                    return false;
                }
            }
        }

        if self.x.verbose && !self.x.move_mode && !s_isdir(src_mode) {
            self.emit_verbose(src_name, dst_name, dst_backup.as_deref());
        }

        // ハードリンクの保存のため、コピー元の i ノードと作った先の名前を対応付ける
        if rename_errno == 0 {
            earlier_file = None;
        } else if self.x.recursive && s_isdir(src_mode) {
            earlier_file = if command_line_arg {
                self.remember_copied(dst_relname, src_sb.ino, src_sb.dev)
            } else {
                self.src_to_dest_lookup(src_sb.ino, src_sb.dev)
            };
        } else if self.x.move_mode && src_sb.nlink == 1 {
            earlier_file = self.src_to_dest_lookup(src_sb.ino, src_sb.dev);
        } else if self.x.preserve_links
            && !self.x.hard_link
            && (1 < src_sb.nlink
                || (command_line_arg && self.x.dereference == Dereference::CommandLineArguments)
                || self.x.dereference == Dereference::Always)
        {
            earlier_file = self.remember_copied(dst_relname, src_sb.ino, src_sb.dev);
        }

        // 以降の失敗は un_backup (作ったバックアップを元に戻す) を通る
        let result: Result<bool, ()> = 'body: {
            if let Some(earlier) = earlier_file.clone() {
                if s_isdir(src_mode) {
                    if same_nameat(&Dir::cwd(), src_name, dst_dir, &earlier) {
                        self.fail_qq(
                            "cannot copy a directory, ",
                            &self.top_level_src_name.clone(),
                            ", into itself, ",
                            &self.top_level_dst_name.clone(),
                            "",
                            None,
                        );
                        *copy_into_self = true;
                        break 'body Err(());
                    } else if same_nameat(dst_dir, dst_relname, dst_dir, &earlier) {
                        self.fail_q(
                            "warning: source directory ",
                            &self.top_level_src_name.clone(),
                            " specified more than once",
                            None,
                        );
                        if self.x.move_mode {
                            *rename_succeeded = true;
                        }
                        return true;
                    } else if self.x.dereference == Dereference::Always
                        || (command_line_arg
                            && self.x.dereference == Dereference::CommandLineArguments)
                    {
                        // -L で同じディレクトリに 2 回以上出会った: そのままコピーする
                    } else {
                        let e = subst_suffix(dst_name, rel_off, &earlier);
                        self.fail_qq(
                            "will not create hard link ",
                            dst_name,
                            " to directory ",
                            &e,
                            "",
                            None,
                        );
                        break 'body Err(());
                    }
                } else {
                    if !self.create_hard_link(
                        None,
                        dst_dir,
                        &earlier,
                        dst_name,
                        dst_dir,
                        rel_off,
                        true,
                        self.x.verbose,
                        dereference,
                    ) {
                        break 'body Err(());
                    }
                    return true;
                }
            }

            if self.x.move_mode {
                if rename_errno == sys::EEXIST {
                    rename_errno = match sys::renameat(&Dir::cwd(), src_name, dst_dir, drelname) {
                        Ok(()) => 0,
                        Err(e) => sys::errno(&e),
                    };
                }
                if rename_errno == 0 {
                    if self.x.verbose {
                        self.rep.print(b"renamed ");
                        self.emit_verbose(src_name, dst_name, dst_backup.as_deref());
                    }
                    *rename_succeeded = true;
                    if command_line_arg && !self.x.last_file {
                        if let Some(d) = &mut self.dest_info {
                            d.record(dst_relname, &src_sb);
                        }
                    }
                    return true;
                }
                if rename_errno == sys::EINVAL {
                    self.fail_qq(
                        "cannot move ",
                        &self.top_level_src_name.clone(),
                        " to a subdirectory of itself, ",
                        &self.top_level_dst_name.clone(),
                        "",
                        None,
                    );
                    *copy_into_self = true;
                    return true;
                }
                if rename_errno != sys::EXDEV || self.x.no_copy {
                    let e = sys::from_errno(rename_errno);
                    let to_dst = [
                        sys::EDQUOT,
                        sys::EEXIST,
                        sys::EISDIR,
                        sys::EMLINK,
                        sys::ENOSPC,
                        sys::ETXTBSY,
                        sys::ENOTEMPTY,
                    ]
                    .contains(&rename_errno);
                    let msg = if to_dst {
                        format!("cannot overwrite {}", self.q(dst_name))
                    } else {
                        format!("cannot move {} to {}", self.q(src_name), self.q(dst_name))
                    };
                    self.err_io(msg, &e);
                    self.forget_created(src_sb.ino, src_sb.dev);
                    return false;
                }
                if let Err(e) = sys::unlinkat(dst_dir, drelname, s_isdir(src_mode)) {
                    if sys::errno(&e) != sys::ENOENT {
                        self.fail_qq(
                            "inter-device move failed: ",
                            src_name,
                            " to ",
                            dst_name,
                            "; unable to remove target",
                            Some(&e),
                        );
                        self.forget_created(src_sb.ino, src_sb.dev);
                        return false;
                    }
                }
                if self.x.verbose && !s_isdir(src_mode) {
                    self.rep.print(b"copied ");
                    self.emit_verbose(src_name, dst_name, dst_backup.as_deref());
                }
                new_dst = true;
            }

            let dst_mode_bits = (if self.x.set_mode {
                self.x.mode
            } else {
                src_mode
            }) & CHMOD_MODE_BITS;
            let mut omitted_permissions = dst_mode_bits
                & if self.x.preserve_ownership {
                    S_IRWXG | S_IRWXO
                } else if s_isdir(src_mode) {
                    S_IWGRP | S_IWOTH
                } else {
                    0
                };
            let mut delayed_ok = true;

            if s_isdir(src_mode) {
                if self.ancestors.contains(&(src_sb.dev, src_sb.ino)) {
                    self.fail_q("cannot copy cyclic symbolic link ", src_name, "", None);
                    break 'body Err(());
                }
                if new_dst || !s_isdir(dst_sb.mode) {
                    let mode = dst_mode_bits & !omitted_permissions;
                    if let Err(e) = sys::mkdirat(dst_dir, drelname, mode) {
                        self.fail_q("cannot create directory ", dst_name, "", Some(&e));
                        break 'body Err(());
                    }
                    match sys::fstatat(dst_dir, drelname, false) {
                        Err(e) => {
                            self.fail_q("cannot stat ", dst_name, "", Some(&e));
                            break 'body Err(());
                        }
                        Ok(st) => {
                            dst_sb = st;
                            if dst_sb.mode & S_IRWXU != S_IRWXU {
                                dst_mode = dst_sb.mode;
                                restore_dst_mode = true;
                                if let Err(e) = sys::lchmodat(dst_dir, drelname, dst_mode | S_IRWXU)
                                {
                                    let msg =
                                        format!("setting permissions for {}", self.q(dst_name));
                                    self.err_io(msg, &e);
                                    break 'body Err(());
                                }
                            }
                        }
                    }
                    if !*first_dir_created {
                        self.remember_copied(dst_relname, dst_sb.ino, dst_sb.dev);
                        *first_dir_created = true;
                    }
                    if self.x.verbose {
                        if self.x.move_mode {
                            let line = format!("created directory {}\n", self.q(dst_name));
                            self.rep.print(line.as_bytes());
                        } else {
                            self.emit_verbose(src_name, dst_name, None);
                        }
                    }
                } else {
                    omitted_permissions = 0;
                }

                let crosses = self.x.one_file_system && parent.is_some_and(|p| p.dev != src_sb.dev);
                if !crosses {
                    self.ancestors.push((src_sb.dev, src_sb.ino));
                    delayed_ok = self.copy_dir(
                        src_name,
                        dst_name,
                        dst_dir,
                        rel_off,
                        new_dst,
                        &src_sb,
                        first_dir_created,
                        copy_into_self,
                    );
                    self.ancestors.pop();
                }
            } else if self.x.symbolic_link {
                dest_is_symlink = true;
                if src_name.first() != Some(&b'/') {
                    let dst_parent = dir_name(dst_relname);
                    let in_current_dir = (dst_dir.is_cwd() && &*dst_parent == b".")
                        || match (
                            sys::stat(b".", true),
                            sys::fstatat(dst_dir, &dst_parent, true),
                        ) {
                            (Ok(dot), Ok(p)) => dot.same_inode(&p),
                            _ => true,
                        };
                    if !in_current_dir {
                        let msg = format!(
                            "{}: can make relative symbolic links only in current directory",
                            self.rep.qf(dst_name)
                        );
                        self.err(msg);
                        break 'body Err(());
                    }
                }
                if let Err(e) = self.force_symlinkat(
                    src_name,
                    dst_dir,
                    dst_relname,
                    self.x.unlink_dest_after_failed_open,
                    None,
                ) {
                    self.fail_qq(
                        "cannot create symbolic link ",
                        dst_name,
                        " to ",
                        src_name,
                        "",
                        Some(&e),
                    );
                    break 'body Err(());
                }
            } else if self.x.hard_link
                && !(!sys::CAN_HARDLINK_SYMLINKS
                    && s_islnk(src_mode)
                    && self.x.dereference == Dereference::Never)
            {
                let replace =
                    self.x.unlink_dest_after_failed_open || interactive == Interactive::AskUser;
                if !self.create_hard_link(
                    Some(src_name),
                    &Dir::cwd(),
                    src_name,
                    dst_name,
                    dst_dir,
                    rel_off,
                    replace,
                    false,
                    dereference,
                ) {
                    break 'body Err(());
                }
            } else if s_isreg(src_mode) || (self.x.copy_as_regular && !s_islnk(src_mode)) {
                copied_as_regular = true;
                if !self.copy_reg(
                    src_name,
                    dst_name,
                    dst_dir,
                    rel_off,
                    dst_mode_bits & S_IRWXUGO,
                    omitted_permissions,
                    &mut new_dst,
                    &src_sb,
                ) {
                    break 'body Err(());
                }
            } else if fsh_common::filemode::s_isfifo(src_mode) {
                let mode = src_mode & !omitted_permissions;
                if sys::mknodat(dst_dir, dst_relname, mode, 0).is_err() {
                    if let Err(e) =
                        sys::mkfifoat(dst_dir, dst_relname, mode & !fsh_common::filemode::S_IFIFO)
                    {
                        self.fail_q("cannot create fifo ", dst_name, "", Some(&e));
                        break 'body Err(());
                    }
                }
            } else if fsh_common::filemode::s_isblk(src_mode)
                || fsh_common::filemode::s_ischr(src_mode)
                || s_issock(src_mode)
            {
                let mode = src_mode & !omitted_permissions;
                if let Err(e) = sys::mknodat(dst_dir, dst_relname, mode, src_sb.rdev) {
                    self.fail_q("cannot create special file ", dst_name, "", Some(&e));
                    break 'body Err(());
                }
            } else if s_islnk(src_mode) {
                dest_is_symlink = true;
                let src_link_val = match sys::readlinkat(&Dir::cwd(), src_name, src_sb.size) {
                    Ok(v) => v,
                    Err(e) => {
                        self.fail_q("cannot read symbolic link ", src_name, "", Some(&e));
                        break 'body Err(());
                    }
                };
                let mut r = self.force_symlinkat(
                    &src_link_val,
                    dst_dir,
                    dst_relname,
                    self.x.unlink_dest_after_failed_open,
                    None,
                );
                if r.is_err()
                    && self.x.update
                    && !new_dst
                    && s_islnk(dst_sb.mode)
                    && usize::try_from(dst_sb.size) == Ok(src_link_val.len())
                {
                    // 作る先が既に同じ値のシンボリックリンクなら成功とする
                    if let Ok(v) = sys::readlinkat(dst_dir, dst_relname, dst_sb.size) {
                        if v == src_link_val {
                            r = Ok(false);
                        }
                    }
                }
                if let Err(e) = r {
                    self.fail_q("cannot create symbolic link ", dst_name, "", Some(&e));
                    break 'body Err(());
                }
                if self.x.preserve_ownership && sys::HAVE_LCHOWN {
                    if let Err(e) = sys::lchownat(dst_dir, dst_relname, src_sb.uid, src_sb.gid) {
                        if !self.chown_failure_ok(&e) {
                            // GNU はこの名前をクォートしない
                            let msg = format!(
                                "failed to preserve ownership for {}",
                                String::from_utf8_lossy(dst_name)
                            );
                            self.err_io(msg, &e);
                            if self.x.require_preserve {
                                break 'body Err(());
                            }
                        }
                    }
                }
            } else {
                self.fail_q("", src_name, " has unknown file type", None);
                break 'body Err(());
            }

            if command_line_arg && self.dest_info.is_some() {
                if let Ok(sb) = sys::fstatat(dst_dir, drelname, false) {
                    if let Some(d) = &mut self.dest_info {
                        d.record(dst_relname, &sb);
                    }
                }
            }

            if self.x.hard_link
                && !s_isdir(src_mode)
                && !(!sys::CAN_HARDLINK_SYMLINKS
                    && s_islnk(src_mode)
                    && self.x.dereference == Dereference::Never)
            {
                break 'body Ok(delayed_ok);
            }
            if copied_as_regular {
                break 'body Ok(delayed_ok);
            }

            if self.x.preserve_timestamps {
                let times = [src_sb.atime, src_sb.mtime];
                if let Err(e) = sys::utimensat(dst_dir, drelname, Some(times), dest_is_symlink) {
                    self.fail_q("preserving times for ", dst_name, "", Some(&e));
                    if self.x.require_preserve {
                        return false;
                    }
                }
            }

            if !dest_is_symlink
                && self.x.preserve_ownership
                && (new_dst || !(src_sb.uid == dst_sb.uid && src_sb.gid == dst_sb.gid))
            {
                match self.set_owner(dst_name, dst_dir, drelname, None, &src_sb, new_dst, &dst_sb) {
                    -1 => return false,
                    0 => src_mode &= !(S_ISUID | S_ISGID | S_ISVTX),
                    _ => {}
                }
            }

            if self.x.preserve_xattr
                && !self.copy_attr(src_name, None, dst_name, None)
                && self.x.require_preserve_xattr
            {
                return false;
            }

            if dest_is_symlink {
                break 'body Ok(delayed_ok);
            }

            if self.x.preserve_mode || self.x.move_mode {
                if !self.copy_acl(src_name, None, dst_name, None, src_mode)
                    && self.x.require_preserve
                {
                    return false;
                }
            } else if self.x.set_mode {
                if !self.set_acl(dst_name, None, self.x.mode) {
                    return false;
                }
            } else if self.x.explicit_no_preserve_mode && new_dst {
                let default_permissions = if s_isdir(src_mode) || s_issock(src_mode) {
                    S_IRWXUGO
                } else {
                    MODE_RW_UGO
                };
                let m = default_permissions & !self.cached_umask();
                if !self.set_acl(dst_name, None, m) {
                    return false;
                }
            } else {
                if omitted_permissions != 0 {
                    omitted_permissions &= !self.cached_umask();
                    if omitted_permissions != 0 && !restore_dst_mode {
                        if new_dst {
                            match sys::fstatat(dst_dir, drelname, false) {
                                Ok(st) => dst_sb = st,
                                Err(e) => {
                                    self.fail_q("cannot stat ", dst_name, "", Some(&e));
                                    return false;
                                }
                            }
                        }
                        dst_mode = dst_sb.mode;
                        if omitted_permissions & !dst_mode != 0 {
                            restore_dst_mode = true;
                        }
                    }
                }
                if restore_dst_mode {
                    if let Err(e) = sys::lchmodat(dst_dir, drelname, dst_mode | omitted_permissions)
                    {
                        self.fail_q("preserving permissions for ", dst_name, "", Some(&e));
                        if self.x.require_preserve {
                            return false;
                        }
                    }
                }
            }
            Ok(delayed_ok)
        };

        match result {
            Ok(ok) => ok,
            Err(()) => {
                // un_backup
                if earlier_file.is_none() {
                    self.forget_created(src_sb.ino, src_sb.dev);
                }
                if let Some(backup) = dst_backup {
                    let relbackup = &backup[rel_off..];
                    match sys::renameat(dst_dir, relbackup, dst_dir, drelname) {
                        Err(e) => {
                            self.fail_q("cannot un-backup ", dst_name, "", Some(&e));
                        }
                        Ok(()) => {
                            if self.x.verbose {
                                let line = format!(
                                    "{} -> {} (unbackup)\n",
                                    self.q(&backup),
                                    self.q(dst_name)
                                );
                                self.rep.print(line.as_bytes());
                            }
                        }
                    }
                }
                false
            }
        }
    }

    /// GNU の `copy_dir`: ディレクトリの中身を再帰的にコピーする。
    #[allow(clippy::too_many_arguments, reason = "GNU の関数と同じ引数")]
    fn copy_dir(
        &mut self,
        src_name_in: &[u8],
        dst_name_in: &[u8],
        dst_dir: &Dir,
        rel_off: usize,
        new_dst: bool,
        src_sb: &Stat,
        first_dir_created_per_command_line_arg: &mut bool,
        copy_into_self: &mut bool,
    ) -> bool {
        let names = match sys::savedir(src_name_in) {
            Ok(n) => n,
            Err(e) => {
                self.fail_q("cannot access ", src_name_in, "", Some(&e));
                return false;
            }
        };
        // -H: コマンドラインのシンボリックリンクだけ辿り、走査で見つけたものは辿らない
        let saved = self.x.dereference;
        if saved == Dereference::CommandLineArguments {
            self.x.dereference = Dereference::Never;
        }
        let mut ok = true;
        let mut new_first_dir_created = false;
        for name in &names {
            let src_name = file_name_concat(src_name_in, name);
            let dst_name = file_name_concat(dst_name_in, name);
            let mut first_dir_created = *first_dir_created_per_command_line_arg;
            let mut local_copy_into_self = false;
            let mut rename_succeeded = false;
            ok &= self.copy_internal(
                &src_name,
                &dst_name,
                dst_dir,
                rel_off,
                i32::from(new_dst),
                Some(src_sb),
                false,
                &mut first_dir_created,
                &mut local_copy_into_self,
                &mut rename_succeeded,
            );
            *copy_into_self |= local_copy_into_self;
            if local_copy_into_self {
                break;
            }
            new_first_dir_created |= first_dir_created;
        }
        self.x.dereference = saved;
        *first_dir_created_per_command_line_arg = new_first_dir_created;
        ok
    }

    /// GNU の `same_file_ok`。
    #[inline(never)]
    fn same_file_ok(
        &mut self,
        src_name: &[u8],
        src_sb: &Stat,
        dst_dir: &Dir,
        dst_relname: &[u8],
        dst_sb: &Stat,
        return_now: &mut bool,
    ) -> bool {
        let x = &self.x;
        let same = src_sb.same_inode(dst_sb);
        *return_now = false;
        if same && x.hard_link {
            *return_now = true;
            return true;
        }
        let src_sb_link: Stat;
        let dst_sb_link: Stat;
        let same_link: bool;
        if x.dereference == Dereference::Never {
            same_link = same;
            if s_islnk(src_sb.mode) && s_islnk(dst_sb.mode) {
                let sn = same_nameat(&Dir::cwd(), src_name, dst_dir, dst_relname);
                if !sn {
                    if x.backup_type != BackupType::None {
                        return true;
                    }
                    if same_link {
                        *return_now = true;
                        return !x.move_mode;
                    }
                }
                return !sn;
            }
            src_sb_link = *src_sb;
            dst_sb_link = *dst_sb;
        } else {
            if !same {
                return true;
            }
            let (Ok(d), Ok(s)) = (
                sys::fstatat(dst_dir, dst_relname, false),
                sys::stat(src_name, false),
            ) else {
                return true;
            };
            src_sb_link = s;
            dst_sb_link = d;
            same_link = src_sb_link.same_inode(&dst_sb_link);
            if s_islnk(src_sb_link.mode)
                && s_islnk(dst_sb_link.mode)
                && x.unlink_dest_before_opening
            {
                return true;
            }
        }

        if x.backup_type != BackupType::None {
            if !same_link {
                if !x.move_mode
                    && x.dereference != Dereference::Never
                    && s_islnk(src_sb_link.mode)
                    && !s_islnk(dst_sb_link.mode)
                {
                    return false;
                }
                return true;
            }
            return !same_nameat(&Dir::cwd(), src_name, dst_dir, dst_relname);
        }

        if x.move_mode || x.unlink_dest_before_opening {
            if s_islnk(dst_sb_link.mode) {
                return true;
            }
            if same_link
                && 1 < dst_sb_link.nlink
                && !same_nameat(&Dir::cwd(), src_name, dst_dir, dst_relname)
            {
                return !x.move_mode;
            }
        }

        if !s_islnk(src_sb_link.mode) && !s_islnk(dst_sb_link.mode) {
            if !src_sb_link.same_inode(&dst_sb_link) {
                return true;
            }
            if x.hard_link {
                *return_now = true;
                return true;
            }
        }

        if x.move_mode && s_islnk(src_sb.mode) && 1 < dst_sb_link.nlink {
            if let Some(abs_src) = sys::canonicalize(src_name) {
                return !same_nameat(&Dir::cwd(), &abs_src, dst_dir, dst_relname);
            }
        }

        if x.symbolic_link && s_islnk(dst_sb_link.mode) {
            return true;
        }

        if x.dereference == Dereference::Never {
            let tmp_src = if !s_islnk(src_sb_link.mode) {
                src_sb_link
            } else {
                match sys::stat(src_name, true) {
                    Ok(s) => s,
                    Err(_) => return true,
                }
            };
            let tmp_dst = if !s_islnk(dst_sb_link.mode) {
                dst_sb_link
            } else {
                match sys::fstatat(dst_dir, dst_relname, true) {
                    Ok(s) => s,
                    Err(_) => return true,
                }
            };
            if !tmp_src.same_inode(&tmp_dst) {
                return true;
            }
            if x.hard_link {
                *return_now = !s_islnk(dst_sb_link.mode);
                return true;
            }
        }
        false
    }

    /// GNU の `writable_destination`。
    fn writable_destination(dst_dir: &Dir, dst_relname: &[u8], mode: u32) -> bool {
        s_islnk(mode) || sys::can_write_any_file() || sys::writable(dst_dir, dst_relname)
    }

    /// GNU の `overwrite_ok`: 置き換えてよいか問い合わせる。
    #[inline(never)]
    fn overwrite_ok(
        &mut self,
        dst_name: &[u8],
        dst_dir: &Dir,
        dst_relname: &[u8],
        dst_sb: &Stat,
    ) -> bool {
        let prog = self.rep.prog;
        let msg = if !Self::writable_destination(dst_dir, dst_relname, dst_sb.mode) {
            let perms = strmode(dst_sb.mode);
            let perms = String::from_utf8_lossy(&perms[1..10]).into_owned();
            let m = dst_sb.mode & CHMOD_MODE_BITS;
            if self.x.move_mode
                || self.x.unlink_dest_before_opening
                || self.x.unlink_dest_after_failed_open
            {
                format!(
                    "{prog}: replace {}, overriding mode {m:04o} ({perms})? ",
                    self.q(dst_name)
                )
            } else {
                format!(
                    "{prog}: unwritable {} (mode {m:04o}, {perms}); try anyway? ",
                    self.q(dst_name)
                )
            }
        } else {
            format!("{prog}: overwrite {}? ", self.q(dst_name))
        };
        self.rep.prompt(&msg);
        self.input.yesno()
    }

    /// GNU の `abandon_move`。
    #[inline(never)]
    fn abandon_move(
        &mut self,
        dst_name: &[u8],
        dst_dir: &Dir,
        dst_relname: &[u8],
        dst_sb: &Stat,
    ) -> bool {
        let i = self.x.interactive;
        i == Interactive::AlwaysNo
            || i == Interactive::AlwaysSkip
            || ((i == Interactive::AskUser
                || (i == Interactive::Unspecified
                    && self.x.stdin_tty
                    && !Self::writable_destination(dst_dir, dst_relname, dst_sb.mode)))
                && !self.overwrite_ok(dst_name, dst_dir, dst_relname, dst_sb))
    }

    /// GNU の `source_is_dst_backup`。
    #[inline(never)]
    fn source_is_dst_backup(
        &self,
        srcbase: &[u8],
        src_st: &Stat,
        dst_dir: &Dir,
        dst_relname: &[u8],
    ) -> bool {
        let dstbase = last_component(dst_relname);
        let suffix = &self.x.backup_suffix;
        if !(srcbase.len() == dstbase.len() + suffix.len()
            && srcbase.starts_with(dstbase)
            && &srcbase[dstbase.len()..] == suffix.as_slice())
        {
            return false;
        }
        let mut dst_back = dst_relname.to_vec();
        dst_back.extend_from_slice(suffix);
        sys::fstatat(dst_dir, &dst_back, true).is_ok_and(|st| st.same_inode(src_st))
    }

    /// GNU の `create_hard_link`。`src_name` が `None` なら、表示用の名前を `dst_name` の
    /// 相対名の部分を `src_relname` に置き換えて作る。
    #[inline(never)]
    #[allow(clippy::too_many_arguments, reason = "GNU の関数と同じ引数")]
    fn create_hard_link(
        &mut self,
        src_name: Option<&[u8]>,
        src_dir: &Dir,
        src_relname: &[u8],
        dst_name: &[u8],
        dst_dir: &Dir,
        rel_off: usize,
        replace: bool,
        verbose: bool,
        dereference: bool,
    ) -> bool {
        let dst_relname = &dst_name[rel_off..];
        match self.force_linkat(
            src_dir,
            src_relname,
            dst_dir,
            dst_relname,
            dereference,
            replace,
        ) {
            Err(e) => {
                let src = match src_name {
                    Some(s) => s.to_vec(),
                    None => subst_suffix(dst_name, rel_off, src_relname),
                };
                self.fail_qq(
                    "cannot create hard link ",
                    dst_name,
                    " to ",
                    &src,
                    "",
                    Some(&e),
                );
                false
            }
            Ok(existed) => {
                if existed && verbose {
                    let line = format!("removed {}\n", self.q(dst_name));
                    self.rep.print(line.as_bytes());
                }
                true
            }
        }
    }

    /// gnulib の `try_tempname_len`: `dest` と同じディレクトリの `CuXXXXXX` の名前で `create` を
    /// 試し、既にある名前なら別の名前で試し直す。作った名前を返す。
    fn try_tempname(
        &mut self,
        dest: &[u8],
        mut create: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<Vec<u8>> {
        const LETTERS: &[u8; 62] =
            b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        const ATTEMPTS: u32 = 62 * 62 * 62;
        let dirlen = fsh_common::filename::last_component_offset(dest);
        let mut tmp = Vec::with_capacity(dirlen + 8);
        tmp.extend_from_slice(&dest[..dirlen]);
        tmp.extend_from_slice(b"CuXXXXXX");
        let xpos = tmp.len() - 6;
        if self.rng == 0 {
            self.rng = random_seed() | 1;
        }
        for _ in 0..ATTEMPTS {
            let mut r = self.rng;
            r ^= r >> 12;
            r ^= r << 25;
            r ^= r >> 27;
            self.rng = r;
            let mut v = r.wrapping_mul(0x2545_f491_4f6c_dd1d);
            for c in &mut tmp[xpos..] {
                *c = LETTERS[(v % 62) as usize];
                v /= 62;
            }
            match create(&tmp) {
                Ok(()) => return Ok(tmp),
                Err(e) if sys::errno(&e) == sys::EEXIST => {}
                Err(e) => return Err(e),
            }
        }
        Err(sys::from_errno(sys::EEXIST))
    }

    /// gnulib の `force_linkat`。成功したら、作る先が既にあった (置き換えた) かを返す。
    #[inline(never)]
    fn force_linkat(
        &mut self,
        src_dir: &Dir,
        src: &[u8],
        dst_dir: &Dir,
        dst: &[u8],
        follow: bool,
        force: bool,
    ) -> io::Result<bool> {
        match sys::linkat(src_dir, src, dst_dir, dst, follow) {
            Ok(()) => return Ok(false),
            Err(e) if !force || sys::errno(&e) != sys::EEXIST => return Err(e),
            Err(_) => {}
        }
        let tmp = self.try_tempname(dst, |t| sys::linkat(src_dir, src, dst_dir, t, follow))?;
        let r = sys::renameat(dst_dir, &tmp, dst_dir, dst);
        let _ = sys::unlinkat(dst_dir, &tmp, false);
        r.map(|()| true)
    }

    /// gnulib の `force_symlinkat`。`errno` が `Some` なら既に試した結果。
    #[inline(never)]
    fn force_symlinkat(
        &mut self,
        src: &[u8],
        dst_dir: &Dir,
        dst: &[u8],
        force: bool,
        tried: Option<io::Error>,
    ) -> io::Result<bool> {
        let r = match tried {
            Some(e) => Err(e),
            None => sys::symlinkat(src, dst_dir, dst),
        };
        match r {
            Ok(()) => return Ok(false),
            Err(e) if !force || sys::errno(&e) != sys::EEXIST => return Err(e),
            Err(_) => {}
        }
        let tmp = self.try_tempname(dst, |t| sys::symlinkat(src, dst_dir, t))?;
        if let Err(e) = sys::renameat(dst_dir, &tmp, dst_dir, dst) {
            let _ = sys::unlinkat(dst_dir, &tmp, false);
            return Err(e);
        }
        Ok(true)
    }

    /// GNU の `set_owner`。1: 成功、0: 失敗したが構わない、-1: 失敗。
    #[inline(never)]
    #[allow(clippy::too_many_arguments, reason = "GNU の関数と同じ引数")]
    fn set_owner(
        &mut self,
        dst_name: &[u8],
        dst_dir: &Dir,
        dst_relname: &[u8],
        dest_desc: Option<&File>,
        src_sb: &Stat,
        new_dst: bool,
        dst_sb: &Stat,
    ) -> i32 {
        let (uid, gid) = (src_sb.uid, src_sb.gid);
        if !new_dst && (self.x.preserve_mode || self.x.move_mode || self.x.set_mode) {
            let old_mode = dst_sb.mode;
            let new_mode = if self.x.preserve_mode || self.x.move_mode {
                src_sb.mode
            } else {
                self.x.mode
            };
            let restrictive_temp_mode = old_mode & new_mode & S_IRWXU;
            let needed = sys::USE_ACL
                || old_mode & CHMOD_MODE_BITS & (!new_mode | S_ISUID | S_ISGID | S_ISVTX) != 0;
            if needed {
                if let Err(e) = sys::qset_acl(dst_name, dest_desc, restrictive_temp_mode) {
                    if !self.owner_failure_ok(&e) {
                        self.fail_q("clearing permissions for ", dst_name, "", Some(&e));
                    }
                    return -i32::from(self.x.require_preserve);
                }
            }
        }
        let r = match dest_desc {
            Some(f) => {
                let r = sys::fchown(f, uid, gid);
                if let Err(e) = &r {
                    let code = sys::errno(e);
                    if code == sys::EPERM || code == sys::EINVAL {
                        let _ = sys::fchown(f, sys::NO_ID, gid);
                    }
                }
                r
            }
            None => {
                let r = sys::lchownat(dst_dir, dst_relname, uid, gid);
                if let Err(e) = &r {
                    let code = sys::errno(e);
                    if code == sys::EPERM || code == sys::EINVAL {
                        let _ = sys::lchownat(dst_dir, dst_relname, sys::NO_ID, gid);
                    }
                }
                r
            }
        };
        let Err(e) = r else {
            return 1;
        };
        if !self.chown_failure_ok(&e) {
            self.fail_q("failed to preserve ownership for ", dst_name, "", Some(&e));
            if self.x.require_preserve {
                return -1;
            }
        }
        0
    }

    /// GNU の `copy_attr`: 拡張属性をコピーする。
    #[inline(never)]
    fn copy_attr(
        &mut self,
        src_name: &[u8],
        src: Option<&File>,
        dst_name: &[u8],
        dst: Option<&File>,
    ) -> bool {
        if !sys::HAVE_XATTR {
            return true;
        }
        let all_errors = !self.x.data_copy_required || self.x.require_preserve_xattr;
        let some_errors = !all_errors && !self.x.reduce_diagnostics;
        let mut errors = Vec::new();
        let ok = sys::copy_xattrs(src_name, src, dst_name, dst, &mut |e| errors.push(e));
        if all_errors || some_errors {
            for e in errors {
                let code = sys::errno(e.error());
                if !all_errors && (code == sys::ENOTSUP || code == sys::ENODATA) {
                    continue;
                }
                let msg = match &e {
                    AttrError::List(_) => format!("listing attributes of {}", self.q(src_name)),
                    AttrError::Get(n, _) => {
                        format!("getting attribute {} of {}", self.q(n), self.q(src_name))
                    }
                    AttrError::Set(n, _) => {
                        format!("setting attribute {} for {}", self.q(n), self.q(dst_name))
                    }
                    AttrError::SetAll(_) => format!("setting attributes for {}", self.q(dst_name)),
                };
                self.err_io(msg, e.error());
            }
        }
        ok
    }

    /// gnulib の `copy_acl`: モードと ACL をコピーする。失敗すれば表示して偽を返す。
    #[inline(never)]
    fn copy_acl(
        &mut self,
        src_name: &[u8],
        src: Option<&File>,
        dst_name: &[u8],
        dst: Option<&File>,
        mode: u32,
    ) -> bool {
        match sys::qcopy_acl(src_name, src, dst_name, dst, mode) {
            Ok(()) => true,
            Err(e) => {
                let msg = format!("preserving permissions for {}", self.rep.ql(dst_name));
                self.err_io(msg, &e);
                false
            }
        }
    }

    /// gnulib の `set_acl`。
    #[inline(never)]
    fn set_acl(&mut self, name: &[u8], f: Option<&File>, mode: u32) -> bool {
        match sys::qset_acl(name, f, mode) {
            Ok(()) => true,
            Err(e) => {
                let msg = format!("setting permissions for {}", self.rep.ql(name));
                self.err_io(msg, &e);
                false
            }
        }
    }

    /// GNU の `handle_clone_fail`。この先も続けてよければ真。
    #[allow(clippy::too_many_arguments, reason = "GNU の関数と同じ引数")]
    fn handle_clone_fail(
        &mut self,
        e: &io::Error,
        dst_dir: &Dir,
        dst_relname: &[u8],
        src_name: &[u8],
        dst_name: &[u8],
        dest: Option<&File>,
        new_dst: bool,
    ) -> bool {
        let code = sys::errno(e);
        let report_failure = is_terminal_error(code);
        let always = self.x.reflink_mode == ReflinkType::Always;
        if always || report_failure {
            self.fail_qq(
                "failed to clone ",
                dst_name,
                " from ",
                src_name,
                "",
                Some(e),
            );
        }
        if new_dst
            && always
            && (!report_failure
                || dest.is_some_and(|f| fsh_common::seek_end(f).is_ok_and(|p| p == 0)))
        {
            if let Err(e) = sys::unlinkat(dst_dir, dst_relname, false) {
                if sys::errno(&e) != sys::ENOENT {
                    self.fail_q("cannot remove ", dst_name, "", Some(&e));
                }
            }
        }
        if !report_failure {
            self.debug.reflink = DebugVal::Unsupported;
        }
        !(always || report_failure)
    }

    /// GNU の `copy_reg`: 通常のファイルをコピーする。
    #[inline(never)]
    #[allow(clippy::too_many_arguments, reason = "GNU の関数と同じ引数")]
    fn copy_reg(
        &mut self,
        src_name: &[u8],
        dst_name: &[u8],
        dst_dir: &Dir,
        rel_off: usize,
        dst_mode: u32,
        omitted_permissions: u32,
        new_dst: &mut bool,
        src_sb: &Stat,
    ) -> bool {
        self.debug = CopyDebug {
            offload: DebugVal::Unknown,
            reflink: if self.x.reflink_mode != ReflinkType::Never {
                DebugVal::Unknown
            } else {
                DebugVal::No
            },
            sparse_detection: DebugVal::Unknown,
        };
        let ok = self.copy_reg_inner(
            src_name,
            dst_name,
            dst_dir,
            rel_off,
            dst_mode,
            omitted_permissions,
            new_dst,
            src_sb,
        );
        // GNU はコピー元を開けなかった場合は表示しない
        if self.x.debug && self.source_opened {
            self.emit_debug();
        }
        ok
    }

    #[allow(clippy::too_many_arguments, reason = "GNU の関数と同じ引数")]
    fn copy_reg_inner(
        &mut self,
        src_name: &[u8],
        dst_name: &[u8],
        dst_dir: &Dir,
        rel_off: usize,
        dst_mode: u32,
        mut omitted_permissions: u32,
        new_dst: &mut bool,
        src_sb: &Stat,
    ) -> bool {
        let dst_relname = &dst_name[rel_off..];
        let mut data_copy_required = self.x.data_copy_required;
        let preserve_xattr = sys::HAVE_XATTR && self.x.preserve_xattr;
        let mut src_mode = src_sb.mode;

        self.source_opened = false;
        let source = match sys::open_read(src_name, self.x.dereference == Dereference::Never) {
            Ok(f) => {
                self.source_opened = true;
                f
            }
            Err(e) => {
                self.fail_q("cannot open ", src_name, " for reading", Some(&e));
                return false;
            }
        };
        let mut return_val = true;
        let src_open_sb = match sys::fstat(&source) {
            Ok(s) => s,
            Err(e) => {
                self.fail_q("cannot fstat ", src_name, "", Some(&e));
                return self.close_src(source, src_name, false);
            }
        };
        if !src_sb.same_inode(&src_open_sb) {
            self.fail_q(
                "skipping file ",
                src_name,
                ", as it was replaced while being copied",
                None,
            );
            return self.close_src(source, src_name, false);
        }

        let mut dest: Option<File> = None;
        let mut dest_err: Option<io::Error> = None;
        if !*new_dst {
            let how = sys::WriteOpen {
                truncate: data_copy_required,
                create: false,
                exclusive: false,
            };
            match sys::open_write(dst_dir, dst_relname, how, 0) {
                Ok(f) => dest = Some(f),
                Err(e) => dest_err = Some(e),
            }
            if let Some(e) = &dest_err {
                if sys::errno(e) != sys::ENOENT && self.x.unlink_dest_after_failed_open {
                    match sys::unlinkat(dst_dir, dst_relname, false) {
                        Ok(()) => {
                            if self.x.verbose {
                                let line = format!("removed {}\n", self.q(dst_name));
                                self.rep.print(line.as_bytes());
                            }
                        }
                        Err(e) if sys::errno(&e) != sys::ENOENT => {
                            self.fail_q("cannot remove ", dst_name, "", Some(&e));
                            return self.close_src(source, src_name, false);
                        }
                        Err(_) => {}
                    }
                    dest_err = Some(sys::from_errno(sys::ENOENT));
                }
            }
            if dest_err
                .as_ref()
                .is_some_and(|e| sys::errno(e) == sys::ENOENT)
            {
                *new_dst = true;
            }
        }

        let mut extra_permissions = 0;
        if *new_dst {
            let open_mode = (dst_mode & !omitted_permissions)
                | if preserve_xattr && !self.x.owner_privileges {
                    S_IWUSR
                } else {
                    0
                };
            extra_permissions = open_mode & !dst_mode;
            let how = sys::WriteOpen {
                truncate: false,
                create: true,
                exclusive: true,
            };
            let mut r = sys::open_write(dst_dir, dst_relname, how, open_mode);
            if let Err(e) = &r {
                if sys::errno(e) == sys::EEXIST
                    && !self.x.move_mode
                    && sys::is_symlink_at(dst_dir, dst_relname)
                {
                    if self.x.open_dangling_dest_symlink {
                        let how = sys::WriteOpen {
                            exclusive: false,
                            ..how
                        };
                        r = sys::open_write(dst_dir, dst_relname, how, open_mode);
                    } else {
                        let msg =
                            format!("not writing through dangling symlink {}", self.q(dst_name));
                        self.err(msg);
                        return self.close_src(source, src_name, false);
                    }
                }
            }
            match r {
                Ok(f) => {
                    dest = Some(f);
                    dest_err = None;
                }
                Err(e) => {
                    let e = if sys::errno(&e) == sys::EISDIR && dst_name.last() == Some(&b'/') {
                        sys::from_errno(sys::ENOTDIR)
                    } else {
                        e
                    };
                    dest_err = Some(e);
                }
            }
        } else {
            omitted_permissions = 0;
        }

        let Some(dest) = dest else {
            let e = dest_err.unwrap_or_else(|| sys::from_errno(sys::ENOENT));
            self.fail_q("cannot create regular file ", dst_name, "", Some(&e));
            return self.close_src(source, src_name, false);
        };

        // 以降の失敗は close_src_and_dst_desc を通る
        let r: bool = 'body: {
            // 作る先の fstat を (GNU と異なり) クローンの前に行い、デバイスを調べる。クローンで変わるのは
            // 大きさだけで、以降は大きさを使わない (内容をコピーする場合はクローンが失敗している)
            let mut early_sb = None;
            if data_copy_required && self.x.reflink_mode != ReflinkType::Never {
                let dst_sb = match sys::fstat(&dest) {
                    Ok(s) => s,
                    Err(e) => {
                        self.fail_q("cannot fstat ", dst_name, "", Some(&e));
                        break 'body false;
                    }
                };
                early_sb = Some(dst_sb);
                let devs = (src_open_sb.dev, dst_sb.dev);
                let use_cache = self.x.reflink_mode == ReflinkType::Auto;
                let cached = match self.clone_unsupported {
                    Some((s, d, code)) if use_cache && (s, d) == devs => {
                        Some(Err(sys::from_errno(code)))
                    }
                    _ => None,
                };
                let r = cached.unwrap_or_else(|| {
                    let r = sys::clone_file(&dest, &source);
                    if let Err(e) = &r {
                        let code = sys::errno(e);
                        if use_cache && (code == sys::ENOTTY || sys::is_enotsup(code)) {
                            self.clone_unsupported = Some((devs.0, devs.1, code));
                        }
                    }
                    r
                });
                match r {
                    Ok(()) => {
                        data_copy_required = false;
                        self.debug.reflink = DebugVal::Yes;
                    }
                    Err(e) => {
                        if !self.handle_clone_fail(
                            &e,
                            dst_dir,
                            dst_relname,
                            src_name,
                            dst_name,
                            Some(&dest),
                            *new_dst,
                        ) {
                            break 'body false;
                        }
                    }
                }
            }

            let sb = if !(data_copy_required || self.x.preserve_ownership || extra_permissions != 0)
            {
                Stat::default()
            } else if let Some(sb) = early_sb {
                sb
            } else {
                match sys::fstat(&dest) {
                    Ok(s) => s,
                    Err(e) => {
                        self.fail_q("cannot fstat ", dst_name, "", Some(&e));
                        break 'body false;
                    }
                }
            };

            let temporary_mode = sb.mode | extra_permissions;
            if temporary_mode != sb.mode && sys::fchmod(&dest, temporary_mode).is_err() {
                extra_permissions = 0;
            }

            if data_copy_required {
                let opts = crate::data::ContentsOptions {
                    sparse_mode: self.x.sparse_mode,
                    allow_reflink: self.x.reflink_mode != ReflinkType::Never,
                };
                let mut buf = std::mem::take(&mut self.buf);
                let res = crate::data::copy_contents(
                    &source,
                    &dest,
                    &src_open_sb,
                    &sb,
                    &opts,
                    &mut buf,
                    &mut self.debug,
                );
                self.buf = buf;
                if let Err(e) = res {
                    self.report_data_error(&e, src_name, dst_name);
                    break 'body false;
                }
            }

            if self.x.preserve_timestamps {
                let times = [src_sb.atime, src_sb.mtime];
                if let Err(e) = sys::futimens(&dest, times) {
                    self.fail_q("preserving times for ", dst_name, "", Some(&e));
                    if self.x.require_preserve {
                        break 'body false;
                    }
                }
            }

            if self.x.preserve_ownership && !(src_sb.uid == sb.uid && src_sb.gid == sb.gid) {
                match self.set_owner(
                    dst_name,
                    dst_dir,
                    dst_relname,
                    Some(&dest),
                    src_sb,
                    *new_dst,
                    &sb,
                ) {
                    -1 => break 'body false,
                    0 => src_mode &= !(S_ISUID | S_ISGID | S_ISVTX),
                    _ => {}
                }
            }

            let mut rv = true;
            if preserve_xattr
                && !self.copy_attr(src_name, Some(&source), dst_name, Some(&dest))
                && self.x.require_preserve_xattr
            {
                rv = false;
            }

            if self.x.preserve_mode || self.x.move_mode {
                if !self.copy_acl(src_name, Some(&source), dst_name, Some(&dest), src_mode)
                    && self.x.require_preserve
                {
                    rv = false;
                }
            } else if self.x.set_mode {
                if !self.set_acl(dst_name, Some(&dest), self.x.mode) {
                    rv = false;
                }
            } else if self.x.explicit_no_preserve_mode && *new_dst {
                let m = MODE_RW_UGO & !self.cached_umask();
                if !self.set_acl(dst_name, Some(&dest), m) {
                    rv = false;
                }
            } else if omitted_permissions | extra_permissions != 0 {
                omitted_permissions &= !self.cached_umask();
                if omitted_permissions | extra_permissions != 0 {
                    let m = dst_mode & !self.cached_umask();
                    if let Err(e) = sys::fchmod(&dest, m) {
                        self.fail_q("preserving permissions for ", dst_name, "", Some(&e));
                        if self.x.require_preserve {
                            rv = false;
                        }
                    }
                }
            }
            rv
        };
        return_val &= r;
        if let Err(e) = sys::close(dest) {
            self.fail_q("failed to close ", dst_name, "", Some(&e));
            return_val = false;
        }
        self.close_src(source, src_name, return_val)
    }

    fn close_src(&mut self, source: File, src_name: &[u8], ok: bool) -> bool {
        match sys::close(source) {
            Ok(()) => ok,
            Err(e) => {
                self.fail_q("failed to close ", src_name, "", Some(&e));
                false
            }
        }
    }

    #[inline(never)]
    fn report_data_error(&mut self, e: &DataError, src_name: &[u8], dst_name: &[u8]) {
        let (s, d) = (self.q(src_name), self.q(dst_name));
        match e {
            DataError::Read(e) => self.err_io(format!("error reading {s}"), e),
            DataError::Write(e) => self.err_io(format!("error writing {d}"), e),
            DataError::Copy(e) => self.err_io(format!("error copying {s} to {d}"), e),
            DataError::LseekDst(e) => self.err_io(format!("cannot lseek {d}"), e),
            DataError::LseekSrc(e) => self.err_io(format!("cannot lseek {s}"), e),
            DataError::Dealloc(e) => self.err_io(format!("error deallocating {d}"), e),
            DataError::WriteFailed(e) => {
                let df = self.rep.qf(dst_name);
                self.err_io(format!("{df}: write failed"), e);
            }
            DataError::Extend(e) => self.err_io(format!("failed to extend {d}"), e),
            DataError::Overflow => self.err(format!("overflow reading {s}")),
        }
    }
}

/// GNU の `is_terminal_error`。
fn is_terminal_error(err: i32) -> bool {
    err == sys::EIO || err == sys::ENOMEM || err == sys::ENOSPC || err == sys::EDQUOT
}

/// 一時的な名前の乱数の種 (std の `RandomState` の乱数の鍵で、時刻とプロセス ID をハッシュする)。
fn random_seed() -> u64 {
    use std::hash::BuildHasher;
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    std::collections::hash_map::RandomState::new().hash_one((t, std::process::id()))
}
