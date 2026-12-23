//! シグナルの名前と番号の対応と、シグナルの処理方法・マスクを扱う薄いラッパー。
//!
//! - 名前と番号の対応: gnulib の `sig2str`・`str2sig` と coreutils の `operand2sig`
//!   ([`sig2str`]・[`str2sig`]・[`operand2sig`])。名前の表は gnulib の `numname_table` と同じ並び
//!   (同じ番号に複数の名前があれば先の名前を使う)。番号はターゲットごとに固定 (Linux は x86・ARM で
//!   共通の番号。Unix では単体テストで libc の定数と一致することを確かめている)。Windows は MSVC の
//!   `signal.h` の番号。
//! - SIGPIPE・SIGINT の無視 ([`ignore_sigpipe`]・[`ignore_interrupts`])。
//! - Unix の `sigaction`・`pthread_sigmask` のラッパー ([`is_ignored`]・[`set_disposition`]・[`SigMask`]・
//!   [`catch`]・[`reraise_default`])。シグナルを受けたときに後始末をして終了するコマンド (csplit 等) と、
//!   シグナルの処理を変えてコマンドを実行する env が使う。
//!
//! シグナル番号は C と同じく `i32` (`c_int`) で扱う。

/// gnulib の `SIGNUM_BOUND` (シグナル番号の上限)。
#[cfg(target_os = "linux")]
pub const SIGNUM_BOUND: i32 = 64;
/// gnulib の `SIGNUM_BOUND` (シグナル番号の上限)。
#[cfg(target_vendor = "apple")]
pub const SIGNUM_BOUND: i32 = 31;
/// gnulib の `SIGNUM_BOUND` (シグナル番号の上限)。
#[cfg(windows)]
pub const SIGNUM_BOUND: i32 = 22;
/// gnulib の `SIGNUM_BOUND` (シグナル番号の上限)。
#[cfg(not(any(target_os = "linux", target_vendor = "apple", windows)))]
pub const SIGNUM_BOUND: i32 = 31;

/// (番号, 名前)。先に書いた名前を優先する。最後の `EXIT` (0) は bash 等の名残。
#[cfg(target_os = "linux")]
const NUMNAME: &[(i32, &str)] = &[
    (1, "HUP"),
    (2, "INT"),
    (3, "QUIT"),
    (4, "ILL"),
    (5, "TRAP"),
    (6, "ABRT"),
    (8, "FPE"),
    (9, "KILL"),
    (11, "SEGV"),
    (7, "BUS"),
    (13, "PIPE"),
    (14, "ALRM"),
    (15, "TERM"),
    (10, "USR1"),
    (12, "USR2"),
    (17, "CHLD"),
    (23, "URG"),
    (19, "STOP"),
    (20, "TSTP"),
    (18, "CONT"),
    (21, "TTIN"),
    (22, "TTOU"),
    (31, "SYS"),
    (29, "POLL"),
    (26, "VTALRM"),
    (27, "PROF"),
    (24, "XCPU"),
    (25, "XFSZ"),
    (6, "IOT"),
    (17, "CLD"),
    (30, "PWR"),
    (28, "WINCH"),
    (29, "IO"),
    (16, "STKFLT"),
    (0, "EXIT"),
];

/// (番号, 名前)。BSD 系 (macOS 等) の番号。
#[cfg(not(any(target_os = "linux", windows)))]
const NUMNAME: &[(i32, &str)] = &[
    (1, "HUP"),
    (2, "INT"),
    (3, "QUIT"),
    (4, "ILL"),
    (5, "TRAP"),
    (6, "ABRT"),
    (8, "FPE"),
    (9, "KILL"),
    (11, "SEGV"),
    (10, "BUS"),
    (13, "PIPE"),
    (14, "ALRM"),
    (15, "TERM"),
    (30, "USR1"),
    (31, "USR2"),
    (20, "CHLD"),
    (16, "URG"),
    (17, "STOP"),
    (18, "TSTP"),
    (19, "CONT"),
    (21, "TTIN"),
    (22, "TTOU"),
    (12, "SYS"),
    (26, "VTALRM"),
    (27, "PROF"),
    (24, "XCPU"),
    (25, "XFSZ"),
    (6, "IOT"),
    (7, "EMT"),
    (28, "WINCH"),
    (29, "INFO"),
    (23, "IO"),
    (0, "EXIT"),
];

