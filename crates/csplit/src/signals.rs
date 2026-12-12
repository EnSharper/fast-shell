//! シグナルを受けたときに作った出力ファイルを消す (GNU の `interrupt_handler`)。
//!
//! GNU csplit は SIGHUP・SIGINT・SIGTERM 等 (無視されていないもの) を受けると、作ったファイルを
//! すべて消してから、そのシグナルの既定の動作で終了する。ファイルの作成・削除と、その記録の
//! 更新は、これらのシグナルを止めた区間 ([`Tracker::critical`]) で行う。
//!
//! SIGPIPE は扱わない (起動時に `main` で無視に設定しており、標準出力の EPIPE は他のコマンドと
//! 同じく静かに終了する)。Unix 以外では何もしない。

#[cfg(unix)]
mod imp {
    use std::ffi::{c_char, c_int, CString};
    use std::sync::atomic::{AtomicPtr, AtomicUsize, Ordering};

    use fsh_common::signal::{self, SigMask};

    /// シグナルハンドラーが消すファイル名 (NUL 終端) の配列と個数。
    static NAMES: AtomicPtr<*const c_char> = AtomicPtr::new(std::ptr::null_mut());
    static COUNT: AtomicUsize = AtomicUsize::new(0);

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
        // ハンドラーから戻ると止めていたシグナルが届き、既定の動作で終了する
        signal::reraise_default(sig);
    }

    /// 作ったファイルの記録。
    pub struct Tracker {
        caught: SigMask,
        names: Vec<CString>,
        ptrs: Vec<*const c_char>,
    }

    impl Tracker {
        /// ハンドラーを設定する (無視されているシグナルはそのまま)。GNU と同じ対象
        /// ([`signal::TERMINATING_SIGNALS`]。SIGPIPE を除く)。
        pub fn install() -> Tracker {
            // SAFETY: `handler` は unlink・signal・raise (async-signal-safe) だけを呼ぶ。
            // `handler` が読む NAMES・COUNT は、最初は空 (COUNT が 0) で、以降は対象のシグナルを
            // 止めた区間 ([`Tracker::critical`] の中の push・pop・clear) でだけ更新するため、
            // ハンドラーが更新途中の配列を読むことはない。
            let caught = unsafe { signal::catch(signal::TERMINATING_SIGNALS, handler) };
            Tracker {
                caught,
                names: Vec::new(),
                ptrs: Vec::new(),
            }
        }

        /// 対象のシグナルを止めて `f` を実行する。
        pub fn critical<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
            let caught = self.caught;
            caught.block_while(|| f(self))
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
