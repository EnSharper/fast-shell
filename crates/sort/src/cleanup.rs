//! 名前を残した一時ファイルの記録と、シグナルを受けたときの削除 (GNU の `temphead`・`cleanup`・
//! `sighandler`)。
//!
//! GNU sort は起動時にハンドラーを設定する。本実装は、名前を残す一時ファイルを初めて作る直前に
//! 設定する (それまでは消すものが無く、既定の動作で終了するのと同じ。一時ファイルを使わない
//! 並べ替えの起動時間を延ばさない)。無視されているシグナルは無視のままにする。
//!
//! 一時ファイルの作成から記録 (または削除) までと、削除から記録を消すまでの間は、これらのシグナルを
//! 止める ([`critical`])。作成と削除は、並べ替えのスレッドが動いていない間に主スレッドだけで行う
//! (スレッドはどれも作った関数の中で待ち終える) ので、止めている間に別のスレッドがシグナルを
//! 受けることは無い。
//!
//! SIGPIPE は扱わない (起動時に無視に設定しており、EPIPE は他のコマンドと同じ経路で処理する)。
//! Unix 以外では何もしない (Windows の一時ファイルは閉じたときに OS が削除する)。

use fsh_common::io_error_message;
use fsh_common::quote::{shell_quote_os, Style};

#[cfg(unix)]
mod imp {
    use std::ffi::{c_int, CString};
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
    use std::sync::Once;

    use fsh_common::signal::{self, SigMask};

    /// 名前を残した一時ファイル 1 つの記録。
    ///
    /// ハンドラーがどのスレッドでいつ動いても有効な記録だけを読むよう、一度つないだ記録は
    /// 解放せず、つなぎ替えもしない (使い終わったら `active` を偽にするだけ)。
    struct Node {
        name: CString,
        active: AtomicBool,
        next: *const Node,
    }

    /// 記録の一覧の先頭 (新しいものから順につながる)。
    static HEAD: AtomicPtr<Node> = AtomicPtr::new(std::ptr::null_mut());

    static INSTALL: Once = Once::new();

    extern "C" fn handler(sig: c_int) {
        let mut p: *const Node = HEAD.load(Ordering::Acquire);
        // SAFETY: HEAD と `next` は、ヌルか、初期化し終えてから公開し解放しない `Node` を指す。
        while let Some(node) = unsafe { p.as_ref() } {
            if node.active.load(Ordering::Acquire) {
                // SAFETY: `name` は NUL 終端の文字列。unlink は async-signal-safe。
                unsafe { libc::unlink(node.name.as_ptr()) };
            }
            p = node.next;
        }
        // ハンドラーから戻ると止めていたシグナルが届き、既定の動作で終了する
        signal::reraise_default(sig);
    }

    /// 終了させるシグナルを止めて `f` を実行する (GNU の `cs_enter`・`cs_leave`)。
    pub fn critical<R>(f: impl FnOnce() -> R) -> R {
        let mut mask = SigMask::empty();
        for &sig in signal::TERMINATING_SIGNALS {
            mask.add(sig);
        }
        mask.block_while(f)
    }

    /// 名前を残した一時ファイル (なくなったら削除する)。
    pub struct Spill {
        path: PathBuf,
        node: Option<&'static Node>,
        utf8: bool,
    }

    impl Spill {
        /// 作ったファイル `path` を記録する ([`critical`] の中で、作った直後に呼ぶ)。
        /// `utf8` は警告の引用符の種類。
        pub fn register(path: PathBuf, utf8: bool) -> Spill {
            INSTALL.call_once(|| {
                // SAFETY: `handler` は atomic の読み出しと unlink・signal・raise
                // (async-signal-safe) だけを行う。`handler` が読む記録は、初期化し終えてから公開し、
                // 解放も `active` 以外の変更もしないので、どのスレッドでいつ動いても有効。
                unsafe { signal::catch(signal::TERMINATING_SIGNALS, handler) };
            });
            // 作れたファイルの名前は NUL を含まない
            let node = CString::new(path.as_os_str().as_bytes()).ok().map(|name| {
                let node: &'static Node = Box::leak(Box::new(Node {
                    name,
                    active: AtomicBool::new(true),
                    next: HEAD.load(Ordering::Acquire),
                }));
                // 記録を加えるのは主スレッドだけ (モジュールの説明を参照)
                HEAD.store(std::ptr::from_ref(node).cast_mut(), Ordering::Release);
                node
            });
            Spill { path, node, utf8 }
        }

        pub fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for Spill {
        fn drop(&mut self) {
            let removed = critical(|| {
                let removed = std::fs::remove_file(&self.path);
                if let Some(node) = self.node {
                    node.active.store(false, Ordering::Release);
                }
                removed
            });
            // シグナルを止めたまま標準エラーに書かない (書き込みが止まっても終了できるように)
            if let Err(e) = removed {
                super::warn_not_removed(&self.path, &e, self.utf8);
            }
        }
    }
}

#[cfg(not(unix))]
mod imp {
    use std::path::{Path, PathBuf};

    /// `f` を実行する (止めるシグナルは無い)。
    pub fn critical<R>(f: impl FnOnce() -> R) -> R {
        f()
    }

    /// 名前を残した一時ファイル (なくなったら削除する)。
    pub struct Spill {
        path: PathBuf,
        utf8: bool,
    }

    impl Spill {
        pub fn register(path: PathBuf, utf8: bool) -> Spill {
            Spill { path, utf8 }
        }

        pub fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for Spill {
        fn drop(&mut self) {
            if let Err(e) = std::fs::remove_file(&self.path) {
                super::warn_not_removed(&self.path, &e, self.utf8);
            }
        }
    }
}

pub use imp::{critical, Spill};

/// 一時ファイルを削除できなかったことを警告する (GNU の `zaptemp`)。
fn warn_not_removed(path: &std::path::Path, e: &std::io::Error, utf8: bool) {
    let name = shell_quote_os(path.as_os_str(), Style::IfNeeded, utf8);
    fsh_common::report_error(
        "sort",
        format!("warning: cannot remove: {name}: {}", io_error_message(e)),
    );
}
