//! 子プロセスの起動と待機 (install の strip・sort の `--compress-program`・split の `--filter`)。
//!
//! Linux の glibc では、std の `std::process::Command::spawn` が `pidfd_spawnp`・`pidfd_getpid`
//! (GLIBC_2.39) を弱い参照で使う。シンボルは弱いが、`.gnu.version_r` の GLIBC_2.39 の項目に WEAK の
//! 印が無いため、glibc 2.39 未満では ld.so が起動を拒否する (配布物は glibc 2.34 以降を対象にしている。
//! docs/install.md と `.github/scripts/check-linux-binaries.sh` を参照)。そこで Unix では
//! `posix_spawn`・`posix_spawnp` を直接呼ぶ。Unix 以外では std の `Command` を包むだけ。
//!
//! 必要な機能だけを持つ: 引数 (`argv[0]` の指定を含む)、環境変数の追加、標準入力・標準出力の
//! パイプかファイルへの付け替え、起動時に閉じていた fd 0〜2 を閉じたまま渡すこと
//! ([`Command::close_in_child`])、待機と終了状態の取得。
//!
//! Unix での子の状態は std の `Command` と同じにする。
//!
//! - シグナルマスクは空にし、SIGPIPE は既定の動作に戻す (Rust の `main` は SIGPIPE を無視し、無視の
//!   設定は `exec` で引き継がれるため)。ほかのシグナルの処理は `exec` の規則どおり (捕捉していた
//!   ものは既定に戻り、無視していたものは無視のまま)。
//! - 付け替えない標準入出力は親から受け継ぐ。親のほかの fd は `O_CLOEXEC` で開いているので渡らない
//!   (パイプも `O_CLOEXEC` で作る)。
//! - `exec` の失敗は [`Command::spawn`] の `Err` (その `errno`) で返る (glibc 2.24 以降・macOS の
//!   `posix_spawn` は子の `exec` の失敗を返す)。GNU では `fork` した子が `exec` の失敗を表示して
//!   終わるが、ここでは呼び出し側 (親) が同じ文面を表示する。
//! - PATH を探す場合 (既定) は glibc の `execvp` と同じく、シバンの無い実行ファイル (`ENOEXEC`) を
//!   `/bin/sh` で実行し直す (glibc 2.29 以降の `posix_spawnp` はこれを行わない)。`execvp` と同じく
//!   PATH の候補を順に試し、`EACCES`・`ENOENT` などの候補は飛ばして、`ENOEXEC` になったものを
//!   `/bin/sh` に渡す (PATH の空の要素では `./` を付けずに渡す)。macOS の `posix_spawnp` は自分で
//!   `/bin/sh` で実行し直す (空の要素は `./` を付ける。その OS の `execvp` と同じ) ので、ここの探し
//!   直しは通らない。PATH を探さない
//!   場合 ([`Command::search_path`] に偽。GNU の `execl`) は `execv` と同じく実行し直さない。

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};

pub use std::process::ExitStatus;

/// 子の標準入力・標準出力の扱い。
#[derive(Debug)]
pub enum Stdio {
    /// 親から受け継ぐ。
    Inherit,
    /// パイプにする (親の側は [`Child::stdin`]・[`Child::stdout`])。
    Piped,
    /// このファイルにする。
    File(File),
}

impl From<File> for Stdio {
    fn from(f: File) -> Stdio {
        Stdio::File(f)
    }
}

/// 起動する子プロセスの設定 (`std::process::Command` の必要な部分だけ)。
#[derive(Debug)]
pub struct Command {
    program: OsString,
    args: Vec<OsString>,
    #[cfg(unix)]
    arg0: Option<OsString>,
    #[cfg(unix)]
    search_path: bool,
    envs: Vec<(OsString, OsString)>,
    stdin: Stdio,
    stdout: Stdio,
    #[cfg(unix)]
    close_mask: u8,
}

impl Command {
    /// `program` を起動する設定を作る。既定では `execvp` と同じく PATH を探し (`/` を含めばそのまま)、
    /// 標準入出力は親から受け継ぐ。
    pub fn new(program: impl AsRef<OsStr>) -> Command {
        Command {
            program: program.as_ref().to_os_string(),
            args: Vec::new(),
            #[cfg(unix)]
            arg0: None,
            #[cfg(unix)]
            search_path: true,
            envs: Vec::new(),
            stdin: Stdio::Inherit,
            stdout: Stdio::Inherit,
            #[cfg(unix)]
            close_mask: 0,
        }
    }

