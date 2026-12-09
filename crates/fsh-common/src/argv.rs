//! コマンドライン引数を複製せずに取り出す。
//!
//! [`std::env::args_os`] は引数ごとに `OsString` を確保する。引数が数千〜数万個あると、確保と
//! それに伴うページフォルトで 1 個あたり 50〜100 ns かかり、argv をそのまま使う GNU より遅くなる。
//! [`args_os`] は C の `main` が受け取る argv の文字列を `&'static OsStr` としてそのまま返す。
//!
//! 取り方は環境ごとに次のとおり (要素の型はどれも `&'static OsStr`)。
//!
//! - Linux の glibc: std と同じく `.init_array` に置いた関数で、glibc が渡す argc・argv を保存する。
//! - Apple: `_NSGetArgc`・`_NSGetArgv` (std と同じ)。
//! - それ以外 (Windows・musl の Linux 等): [`std::env::args_os`] の `OsString` を最初の呼び出しで
//!   1 回だけ集め、解放せずに (`Vec::leak`) その参照を返す。確保の量は今までと同じ。
//!   musl の Linux などで `#![no_main]` の場合は std も引数を受け取れず空になる (そのため
//!   `#![no_main]` のコマンドは、glibc の Linux・Apple・Windows 以外では `compile_error!` で止めている)。
//!
//! `'static` にできる根拠: argv の文字列は exec のときにカーネルが初期スタックに置いたもので、
//! プロセスの終了まで解放されず、glibc も書き換えない (C の `getopt` が並べ替えるのはポインタの
//! 配列のほう)。std の `args_os` も同じ前提で argv を遅延して読んでいる。**このプロジェクトでは
//! argv の文字列を書き換える処理 (`setproctitle` の類、`prctl(PR_SET_MM_ARG_START)` 等) を入れないこと。**
//!
//! 返した要素は [`crate::getopt::Parser`] にそのまま渡せる。オプションの値 (`-sSUF` の `SUF`) も
//! argv の一部を借りるので、解析しても複製は起きない。
//!
//! ```
//! let args: Vec<&'static std::ffi::OsStr> = fsh_common::argv::args_os().collect();
//! assert_eq!(args.len(), std::env::args_os().len());
//! assert!(args.iter().zip(std::env::args_os()).all(|(a, b)| *a == b));
//! ```

use std::ffi::OsStr;

/// プログラム名を含むコマンドライン引数を順に返す ([`std::env::args_os`] と同じ並び)。
///
/// 引数を複製せずに返す。プログラム名を除くには `args_os().skip(1)` とする。
pub fn args_os() -> Args {
    imp::args()
}

/// [`args_os`] が返すイテレータ。
#[derive(Clone, Debug)]
pub struct Args {
    inner: imp::Inner,
}

impl Iterator for Args {
    type Item = &'static OsStr;

    fn next(&mut self) -> Option<&'static OsStr> {
        self.inner.next()
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = self.inner.len();
        (n, Some(n))
    }
}

impl ExactSizeIterator for Args {}

impl DoubleEndedIterator for Args {
    fn next_back(&mut self) -> Option<&'static OsStr> {
        self.inner.next_back()
    }
}

/// argv を直接読める環境 (glibc の Linux・Apple)。
#[cfg(any(all(target_os = "linux", target_env = "gnu"), target_vendor = "apple"))]
mod imp {
    use std::ffi::{c_char, CStr, OsStr};
    use std::os::unix::ffi::OsStrExt;

    use super::Args;

    /// argv の `[start, end)` の範囲。範囲外は読まない。
    #[derive(Clone, Debug)]
    pub(super) enum Inner {
        Argv {
            argv: *const *const c_char,
            start: usize,
            end: usize,
        },
        /// argv を取れなかった場合 (glibc で `.init_array` が呼ばれなかった等)。
        Leaked(super::leaked::Inner),
    }

    impl Inner {
        pub(super) fn next(&mut self) -> Option<&'static OsStr> {
            match self {
                Inner::Argv { argv, start, end } => {
                    if *start >= *end {
                        return None;
                    }
                    // SAFETY: `start < end <= argc` なので argv の範囲内 (argv_entry を参照)
                    let s = unsafe { argv_entry(*argv, *start) };
                    *start += 1;
                    Some(s)
                }
                Inner::Leaked(it) => it.next(),
            }
        }

