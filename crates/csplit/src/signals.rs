//! シグナルを受けたときに作った出力ファイルを消す (GNU の `interrupt_handler`)。
//!
//! GNU csplit は SIGHUP・SIGINT・SIGTERM 等 (無視されていないもの) を受けると、作ったファイルを
//! すべて消してから、そのシグナルの既定の動作で終了する。ファイルの作成・削除と、その記録の
//! 更新は、これらのシグナルを止めた区間 ([`Tracker::critical`]) で行う。
//!
//! SIGPIPE は扱わない (Rust の実行時が無視に設定しており、標準出力の EPIPE は他のコマンドと
//! 同じく静かに終了する)。Unix 以外では何もしない。

#[cfg(unix)]
mod imp {
    use std::ffi::{c_char, c_int, CString};
    use std::sync::atomic::{AtomicPtr, AtomicUsize, Ordering};

    /// シグナルハンドラーが消すファイル名 (NUL 終端) の配列と個数。
    static NAMES: AtomicPtr<*const c_char> = AtomicPtr::new(std::ptr::null_mut());
    static COUNT: AtomicUsize = AtomicUsize::new(0);

    /// GNU と同じ対象のシグナル (SIGPIPE を除く)。
    fn signals() -> Vec<c_int> {
        let common = [
            libc::SIGALRM,
            libc::SIGHUP,
            libc::SIGINT,
            libc::SIGQUIT,
            libc::SIGTERM,
            libc::SIGPROF,
            libc::SIGVTALRM,
            libc::SIGXCPU,
            libc::SIGXFSZ,
        ];
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let extra = [libc::SIGPOLL];
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let extra: [c_int; 0] = [];
        common.into_iter().chain(extra).collect()
    }

    extern "C" fn handler(sig: c_int) {
        let names = NAMES.load(Ordering::Acquire);
        let n = COUNT.load(Ordering::Acquire);
        for i in (0..n).rev() {
            // SAFETY: `names` は `n` 個の有効な NUL 終端文字列を指す (更新はこのシグナルを
            // 止めた区間でだけ行う)。unlink は async-signal-safe。
            unsafe {
                libc::unlink(*names.add(i));
            }
        }
        // SAFETY: 既定の動作に戻して同じシグナルを送り直す (ハンドラーから戻ると止めていた
        // シグナルが届き、既定の動作で終了する)。signal・raise は async-signal-safe。
        unsafe {
            libc::signal(sig, libc::SIG_DFL);
            libc::raise(sig);
        }
    }

    /// 作ったファイルの記録。
    pub struct Tracker {
        caught: libc::sigset_t,
        names: Vec<CString>,
        ptrs: Vec<*const c_char>,
    }

    impl Tracker {
        /// ハンドラーを設定する (無視されているシグナルはそのまま)。
        pub fn install() -> Tracker {
            // SAFETY: sigset_t・sigaction はゼロ初期化が有効な値の C の構造体で、sigset_t は
            // sigemptyset で初期化してから使う。sigaction には有効な構造体へのポインタを渡す。
            // 設定する `handler` が読む NAMES・COUNT は、最初は空 (COUNT が 0) で、以降は
            // 対象のシグナルを止めた区間 ([`Tracker::critical`] の中の push・pop・clear) でだけ
            // 更新するため、ハンドラーが更新途中の配列を読むことはない。
            unsafe {
                let mut caught: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut caught);
                let sigs = signals();
                for &sig in &sigs {
                    let mut old: libc::sigaction = std::mem::zeroed();
                    libc::sigaction(sig, std::ptr::null(), &mut old);
                    if old.sa_sigaction != libc::SIG_IGN {
                        libc::sigaddset(&mut caught, sig);
                    }
                }
                let mut act: libc::sigaction = std::mem::zeroed();
                act.sa_sigaction = handler as extern "C" fn(c_int) as libc::sighandler_t;
                act.sa_mask = caught;
                act.sa_flags = 0;
                for &sig in &sigs {
                    if libc::sigismember(&caught, sig) == 1 {
                        libc::sigaction(sig, &act, std::ptr::null_mut());
                    }
                }
                Tracker {
                    caught,
                    names: Vec::new(),
                    ptrs: Vec::new(),
                }
            }
        }

        /// 対象のシグナルを止めて `f` を実行する。
        pub fn critical<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
            // SAFETY: sigset_t はゼロ初期化が有効な値の C の構造体 (sigprocmask が上書きする)。
            let mut old: libc::sigset_t = unsafe { std::mem::zeroed() };
            // SAFETY: install で初期化した `self.caught` と、書き込み先の有効な sigset_t への
            // ポインタを渡す。
            unsafe {
                libc::sigprocmask(libc::SIG_BLOCK, &self.caught, &mut old);
            }
            let r = f(self);
            // SAFETY: 直前の sigprocmask で得た有効な `old` へのポインタを渡し、元のマスクに戻す。
            unsafe {
                libc::sigprocmask(libc::SIG_SETMASK, &old, std::ptr::null_mut());
            }
            r
        }

        fn publish(&self) {
            NAMES.store(self.ptrs.as_ptr().cast_mut(), Ordering::Release);
            COUNT.store(self.ptrs.len(), Ordering::Release);
        }

        /// ファイル `name` を作ったことを記録する ([`Tracker::critical`] の中で呼ぶ)。
        pub fn push(&mut self, name: &[u8]) {
            // ファイル名は引数から作るので NUL を含まない
            let Ok(c) = CString::new(name) else { return };
            // 配列を作り直す間にハンドラーが古い配列を読まないよう、先に個数を 0 にする
            COUNT.store(0, Ordering::Release);
            self.ptrs.push(c.as_ptr());
            self.names.push(c);
            self.publish();
        }

        /// 最後に作ったファイルの記録を消す ([`Tracker::critical`] の中で呼ぶ)。
        pub fn pop(&mut self) {
            self.ptrs.pop();
            self.names.pop();
            self.publish();
        }

        /// 記録をすべて消す ([`Tracker::critical`] の中で呼ぶ)。
        pub fn clear(&mut self) {
            COUNT.store(0, Ordering::Release);
            self.ptrs.clear();
            self.names.clear();
            self.publish();
        }
    }

    impl Drop for Tracker {
        fn drop(&mut self) {
            COUNT.store(0, Ordering::Release);
        }
    }
}

#[cfg(not(unix))]
mod imp {
    /// 作ったファイルの記録 (Unix 以外では何もしない)。
    pub struct Tracker;

    impl Tracker {
        pub fn install() -> Tracker {
            Tracker
        }

        pub fn critical<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
            f(self)
        }

        pub fn push(&mut self, _name: &[u8]) {}

        pub fn pop(&mut self) {}

        pub fn clear(&mut self) {}
    }
}

pub use imp::Tracker;