    /// 引数を加える。
    pub fn arg(&mut self, arg: impl AsRef<OsStr>) -> &mut Command {
        self.args.push(arg.as_ref().to_os_string());
        self
    }

    /// `argv[0]` を `program` 以外にする (Unix だけ。それ以外では何もしない)。
    pub fn arg0(&mut self, arg0: impl AsRef<OsStr>) -> &mut Command {
        #[cfg(unix)]
        {
            self.arg0 = Some(arg0.as_ref().to_os_string());
        }
        #[cfg(not(unix))]
        let _ = arg0;
        self
    }

    /// 偽なら PATH を探さず、`program` をそのままパスとして実行する (`execv`・`execl` と同じ。
    /// `ENOEXEC` の実行し直しもしない)。Unix だけで、それ以外では常に PATH を探す。
    pub fn search_path(&mut self, search: bool) -> &mut Command {
        #[cfg(unix)]
        {
            self.search_path = search;
        }
        #[cfg(not(unix))]
        let _ = search;
        self
    }

    /// 子の環境変数 `key` を `value` にする (親の環境はそのまま受け継ぎ、`setenv` と同じく同じ名前の
    /// 最初の要素を置き換えるか、無ければ末尾に加える)。
    pub fn env(&mut self, key: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> &mut Command {
        self.envs
            .push((key.as_ref().to_os_string(), value.as_ref().to_os_string()));
        self
    }

    /// 子の標準入力を設定する。
    pub fn stdin(&mut self, stdin: impl Into<Stdio>) -> &mut Command {
        self.stdin = stdin.into();
        self
    }

    /// 子の標準出力を設定する。
    pub fn stdout(&mut self, stdout: impl Into<Stdio>) -> &mut Command {
        self.stdout = stdout.into();
        self
    }

    /// 起動時に閉じていた fd のうち `fds` (0〜2) を、閉じた状態で子に渡す
    /// ([`crate::stdfds::was_closed`])。GNU は閉じた fd をそのまま子に渡すため、子の側の挙動 (例: 子の
    /// cat が `standard output: Bad file descriptor` で失敗する) が GNU と同じになる。
    ///
    /// [`Command::stdin`]・[`Command::stdout`] で付け替える fd は閉じない。Unix 以外では何もしない。
    pub fn close_in_child(&mut self, fds: &[i32]) -> &mut Command {
        #[cfg(unix)]
        {
            self.close_mask |= fds
                .iter()
                .filter(|&&fd| crate::stdfds::was_closed(fd))
                .fold(0u8, |m, &fd| m | (1 << fd));
        }
        #[cfg(not(unix))]
        let _ = fds;
        self
    }

    /// 子プロセスを起動する。
    ///
    /// 起動できなければ (プログラムが無い・実行できない・パイプを作れない等) その `errno` を返す。
    /// 引数や環境変数が NUL を含めば `EINVAL`。
    ///
    /// Unix では環境 (`environ`) を読むので、呼び出しの間に他のスレッドが環境を変更しないこと
    /// (std の `Command` も同じく `environ` を読む。fast-shell のコマンドは起動後に環境を変更しない)。
    pub fn spawn(&mut self) -> io::Result<Child> {
        #[cfg(unix)]
        {
            unix::spawn(self)
        }
        #[cfg(not(unix))]
        {
            other::spawn(self)
        }
    }

    /// 子プロセスを起動して終了を待つ。
    pub fn status(&mut self) -> io::Result<ExitStatus> {
        self.spawn()?.wait()
    }
}

#[cfg(unix)]
type PipeWriter = File;
#[cfg(unix)]
type PipeReader = File;
#[cfg(not(unix))]
type PipeWriter = std::process::ChildStdin;
#[cfg(not(unix))]
type PipeReader = std::process::ChildStdout;

/// 子の標準入力へのパイプ (閉じると子は入力の終わりを読む)。
#[derive(Debug)]
pub struct ChildStdin(PipeWriter);

impl Write for ChildStdin {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn write_vectored(&mut self, bufs: &[io::IoSlice<'_>]) -> io::Result<usize> {
        self.0.write_vectored(bufs)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// 子の標準出力からのパイプ。
#[derive(Debug)]
pub struct ChildStdout(PipeReader);

impl Read for ChildStdout {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

/// 起動した子プロセス。
///
/// std の `Child` と同じく、待たずに捨てても子を止めず、待ちもしない。
#[derive(Debug)]
pub struct Child {
    /// [`Stdio::Piped`] にした標準入力の親の側。
    pub stdin: Option<ChildStdin>,
    /// [`Stdio::Piped`] にした標準出力の親の側。
    pub stdout: Option<ChildStdout>,
    #[cfg(unix)]
    pid: libc::pid_t,
    #[cfg(unix)]
    status: Option<ExitStatus>,
    #[cfg(not(unix))]
    inner: std::process::Child,
}

impl Child {
    /// 終了を待って終了状態を返す (`waitpid`。`EINTR` なら待ち直す)。
    ///
    /// std と同じく、先に [`Child::stdin`] を閉じる (子が入力の終わりを待っていても戻れるように)。
    /// 2 回目以降は最初の結果を返す。
    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        drop(self.stdin.take());
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            if let Some(status) = self.status {
                return Ok(status);
            }
            let mut raw = 0;
            loop {
                // SAFETY: `pid` はこの値が起動した子で、まだ回収していない (回収したら `status` に
                // 記録し、ここに来ない)。`raw` は呼び出しの間有効。
                if unsafe { libc::waitpid(self.pid, &mut raw, 0) } != -1 {
                    break;
                }
                let e = io::Error::last_os_error();
                if e.kind() != io::ErrorKind::Interrupted {
                    return Err(e);
                }
            }
            let status = ExitStatus::from_raw(raw);
            self.status = Some(status);
            Ok(status)
        }
        #[cfg(not(unix))]
        {
            self.inner.wait()
        }
    }
}

#[cfg(unix)]
mod unix {
    use std::ffi::{c_char, CString};
    use std::fs::File;
    use std::io;
    use std::mem::MaybeUninit;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::os::unix::ffi::OsStrExt;

    use super::{Child, ChildStdin, ChildStdout, Command, Stdio};

    /// `posix_spawn` 系の戻り値 (0 か `errno`) を `io::Result` にする。
    fn check(r: libc::c_int) -> io::Result<()> {
        if r == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(r))
        }
    }