/// (番号, 名前)。MSVC の `signal.h` の番号。
#[cfg(windows)]
const NUMNAME: &[(i32, &str)] = &[
    (2, "INT"),
    (4, "ILL"),
    (22, "ABRT"),
    (8, "FPE"),
    (11, "SEGV"),
    (15, "TERM"),
    (21, "BREAK"),
    (0, "EXIT"),
];

/// リアルタイムシグナルの範囲 (`SIGRTMIN`・`SIGRTMAX`)。無ければ `None`。
#[cfg(target_os = "linux")]
fn rt_range() -> Option<(i32, i32)> {
    Some((libc::SIGRTMIN(), libc::SIGRTMAX()))
}

#[cfg(not(target_os = "linux"))]
fn rt_range() -> Option<(i32, i32)> {
    None
}

/// 番号をシグナル名 (`SIG` を除く) にする (gnulib の `sig2str`)。名前が無ければ `None`。
///
/// 0 は `EXIT` になる。リアルタイムシグナルは `RTMIN`・`RTMIN+1`・…・`RTMAX-1`・`RTMAX`
/// (範囲の前半は `RTMIN` から、後半は `RTMAX` から数える)。
pub fn sig2str(signum: i32) -> Option<String> {
    if let Some(&(_, name)) = NUMNAME.iter().find(|&&(n, _)| n == signum) {
        return Some(name.to_owned());
    }
    let (min, max) = rt_range()?;
    if !(min <= signum && signum <= max) {
        return None;
    }
    let (name, base) = if signum <= min + (max - min) / 2 {
        ("RTMIN", min)
    } else {
        ("RTMAX", max)
    };
    // `RTMIN+3`・`RTMAX-2` (`%+d`)
    Some(if signum == base {
        name.to_owned()
    } else {
        format!("{name}{:+}", signum - base)
    })
}

/// [`sig2str`] の名前か、名前が無ければ番号の文字列 (GNU の `sig2str` が失敗したときに
/// `"%d"` で表示する箇所と同じ)。
pub fn sig2str_or_number(signum: i32) -> String {
    sig2str(signum).unwrap_or_else(|| signum.to_string())
}

/// シグナル名 (大文字、`SIG` を除く) か番号を番号にする (gnulib の `str2sig`)。
///
/// 番号は `0..=`[`SIGNUM_BOUND`] (0 は `EXIT`) を受け付ける。名前は大文字・小文字を区別し、
/// `SIG` を付けない。`RTMIN+N`・`RTMAX-N` も受け付ける。
pub fn str2sig(name: &[u8]) -> Option<i32> {
    if name.first().is_some_and(u8::is_ascii_digit) {
        let n = crate::xstrtol::strtol_whole(name)?;
        return i32::try_from(n)
            .ok()
            .filter(|&n| (0..=SIGNUM_BOUND).contains(&n));
    }
    if let Some(&(n, _)) = NUMNAME.iter().find(|&&(_, s)| s.as_bytes() == name) {
        return Some(n);
    }
    let (min, max) = rt_range()?;
    let (min, max) = (i64::from(min), i64::from(max));
    // `RTMIN+N` (0 <= N <= max - min) と `RTMAX-N` (min - max <= -N <= 0)。後ろが空なら 0
    let offset =
        |rest: &[u8]| crate::xstrtol::strtol_whole(rest).or_else(|| rest.is_empty().then_some(0));
    let signum = if let Some(rest) = name.strip_prefix(b"RTMIN") {
        let n = offset(rest)?;
        (min > 0 && 0 <= n && n <= max - min).then_some(min + n)
    } else if let Some(rest) = name.strip_prefix(b"RTMAX") {
        let n = offset(rest)?;
        (max > 0 && min - max <= n && n <= 0).then_some(max + n)
    } else {
        None
    };
    i32::try_from(signum?).ok()
}