        pub(super) fn next_back(&mut self) -> Option<&'static OsStr> {
            match self {
                Inner::Argv { argv, start, end } => {
                    if *start >= *end {
                        return None;
                    }
                    *end -= 1;
                    // SAFETY: `start <= end < argc` なので argv の範囲内 (argv_entry を参照)
                    Some(unsafe { argv_entry(*argv, *end) })
                }
                Inner::Leaked(it) => it.next_back(),
            }
        }

        pub(super) fn len(&self) -> usize {
            match self {
                Inner::Argv { start, end, .. } => end - start,
                Inner::Leaked(it) => it.len(),
            }
        }
    }

    /// argv の `i` 番目の文字列。
    ///
    /// # Safety
    ///
    /// `argv` はプロセスの argv で、`i < argc` であること。
    unsafe fn argv_entry(argv: *const *const c_char, i: usize) -> &'static OsStr {
        // SAFETY: 呼び出し側の条件から `argv[i]` は有効で、NUL で終わる C 文字列を指す (null ではない)。
        // その文字列はプロセスの終了まで解放も書き換えもされない (モジュールの文書を参照) ので、
        // `'static` の参照にしてよい
        let s = unsafe { CStr::from_ptr(*argv.add(i)) };
        OsStr::from_bytes(s.to_bytes())
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    mod glibc {
        use std::ffi::{c_char, c_int};
        use std::ptr;
        use std::sync::atomic::{AtomicIsize, AtomicPtr, Ordering};

        static ARGC: AtomicIsize = AtomicIsize::new(0);
        static ARGV: AtomicPtr<*const c_char> = AtomicPtr::new(ptr::null_mut());

        /// glibc は `.init_array` の関数に `(argc, argv, envp)` を渡す (System V ABI の拡張。
        /// std の `sys::args` と同じ方法。優先度も std と同じ 00099)。
        #[used]
        #[link_section = ".init_array.00099"]
        static ARGV_INIT_ARRAY: extern "C" fn(c_int, *const *const c_char, *const *const c_char) =
            init;

        extern "C" fn init(argc: c_int, argv: *const *const c_char, _envp: *const *const c_char) {
            ARGC.store(argc as isize, Ordering::Relaxed);
            ARGV.store(argv.cast_mut(), Ordering::Relaxed);
        }

        /// 保存した argc・argv。保存されていなければ `None`。
        pub(super) fn get() -> Option<(*const *const c_char, usize)> {
            let argv = ARGV.load(Ordering::Relaxed);
            let argc = usize::try_from(ARGC.load(Ordering::Relaxed)).ok()?;
            (!argv.is_null()).then_some((argv.cast_const(), argc))
        }
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    fn raw() -> Option<(*const *const c_char, usize)> {
        glibc::get()
    }

    #[cfg(target_vendor = "apple")]
    fn raw() -> Option<(*const *const c_char, usize)> {
        // SAFETY: どちらも crt が保存した argc・argv の場所を返すだけの関数で、常に有効なポインタを返す
        let (argc, argv) = unsafe { (*libc::_NSGetArgc(), *libc::_NSGetArgv()) };
        let argc = usize::try_from(argc).ok()?;
        (!argv.is_null()).then_some((argv.cast_const().cast(), argc))
    }

    pub(super) fn args() -> Args {
        let inner = match raw() {
            Some((argv, argc)) => Inner::Argv {
                argv,
                start: 0,
                end: argc,
            },
            None => Inner::Leaked(super::leaked::args()),
        };
        Args { inner }
    }
}

/// argv を直接読めない環境 (Windows・musl の Linux 等)。
#[cfg(not(any(all(target_os = "linux", target_env = "gnu"), target_vendor = "apple")))]
mod imp {
    use super::Args;

    pub(super) type Inner = super::leaked::Inner;

    pub(super) fn args() -> Args {
        Args {
            inner: super::leaked::args(),
        }
    }
}

/// [`std::env::args_os`] の `OsString` を解放せずに保持し、その参照を返す。
mod leaked {
    use std::ffi::{OsStr, OsString};
    use std::sync::OnceLock;

    #[derive(Clone, Debug)]
    pub(super) struct Inner(std::slice::Iter<'static, OsString>);

    impl Inner {
        pub(super) fn next(&mut self) -> Option<&'static OsStr> {
            self.0.next().map(OsString::as_os_str)
        }

        pub(super) fn next_back(&mut self) -> Option<&'static OsStr> {
            self.0.next_back().map(OsString::as_os_str)
        }

        pub(super) fn len(&self) -> usize {
            self.0.len()
        }
    }

    pub(super) fn args() -> Inner {
        static ARGS: OnceLock<&'static [OsString]> = OnceLock::new();
        let args = ARGS.get_or_init(|| {
            let args: Vec<OsString> = std::env::args_os().collect();
            Vec::leak(args)
        });
        Inner(args.iter())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_std() {
        let ours: Vec<&OsStr> = args_os().collect();
        let std: Vec<_> = std::env::args_os().collect();
        assert_eq!(ours, std);
        assert_eq!(args_os().len(), std.len());
        let rev: Vec<&OsStr> = args_os().rev().collect();
        assert!(rev.iter().rev().eq(ours.iter()));
        let mut it = args_os();
        it.next();
        assert_eq!(it.len(), std.len() - 1);
    }

    #[cfg(any(all(target_os = "linux", target_env = "gnu"), target_vendor = "apple"))]
    #[test]
    fn reads_argv_directly() {
        assert!(matches!(args_os().inner, imp::Inner::Argv { .. }));
    }
}