    fn cstring(s: &[u8]) -> io::Result<CString> {
        CString::new(s).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
    }

    /// ヌルポインタで終わるポインタの配列。
    fn pointers(v: &[CString]) -> Vec<*const c_char> {
        v.iter()
            .map(|s| s.as_ptr())
            .chain(std::iter::once(std::ptr::null()))
            .collect()
    }

    /// `O_CLOEXEC` のパイプ (読む側, 書く側)。
    fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
        let mut fds = [0; 2];
        // SAFETY: `fds` は 2 要素の配列で、呼び出しの間有効。
        #[cfg(not(target_vendor = "apple"))]
        let r = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
        // Apple には pipe2 が無い (std と同じく作ってから印を付ける)
        // SAFETY: 同上。
        #[cfg(target_vendor = "apple")]
        let r = unsafe { libc::pipe(fds.as_mut_ptr()) };
        if r == -1 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: pipe が開いた 2 つの fd で、他の誰も所有していない。
        let (r, w) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        #[cfg(target_vendor = "apple")]
        for fd in [&r, &w] {
            // SAFETY: 開いている fd の印を変えるだけ。
            if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok((r, w))
    }

    /// 子の fd 0〜2 に `dup2` する元の fd。番号が 0〜2 なら 3 以上に複製して持つ
    /// (`dup2 (fd, fd)` は `FD_CLOEXEC` を外さず、他の付け替えで上書きされうるため)。
    struct Source {
        fd: RawFd,
        _owned: Option<OwnedFd>,
    }

    impl Source {
        fn new(fd: RawFd, owned: Option<OwnedFd>) -> io::Result<Source> {
            if fd > 2 {
                return Ok(Source { fd, _owned: owned });
            }
            // SAFETY: 開いている fd を、3 以上の空いた番号に CLOEXEC で複製するだけ。
            let dup = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
            if dup == -1 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: fcntl が作った fd で、他の誰も所有していない。
            let dup = unsafe { OwnedFd::from_raw_fd(dup) };
            Ok(Source {
                fd: dup.as_raw_fd(),
                _owned: Some(dup),
            })
        }
    }