/// コマンドの引数の SIG を番号にする (coreutils の `operand2sig`。env・kill・timeout の
/// `--signal=SIG` などの形)。
///
/// 名前は大文字・小文字を区別せず、`SIG` を付けてもよい。番号は (シェルの `$?` の値を
/// 想定して) 0x7F (255 以上なら 0xFF) で切り詰める (`130` は 2、`128` は 0)。coreutils と同じく
/// `EXIT` (0) も受け付けて `Some(0)` を返す (env のように 0 を拒否するかは呼び出し側が決める)。
/// 不正な値は `None` (呼び出し側が `'X': invalid signal` のエラーにする)。
pub fn operand2sig(operand: &[u8]) -> Option<i32> {
    let signum = if operand.first().is_some_and(u8::is_ascii_digit) {
        // ここでは先頭が数字なので空白・符号は来ない。int に収まらなければ不正
        let n = crate::xstrtol::strtol_whole(operand)?;
        let n = i32::try_from(n).ok()?;
        n & if n >= 0xFF { 0xFF } else { 0x7F }
    } else {
        let upper = operand.to_ascii_uppercase();
        str2sig(&upper).or_else(|| upper.strip_prefix(b"SIG").and_then(str2sig))?
    };
    (signum >= 0 && sig2str(signum).is_some()).then_some(signum)
}

/// SIGPIPE を無視する (Unix 以外では何もしない)。
///
/// コマンドはすべて `#![no_main]` で、Rust の標準の起動処理 (SIGPIPE を無視に変える) を経ない。
/// 出力先の読み手が終了したら EPIPE で静かに終了するために、書き込む前に呼ぶ。
/// システムコールは `signal` の 1 回だけ。
pub fn ignore_sigpipe() {
    #[cfg(unix)]
    // SAFETY: SIGPIPE の処理を SIG_IGN (無視) にするだけで、ハンドラは登録しない。
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
}

/// SIGINT を無視する (GNU の `signal (SIGINT, SIG_IGN)`)。Windows では Ctrl+C を無視する
/// (この設定は後で起動する子プロセスに引き継がれる)。
pub fn ignore_interrupts() {
    #[cfg(unix)]
    // SAFETY: SIGINT の処理を SIG_IGN (無視) にするだけで、ハンドラは登録しない。
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_IGN);
    }
    #[cfg(windows)]
    // SAFETY: ハンドラに NULL を渡すと、呼び出したプロセスが Ctrl+C を無視するようになる。
    unsafe {
        windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 1);
    }
}

#[cfg(unix)]
pub use self::unix::*;

#[cfg(unix)]
mod unix {
    use std::ffi::c_int;
    use std::io;

    /// シグナルの処理方法 (ハンドラーを登録しないもの)。
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Disposition {
        /// 既定の動作 (`SIG_DFL`)。
        Default,
        /// 無視する (`SIG_IGN`)。
        Ignore,
    }

    /// [`set_disposition`] の失敗。GNU は取得と設定の失敗を別のメッセージにする。
    #[derive(Debug)]
    pub enum DispositionError {
        /// 現在の処理方法を取得できなかった (`sigaction (sig, NULL, &act)`)。
        Get(io::Error),
        /// 処理方法を設定できなかった (SIGKILL・SIGSTOP 等)。
        Set(io::Error),
    }