    /// 標準入出力の設定を、子に渡す fd と親が持つパイプの端にする。
    fn prepare(stdio: &Stdio, input: bool) -> io::Result<(Option<Source>, Option<OwnedFd>)> {
        match stdio {
            Stdio::Inherit => Ok((None, None)),
            Stdio::Piped => {
                let (r, w) = pipe()?;
                let (child, parent) = if input { (r, w) } else { (w, r) };
                let fd = child.as_raw_fd();
                Ok((Some(Source::new(fd, Some(child))?), Some(parent)))
            }
            Stdio::File(f) => Ok((Some(Source::new(f.as_raw_fd(), None)?), None)),
        }
    }

    /// `posix_spawn_file_actions_t` (初期化した後は動かさないよう、ヒープに置く)。
    struct FileActions(Box<MaybeUninit<libc::posix_spawn_file_actions_t>>);

    impl FileActions {
        fn new() -> io::Result<FileActions> {
            let mut a = Box::new(MaybeUninit::uninit());
            // SAFETY: 初期化していない領域を初期化する。
            check(unsafe { libc::posix_spawn_file_actions_init(a.as_mut_ptr()) })?;
            Ok(FileActions(a))
        }

        fn as_mut_ptr(&mut self) -> *mut libc::posix_spawn_file_actions_t {
            self.0.as_mut_ptr()
        }

        fn dup2(&mut self, fd: RawFd, target: RawFd) -> io::Result<()> {
            // SAFETY: 初期化済みの file actions に項目を加えるだけ。
            check(unsafe { libc::posix_spawn_file_actions_adddup2(self.as_mut_ptr(), fd, target) })
        }

        fn close(&mut self, fd: RawFd) -> io::Result<()> {
            // SAFETY: 同上。
            check(unsafe { libc::posix_spawn_file_actions_addclose(self.as_mut_ptr(), fd) })
        }
    }

    impl Drop for FileActions {
        fn drop(&mut self) {
            // SAFETY: `new` で初期化したものを 1 回だけ破棄する。
            unsafe { libc::posix_spawn_file_actions_destroy(self.as_mut_ptr()) };
        }
    }

    /// `posix_spawnattr_t`。シグナルマスクを空にし、SIGPIPE を既定の動作に戻す (std と同じ)。
    struct Attr(Box<MaybeUninit<libc::posix_spawnattr_t>>);

    impl Attr {
        fn new() -> io::Result<Attr> {
            let mut a = Box::new(MaybeUninit::uninit());
            // SAFETY: 初期化していない領域を初期化する。
            check(unsafe { libc::posix_spawnattr_init(a.as_mut_ptr()) })?;
            let mut attr = Attr(a);
            let p = attr.0.as_mut_ptr();
            let mut set = MaybeUninit::<libc::sigset_t>::uninit();
            // SAFETY: `set` を sigemptyset で初期化してから使う。`p` は初期化済みの attr。
            unsafe {
                libc::sigemptyset(set.as_mut_ptr());
                check(libc::posix_spawnattr_setsigmask(p, set.as_ptr()))?;
                libc::sigaddset(set.as_mut_ptr(), libc::SIGPIPE);
                check(libc::posix_spawnattr_setsigdefault(p, set.as_ptr()))?;
                let flags = libc::POSIX_SPAWN_SETSIGMASK | libc::POSIX_SPAWN_SETSIGDEF;
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "posix_spawnattr_setflags は short を取り、印の値は小さい"
                )]
                check(libc::posix_spawnattr_setflags(p, flags as libc::c_short))?;
            }
            Ok(attr)
        }

        fn as_ptr(&self) -> *const libc::posix_spawnattr_t {
            self.0.as_ptr()
        }
    }

    impl Drop for Attr {
        fn drop(&mut self) {
            // SAFETY: `new` で初期化したものを 1 回だけ破棄する。
            unsafe { libc::posix_spawnattr_destroy(self.0.as_mut_ptr()) };
        }
    }

    /// 子の環境。追加が無ければ `None` (`environ` をそのまま渡す)。
    fn env_block(cmd: &Command) -> io::Result<Option<Vec<CString>>> {
        if cmd.envs.is_empty() {
            return Ok(None);
        }
        let mut entries: Vec<Vec<u8>> = Vec::new();
        // SAFETY: 呼び出しの間に他のスレッドが環境を変更しないことは、`Command::spawn` の約束による。
        unsafe { crate::environ::for_each_entry(|e| entries.push(e.to_vec())) };
        for (k, v) in &cmd.envs {
            let k = k.as_bytes();
            if k.is_empty() || k.contains(&b'=') {
                return Err(io::Error::from_raw_os_error(libc::EINVAL));
            }
            let mut kv = k.to_vec();
            kv.push(b'=');
            kv.extend_from_slice(v.as_bytes());
            let same = entries
                .iter()
                .position(|e| e.strip_prefix(k).is_some_and(|r| r.first() == Some(&b'=')));
            match same {
                Some(i) => entries[i] = kv,
                None => entries.push(kv),
            }
        }
        entries
            .into_iter()
            .map(|e| cstring(&e))
            .collect::<io::Result<_>>()
            .map(Some)
    }

    /// `execvp` が試す候補のパス (glibc の `__execvpe` と同じ)。
    ///
    /// `/` を含めばそのまま。そうでなければ PATH の各要素に `/` と `prog` を付ける (PATH が無ければ
    /// glibc の既定の `/bin:/usr/bin`)。空の要素では `prog` をそのまま使う (`./` は付けない。シバンの
    /// 無いスクリプトの `$0` が GNU と同じになる)。PATH が `PATH_MAX` を超える場合、glibc の確保した
    /// 領域に入らない長さの要素は試さずに飛ばす。
    fn candidates(prog: &[u8]) -> Vec<Vec<u8>> {
        if prog.contains(&b'/') {
            return vec![prog.to_vec()];
        }
        let path = std::env::var_os("PATH").unwrap_or_else(|| "/bin:/usr/bin".into());
        let path = path.as_bytes();
        // glibc の `path_len` (`strnlen (path, PATH_MAX - 1) + 1`)
        let path_max = usize::try_from(libc::PATH_MAX).unwrap_or(usize::MAX);
        let path_len = path.len().min(path_max.saturating_sub(1)) + 1;
        path.split(|&b| b == b':')
            .filter(|dir| dir.len() < path_len)
            .map(|dir| {
                let mut cand = dir.to_vec();
                if !dir.is_empty() {
                    cand.push(b'/');
                }
                cand.extend_from_slice(prog);
                cand
            })
            .collect()
    }

    /// `posix_spawn` (`search` なら `posix_spawnp`) を呼ぶ。
    ///
    /// # Safety
    ///
    /// `argv`・`envp` は NUL 終端の文字列へのポインタの、ヌルポインタで終わる配列で、呼び出しの間
    /// 有効なこと。
    unsafe fn raw_spawn(
        path: &CString,
        argv: &[*const c_char],
        envp: *const *const c_char,
        search: bool,
        actions: &mut FileActions,
        attr: &Attr,
    ) -> io::Result<libc::pid_t> {
        let mut pid = 0;
        let argv = argv.as_ptr().cast::<*mut c_char>();
        let envp = envp.cast::<*mut c_char>();
        // SAFETY: 呼び出し側の約束と、初期化済みの actions・attr による。
        let r = unsafe {
            if search {
                libc::posix_spawnp(
                    &mut pid,
                    path.as_ptr(),
                    actions.as_mut_ptr(),
                    attr.as_ptr(),
                    argv,
                    envp,
                )
            } else {
                libc::posix_spawn(
                    &mut pid,
                    path.as_ptr(),
                    actions.as_mut_ptr(),
                    attr.as_ptr(),
                    argv,
                    envp,
                )
            }
        };
        check(r).map(|()| pid)
    }

    pub(super) fn spawn(cmd: &Command) -> io::Result<Child> {
        let prog = cstring(cmd.program.as_bytes())?;
        let mut args = Vec::with_capacity(cmd.args.len() + 1);
        args.push(match &cmd.arg0 {
            Some(a) => cstring(a.as_bytes())?,
            None => prog.clone(),
        });
        for a in &cmd.args {
            args.push(cstring(a.as_bytes())?);
        }
        let argv = pointers(&args);
        let env = env_block(cmd)?;
        let envp_vec = env.as_deref().map(pointers);
        let envp = match &envp_vec {
            Some(v) => v.as_ptr(),
            None => crate::environ::current(),
        };

        let (in_child, in_parent) = prepare(&cmd.stdin, true)?;
        let (out_child, out_parent) = prepare(&cmd.stdout, false)?;
        let mut actions = FileActions::new()?;
        let mut close_mask = cmd.close_mask;
        if let Some(s) = &in_child {
            actions.dup2(s.fd, 0)?;
            close_mask &= !1;
        }
        if let Some(s) = &out_child {
            actions.dup2(s.fd, 1)?;
            close_mask &= !2;
        }
        for fd in 0..=2 {
            if close_mask & (1 << fd) != 0 {
                actions.close(fd)?;
            }
        }
        let attr = Attr::new()?;

        // SAFETY: argv・envp はヌルポインタで終わる配列で、`args`・`env` (または libc の environ) が
        // 呼び出しの間保持する。
        let mut r = unsafe { raw_spawn(&prog, &argv, envp, cmd.search_path, &mut actions, &attr) };
        if cmd.search_path && matches!(&r, Err(e) if e.raw_os_error() == Some(libc::ENOEXEC)) {
            // シバンの無い実行ファイル: glibc の `__execvpe` と同じく候補を順に試し、ENOEXEC になった
            // ものを `/bin/sh PATH ARGS...` で実行し直す。候補 (または /bin/sh) のエラーが EACCES・
            // ENOENT などなら次の候補へ進み、それ以外ならそこで止める。最後まで見つからなければ、
            // EACCES があればそれを、無ければ最後のエラーを返す
            let mut got_eacces = false;
            let mut last = None;
            let mut done = false;
            for cand in candidates(cmd.program.as_bytes()) {
                let Ok(path) = CString::new(cand) else {
                    continue;
                };
                // SAFETY: 同上。
                let mut res = unsafe { raw_spawn(&path, &argv, envp, false, &mut actions, &attr) };
                if matches!(&res, Err(e) if e.raw_os_error() == Some(libc::ENOEXEC)) {
                    let sh = cstring(b"/bin/sh")?;
                    let mut argv2 = vec![sh.as_ptr(), path.as_ptr()];
                    argv2.extend_from_slice(&argv[1..]);
                    // SAFETY: 同上 (argv2 は argv の終わりのヌルポインタを含む)。
                    res = unsafe { raw_spawn(&sh, &argv2, envp, false, &mut actions, &attr) };
                }
                let e = match res {
                    Ok(pid) => {
                        r = Ok(pid);
                        done = true;
                        break;
                    }
                    Err(e) => e,
                };
                match e.raw_os_error() {
                    Some(libc::EACCES) => got_eacces = true,
                    Some(
                        libc::ENOENT
                        | libc::ESTALE
                        | libc::ENOTDIR
                        | libc::ENODEV
                        | libc::ETIMEDOUT,
                    ) => {}
                    _ => {
                        r = Err(e);
                        done = true;
                        break;
                    }
                }
                last = Some(e);
            }
            if !done {
                if got_eacces {
                    r = Err(io::Error::from_raw_os_error(libc::EACCES));
                } else if let Some(e) = last {
                    r = Err(e);
                }
            }
        }
        let pid = r?;
        drop((in_child, out_child));
        Ok(Child {
            stdin: in_parent.map(|fd| ChildStdin(File::from(fd))),
            stdout: out_parent.map(|fd| ChildStdout(File::from(fd))),
            pid,
            status: None,
        })
    }
}