    impl std::fmt::Display for DispositionError {
        /// GNU env のメッセージの形 (`failed to get signal action` など。シグナル番号と原因は
        /// 含めない。原因は [`std::error::Error::source`] で得る)。
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(match self {
                DispositionError::Get(_) => "failed to get signal action",
                DispositionError::Set(_) => "failed to set signal action",
            })
        }
    }

    impl std::error::Error for DispositionError {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            match self {
                DispositionError::Get(e) | DispositionError::Set(e) => Some(e),
            }
        }
    }

    /// 現在の処理方法を取得する。
    fn get_action(sig: c_int) -> io::Result<libc::sigaction> {
        // SAFETY: sigaction は全ビットが 0 でも有効な C の構造体 (sigaction が上書きする)。
        let mut act: libc::sigaction = unsafe { std::mem::zeroed() };
        // SAFETY: 現在の処理を有効な構造体 `act` に読むだけ。
        if unsafe { libc::sigaction(sig, std::ptr::null(), &mut act) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(act)
    }

    /// シグナル `sig` が無視 (`SIG_IGN`) されているか。
    ///
    /// # Errors
    ///
    /// `sigaction` が失敗した場合 (`sig` が不正な番号など。macOS では SIGKILL・SIGSTOP の取得も
    /// EINVAL で失敗する)。
    pub fn is_ignored(sig: c_int) -> io::Result<bool> {
        Ok(get_action(sig)?.sa_sigaction == libc::SIG_IGN)
    }

    /// シグナル `sig` の処理方法を `SIG_DFL` か `SIG_IGN` にする (GNU env の `reset_signal_handlers`
    /// と同じく、現在の `sigaction` を取得してハンドラーだけを変え、マスク・フラグはそのまま)。
    ///
    /// # Errors
    ///
    /// 取得か設定に失敗した場合 ([`DispositionError`])。SIGKILL・SIGSTOP は、Linux では設定が
    /// ([`DispositionError::Set`])、macOS では取得が ([`DispositionError::Get`]) 失敗する。
    pub fn set_disposition(sig: c_int, disposition: Disposition) -> Result<(), DispositionError> {
        let mut act = get_action(sig).map_err(DispositionError::Get)?;
        act.sa_sigaction = match disposition {
            Disposition::Default => libc::SIG_DFL,
            Disposition::Ignore => libc::SIG_IGN,
        };
        // SAFETY: SIG_DFL か SIG_IGN にするだけで、ハンドラは登録しない。`act` は有効な構造体。
        if unsafe { libc::sigaction(sig, &act, std::ptr::null_mut()) } != 0 {
            return Err(DispositionError::Set(io::Error::last_os_error()));
        }
        Ok(())
    }

    /// シグナルの集合 (`sigset_t`)。
    ///
    /// マスクを読み書きするメソッド ([`SigMask::current`]・[`SigMask::set_current`]・
    /// [`SigMask::block_while`]) は `pthread_sigmask` を使い、**呼び出したスレッドの**マスクだけを
    /// 読み書きする (他のスレッドのマスクは変わらない。単一スレッドのプロセスでは `sigprocmask` と同じ)。
    #[derive(Clone, Copy)]
    pub struct SigMask(libc::sigset_t);

    impl std::fmt::Debug for SigMask {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            let members: Vec<c_int> = (1..=super::SIGNUM_BOUND)
                .filter(|&s| self.contains(s))
                .collect();
            f.debug_tuple("SigMask").field(&members).finish()
        }
    }

    impl SigMask {
        /// 空の集合 (`sigemptyset`)。
        pub fn empty() -> SigMask {
            // SAFETY: sigset_t は全ビットが 0 でも有効な C の値で、sigemptyset で初期化する。
            let mut set: libc::sigset_t = unsafe { std::mem::zeroed() };
            // SAFETY: 有効な sigset_t へのポインタを渡す。
            unsafe { libc::sigemptyset(&mut set) };
            SigMask(set)
        }

        /// 呼び出したスレッドの現在のシグナルマスク (`pthread_sigmask (SIG_BLOCK, NULL, &set)`)。
        ///
        /// # Errors
        ///
        /// `pthread_sigmask` が失敗した場合。
        pub fn current() -> io::Result<SigMask> {
            let mut set = SigMask::empty();
            // SAFETY: 現在のマスクを有効な sigset_t に読むだけ。
            let r = unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, std::ptr::null(), &mut set.0) };
            // pthread_sigmask は errno を設定せず、エラー番号を返す
            if r != 0 {
                return Err(io::Error::from_raw_os_error(r));
            }
            Ok(set)
        }

        /// `sig` を加える (`sigaddset`)。不正な番号 (glibc が内部で使う 32・33 を含む) は無視する。
        pub fn add(&mut self, sig: c_int) {
            // SAFETY: 初期化済みの sigset_t へのポインタを渡す。失敗しても集合は変わらない。
            unsafe { libc::sigaddset(&mut self.0, sig) };
        }

        /// `sig` を除く (`sigdelset`)。不正な番号は無視する。
        pub fn remove(&mut self, sig: c_int) {
            // SAFETY: 初期化済みの sigset_t へのポインタを渡す。失敗しても集合は変わらない。
            unsafe { libc::sigdelset(&mut self.0, sig) };
        }

        /// `sig` を含むか (`sigismember`)。
        pub fn contains(&self, sig: c_int) -> bool {
            // SAFETY: 初期化済みの sigset_t へのポインタを渡す。
            unsafe { libc::sigismember(&self.0, sig) == 1 }
        }

        /// 呼び出したスレッドのシグナルマスクをこの集合にする (`SIG_SETMASK`)。
        ///
        /// # Errors
        ///
        /// `pthread_sigmask` が失敗した場合。
        pub fn set_current(&self) -> io::Result<()> {
            // SAFETY: 初期化済みの sigset_t をマスクに設定する。
            let r =
                unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, &self.0, std::ptr::null_mut()) };
            if r != 0 {
                return Err(io::Error::from_raw_os_error(r));
            }
            Ok(())
        }

        /// この集合のシグナルを止めて `f` を実行し、元のマスクに戻す。
        ///
        /// 後始末をするシグナルハンドラー ([`catch`]) が読むデータを更新する区間に使う。
        /// 止めるのは呼び出したスレッドだけ。`pthread_sigmask` の失敗は無視する (GNU と同じ。
        /// 引数が正しければ失敗しない)。
        pub fn block_while<R>(&self, f: impl FnOnce() -> R) -> R {
            let mut old = SigMask::empty();
            // SAFETY: 初期化済みの sigset_t と、書き込み先の有効な sigset_t へのポインタを渡す。
            unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &self.0, &mut old.0) };
            let r = f();
            // SAFETY: 直前の pthread_sigmask で得た `old` を設定し、元のマスクに戻す。
            unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, &old.0, std::ptr::null_mut()) };
            r
        }
    }

    /// 受けたら後始末をして終了するシグナル (GNU の csplit・sort の `sig[]`) のうち、SIGPIPE を
    /// 除くもの。fast-shell は SIGPIPE を無視して EPIPE で静かに終了するため、SIGPIPE は含めない。
    pub const TERMINATING_SIGNALS: &[c_int] = &[
        libc::SIGALRM,
        libc::SIGHUP,
        libc::SIGINT,
        libc::SIGQUIT,
        libc::SIGTERM,
        #[cfg(any(target_os = "linux", target_os = "android"))]
        libc::SIGPOLL,
        libc::SIGPROF,
        libc::SIGVTALRM,
        libc::SIGXCPU,
        libc::SIGXFSZ,
    ];

    /// `signals` のうち無視されていないものに `handler` を設定し、設定したシグナルの集合を返す
    /// (GNU の csplit・sort の起動時の処理)。
    ///
    /// ハンドラーの実行中は、設定したシグナルすべてを止める (`sa_mask`)。`sa_flags` は 0 (ハンドラーは
    /// 1 回で外れず、中断されたシステムコールは `EINTR` になる)。返した集合を
    /// [`SigMask::block_while`] に渡すと、ハンドラーが読むデータを安全に更新できる。
    /// `sigaction` の失敗は無視する (GNU と同じ)。
    ///
    /// # Safety
    ///
    /// - `handler` は async-signal-safe な処理だけを行うこと (メモリの確保・ロック・`std::io` を
    ///   使わない)。
    /// - ハンドラーが読むデータは、次のどちらかであること。
    ///   - どのスレッドからいつ読まれても有効である (atomic で公開し、公開した後は解放も atomic 以外の
    ///     変更もしない等。sort の一時ファイルの記録)。この場合、次の項目は要らない。
    ///   - 返した集合を止めた区間 ([`SigMask::block_while`]) でだけ更新する。
    /// - シグナルのマスクはスレッドごとで、シグナルはそれを止めていない任意のスレッドに届く。
    ///   止めた区間で更新する場合は、そのスレッドの他に、返した集合のシグナルを受け得るスレッドが無いこと
    ///   (単一スレッドのプロセスであるか、他のすべてのスレッドが返した集合を常に止めていること)。
    ///   そうでなければ、ハンドラーが別のスレッドで動き、更新途中のデータを読みうる。
    pub unsafe fn catch(signals: &[c_int], handler: extern "C" fn(c_int)) -> SigMask {
        let mut caught = SigMask::empty();
        for &sig in signals {
            if is_ignored(sig).is_ok_and(|ignored| !ignored) {
                caught.add(sig);
            }
        }
        // SAFETY: sigaction は全ビットが 0 でも有効な C の構造体。
        let mut act: libc::sigaction = unsafe { std::mem::zeroed() };
        act.sa_sigaction = handler as *const () as libc::sighandler_t;
        act.sa_mask = caught.0;
        act.sa_flags = 0;
        for &sig in signals {
            if caught.contains(sig) {
                // SAFETY: 有効な構造体を渡す。`handler` が async-signal-safe であることは
                // 呼び出し側の約束による。
                unsafe { libc::sigaction(sig, &act, std::ptr::null_mut()) };
            }
        }
        caught
    }

    /// シグナル `sig` の処理を既定に戻して送り直す (シグナルハンドラーの最後に呼び、そのシグナルの
    /// 既定の動作で終了する)。async-signal-safe (`signal`・`raise` だけを呼ぶ)。
    ///
    /// ハンドラーの中ではそのシグナルが止められているため、ハンドラーから戻った時点で届く。
    pub fn reraise_default(sig: c_int) {
        // SAFETY: 処理を SIG_DFL に戻してシグナルを送るだけ。どちらも async-signal-safe。
        unsafe {
            libc::signal(sig, libc::SIG_DFL);
            libc::raise(sig);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_numbers() {
        assert_eq!(
            operand2sig(b"PIPE"),
            operand2sig(b"13").filter(|_| cfg!(unix))
        );
        assert_eq!(operand2sig(b"sigInt"), Some(2));
        assert_eq!(operand2sig(b"INT"), Some(2));
        // coreutils の operand2sig と同じく 0 (EXIT) を受け付ける
        assert_eq!(operand2sig(b"0"), Some(0));
        assert_eq!(operand2sig(b"EXIT"), Some(0));
        assert_eq!(operand2sig(b"sigexit"), Some(0));
        assert_eq!(operand2sig(b"128"), Some(0));
        assert_eq!(operand2sig(b"256"), Some(0));
        assert_eq!(operand2sig(b"FOO"), None);
        assert_eq!(operand2sig(b""), None);
        assert_eq!(operand2sig(b"2x"), None);
        assert_eq!(operand2sig(b" 2"), None);
        assert_eq!(operand2sig(b"99999999999999999999"), None);
        // シェルの $? を想定した切り詰め (130 → 2、258 → 2)
        assert_eq!(operand2sig(b"130"), Some(2));
        assert_eq!(operand2sig(b"258"), Some(2));
        assert_eq!(sig2str(2).as_deref(), Some("INT"));
        assert_eq!(sig2str(0).as_deref(), Some("EXIT"));
        assert_eq!(sig2str(-1), None);
        assert_eq!(sig2str_or_number(2), "INT");
        assert_eq!(sig2str_or_number(200), "200");
        // str2sig は大文字・`SIG` 無しの名前と 0..=SIGNUM_BOUND の番号だけ
        assert_eq!(str2sig(b"INT"), Some(2));
        assert_eq!(str2sig(b"int"), None);
        assert_eq!(str2sig(b"SIGINT"), None);
        assert_eq!(str2sig(b"0"), Some(0));
        assert_eq!(str2sig(b"EXIT"), Some(0));
        assert_eq!(
            str2sig(SIGNUM_BOUND.to_string().as_bytes()),
            Some(SIGNUM_BOUND)
        );
        assert_eq!(str2sig((SIGNUM_BOUND + 1).to_string().as_bytes()), None);
    }

    /// 名前の表の番号が libc の定数と一致する。
    #[cfg(unix)]
    #[test]
    fn table_matches_libc() {
        let mut expected = vec![
            ("HUP", libc::SIGHUP),
            ("INT", libc::SIGINT),
            ("QUIT", libc::SIGQUIT),
            ("ILL", libc::SIGILL),
            ("TRAP", libc::SIGTRAP),
            ("ABRT", libc::SIGABRT),
            ("IOT", libc::SIGABRT),
            ("FPE", libc::SIGFPE),
            ("KILL", libc::SIGKILL),
            ("SEGV", libc::SIGSEGV),
            ("BUS", libc::SIGBUS),
            ("PIPE", libc::SIGPIPE),
            ("ALRM", libc::SIGALRM),
            ("TERM", libc::SIGTERM),
            ("USR1", libc::SIGUSR1),
            ("USR2", libc::SIGUSR2),
            ("CHLD", libc::SIGCHLD),
            ("URG", libc::SIGURG),
            ("STOP", libc::SIGSTOP),
            ("TSTP", libc::SIGTSTP),
            ("CONT", libc::SIGCONT),
            ("TTIN", libc::SIGTTIN),
            ("TTOU", libc::SIGTTOU),
            ("SYS", libc::SIGSYS),
            ("VTALRM", libc::SIGVTALRM),
            ("PROF", libc::SIGPROF),
            ("XCPU", libc::SIGXCPU),
            ("XFSZ", libc::SIGXFSZ),
            ("WINCH", libc::SIGWINCH),
            ("IO", libc::SIGIO),
            ("EXIT", 0),
        ];
        #[cfg(target_os = "linux")]
        expected.extend([
            ("POLL", libc::SIGPOLL),
            ("CLD", libc::SIGCHLD),
            ("PWR", libc::SIGPWR),
            ("STKFLT", libc::SIGSTKFLT),
        ]);
        #[cfg(target_vendor = "apple")]
        expected.extend([("EMT", libc::SIGEMT), ("INFO", libc::SIGINFO)]);
        for &(name, num) in &expected {
            assert_eq!(str2sig(name.as_bytes()), Some(num), "{name}");
        }
        assert_eq!(NUMNAME.len(), expected.len());
        // 同じ番号の別名は先の名前を使う
        assert_eq!(sig2str(libc::SIGABRT).as_deref(), Some("ABRT"));
        assert_eq!(sig2str(libc::SIGCHLD).as_deref(), Some("CHLD"));
        assert_eq!(
            sig2str(libc::SIGIO).as_deref(),
            Some(if cfg!(target_os = "linux") {
                "POLL"
            } else {
                "IO"
            })
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_names() {
        assert_eq!(operand2sig(b"PIPE"), Some(13));
        assert_eq!(sig2str(6).as_deref(), Some("ABRT"));
        assert_eq!(sig2str(29).as_deref(), Some("POLL"));
        assert_eq!(operand2sig(b"iot"), Some(6));
        assert_eq!(operand2sig(b"SIGCLD"), Some(17));
        assert_eq!(sig2str(32), None);
        assert_eq!(operand2sig(b"32"), None);
        let (min, max) = rt_range().unwrap();
        assert_eq!(sig2str(min).as_deref(), Some("RTMIN"));
        assert_eq!(sig2str(min + 1).as_deref(), Some("RTMIN+1"));
        assert_eq!(sig2str(max).as_deref(), Some("RTMAX"));
        assert_eq!(sig2str(max - 1).as_deref(), Some("RTMAX-1"));
        assert_eq!(sig2str(max + 1), None);
        assert_eq!(sig2str_or_number(min + 1), "RTMIN+1");
        assert_eq!(operand2sig(b"rtmin+2"), Some(min + 2));
        assert_eq!(operand2sig(b"SIGRTMAX-1"), Some(max - 1));
        assert_eq!(operand2sig(b"RTMIN-1"), None);
        assert_eq!(operand2sig(b"RTMAX+1"), None);
        assert_eq!(operand2sig(b"RTMIN "), None);
        assert_eq!(operand2sig(b"RTMIN 1"), Some(min + 1));
        assert_eq!(str2sig(b"RTMIN"), Some(min));
        assert_eq!(str2sig(b"RTMAX"), Some(max));
    }

    #[cfg(windows)]
    #[test]
    fn windows_names() {
        assert_eq!(operand2sig(b"BREAK"), Some(21));
        assert_eq!(operand2sig(b"PIPE"), None);
        assert_eq!(sig2str(22).as_deref(), Some("ABRT"));
    }

    #[cfg(unix)]
    #[test]
    fn sigmask_operations() {
        let mut set = SigMask::empty();
        assert!(!set.contains(libc::SIGINT));
        set.add(libc::SIGINT);
        set.add(libc::SIGTERM);
        assert!(set.contains(libc::SIGINT) && set.contains(libc::SIGTERM));
        set.remove(libc::SIGINT);
        assert!(!set.contains(libc::SIGINT));
        assert_eq!(format!("{set:?}"), format!("SigMask([{}])", libc::SIGTERM));
        // 不正な番号は無視する
        set.add(-1);
        set.add(10_000);
        assert!(!set.contains(-1));

        // マスクの変更はこのテストのスレッドだけに効く
        let before = SigMask::current().unwrap();
        let mut block = SigMask::empty();
        block.add(libc::SIGUSR2);
        let inside = block.block_while(|| SigMask::current().unwrap());
        assert!(inside.contains(libc::SIGUSR2));
        let after = SigMask::current().unwrap();
        assert_eq!(
            after.contains(libc::SIGUSR2),
            before.contains(libc::SIGUSR2)
        );
    }

    #[cfg(unix)]
    #[test]
    fn dispositions() {
        // SIGKILL・SIGSTOP は変更できない。Linux は取得はできて設定が失敗し、macOS は取得
        // (`sigaction (sig, NULL, &old)`) も EINVAL で失敗する
        for sig in [libc::SIGKILL, libc::SIGSTOP] {
            let got = is_ignored(sig);
            assert_eq!(got.is_err(), cfg!(target_vendor = "apple"), "{sig}");
            match got {
                Ok(ignored) => {
                    assert!(!ignored);
                    assert!(matches!(
                        set_disposition(sig, Disposition::Ignore),
                        Err(DispositionError::Set(_))
                    ));
                }
                Err(_) => assert!(matches!(
                    set_disposition(sig, Disposition::Ignore),
                    Err(DispositionError::Get(_))
                )),
            }
        }
        assert!(matches!(
            set_disposition(-1, Disposition::Default),
            Err(DispositionError::Get(_))
        ));
        assert!(is_ignored(-1).is_err());
        let e = set_disposition(-1, Disposition::Default).unwrap_err();
        assert_eq!(e.to_string(), "failed to get signal action");
        let source = std::error::Error::source(&e).unwrap();
        assert_eq!(
            source
                .downcast_ref::<std::io::Error>()
                .and_then(std::io::Error::raw_os_error),
            Some(libc::EINVAL)
        );
        let e = DispositionError::Set(std::io::Error::from_raw_os_error(libc::EINVAL));
        assert_eq!(e.to_string(), "failed to set signal action");
        // テストの他のスレッドが使わないシグナルで確かめる
        set_disposition(libc::SIGURG, Disposition::Ignore).unwrap();
        assert!(is_ignored(libc::SIGURG).unwrap());
        set_disposition(libc::SIGURG, Disposition::Default).unwrap();
        assert!(!is_ignored(libc::SIGURG).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn terminating_signals_are_named() {
        for &sig in TERMINATING_SIGNALS {
            assert!(sig2str(sig).is_some(), "{sig}");
            assert_ne!(sig, libc::SIGPIPE);
        }
    }
}