#[cfg(not(unix))]
mod other {
    use std::io;

    use super::{Child, ChildStdin, ChildStdout, Command, Stdio};

    fn convert(s: &Stdio) -> io::Result<std::process::Stdio> {
        Ok(match s {
            Stdio::Inherit => std::process::Stdio::inherit(),
            Stdio::Piped => std::process::Stdio::piped(),
            Stdio::File(f) => std::process::Stdio::from(f.try_clone()?),
        })
    }

    pub(super) fn spawn(cmd: &Command) -> io::Result<Child> {
        let mut inner = std::process::Command::new(&cmd.program)
            .args(&cmd.args)
            .envs(cmd.envs.iter().map(|(k, v)| (k, v)))
            .stdin(convert(&cmd.stdin)?)
            .stdout(convert(&cmd.stdout)?)
            .spawn()?;
        Ok(Child {
            stdin: inner.stdin.take().map(ChildStdin),
            stdout: inner.stdout.take().map(ChildStdout),
            inner,
        })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh(script: &str) -> Command {
        let mut c = Command::new("sh");
        c.arg("-c").arg(script);
        c
    }

    #[test]
    fn exit_codes_and_signals() {
        use std::os::unix::process::ExitStatusExt;
        assert!(sh("exit 0").status().unwrap().success());
        assert_eq!(sh("exit 3").status().unwrap().code(), Some(3));
        let s = sh("kill -TERM $$").status().unwrap();
        assert_eq!(s.signal(), Some(libc::SIGTERM));
    }

    #[test]
    fn spawn_errors() {
        let missing = format!("fsh-common-no-such-command-{}", std::process::id());
        let e = Command::new(&missing).spawn().err().unwrap();
        assert_eq!(e.raw_os_error(), Some(libc::ENOENT));
        // ディレクトリは実行できない
        let e = Command::new("/").spawn().err().unwrap();
        assert_eq!(e.raw_os_error(), Some(libc::EACCES));
        // PATH を探さなければ `sh` は作業ディレクトリのファイル (無い)
        let e = Command::new("sh")
            .search_path(false)
            .arg("-c")
            .arg("exit 0")
            .spawn()
            .err()
            .unwrap();
        assert_eq!(e.raw_os_error(), Some(libc::ENOENT));
        // NUL を含む引数
        let e = Command::new("sh").arg("a\0b").spawn().err().unwrap();
        assert_eq!(e.raw_os_error(), Some(libc::EINVAL));
    }

    #[test]
    fn pipes_env_and_arg0() {
        let mut child = sh("printf '%s|%s|' \"$0\" \"$FSH_PROCESS_TEST\"; cat")
            .arg0("custom")
            .env("FSH_PROCESS_TEST", "v=1")
            .stdin(Stdio::Piped)
            .stdout(Stdio::Piped)
            .spawn()
            .unwrap();
        child.stdin.as_mut().unwrap().write_all(b"hello").unwrap();
        // wait は標準入力を先に閉じるが、ここでは出力を読み切るために明示的に閉じる
        drop(child.stdin.take());
        let mut out = Vec::new();
        child.stdout.take().unwrap().read_to_end(&mut out).unwrap();
        assert!(child.wait().unwrap().success());
        // `sh -c` の `$0` は argv[0] ではなく、`-c` の後の最初の引数 (無ければシェルの argv[0])
        assert_eq!(out, b"custom|v=1|hello");
        // 2 回目の wait は最初の結果を返す
        assert!(child.wait().unwrap().success());
    }

    #[test]
    fn stdout_to_file() {
        let path = std::env::temp_dir().join(format!("fsh-process-{}", std::process::id()));
        let f = File::create(&path).unwrap();
        assert!(sh("echo out").stdout(f).status().unwrap().success());
        assert_eq!(std::fs::read(&path).unwrap(), b"out\n");
        std::fs::remove_file(&path).unwrap();
    }

    /// 子では SIGPIPE が既定の動作で、シグナルマスクが空 (テストのプロセスは SIGPIPE を無視している)。
    ///
    /// シェルの状態を外から (`/proc/$$`) 読むと、dash が `vfork` の間だけシグナルをすべてブロックして
    /// いるのが見えることがあるので、`exec` で状態を受け継いだ grep が自分自身を読む。
    #[cfg(target_os = "linux")]
    #[test]
    fn child_signal_state() {
        let mut child = sh("exec grep -E '^Sig(Ign|Blk)' /proc/self/status")
            .stdout(Stdio::Piped)
            .spawn()
            .unwrap();
        let mut out = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut out)
            .unwrap();
        assert!(child.wait().unwrap().success());
        let mask = |name: &str| {
            let line = out.lines().find(|l| l.starts_with(name)).unwrap();
            u64::from_str_radix(line.split_whitespace().nth(1).unwrap(), 16).unwrap()
        };
        assert_eq!(mask("SigIgn:") & (1 << (libc::SIGPIPE - 1)), 0, "{out}");
        assert_eq!(mask("SigBlk:"), 0, "{out}");
    }
}
