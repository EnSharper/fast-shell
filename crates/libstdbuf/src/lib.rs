//! `libstdbuf`: stdbuf が `LD_PRELOAD` (macOS は `DYLD_INSERT_LIBRARIES`) で COMMAND に読み込ませる
//! 共有ライブラリ (GNU coreutils 9.4 の `libstdbuf.c` の移植)。
//!
//! 読み込まれると初期化関数 (ELF は `.init_array`、Apple は `__DATA,__mod_init_func`) が
//! 環境変数 `_STDBUF_E`・`_STDBUF_I`・`_STDBUF_O` を読み、libc の `setvbuf` で
//! `stderr`・`stdin`・`stdout` のバッファリングを変える (エラーを標準エラーに書けるよう、
//! `stderr` を最初に変える)。値の意味は GNU と同じ。
//!
//! - `0` で始まる: バッファリングしない (`_IONBF`)。
//! - `L` で始まる: 行ごと (`_IOLBF`)。
//! - それ以外: `strtoumax` で読んだバイト数の、`malloc` したバッファで全体をバッファリングする
//!   (`_IOFBF`)。0 か数字の後ろに余りがあれば `invalid buffering mode ...` を表示して何もしない。
//!
//! 任意のプログラムに読み込まれるため、libc の関数だけを使い、プログラムには何も公開しない。
//! release ビルド (`panic = "abort"`) では Rust の標準ライブラリに依存しない (`no_std`) ことで、
//! 共有ライブラリを小さくし (std にリンクすると約 270 KB、`no_std` では約 5.5 KB)、`libgcc_s.so` への依存も無くす。
//! `no_std` は `panic = "unwind"` では作れない (安定版の Rust では unwind の処理を定義できない) ため、
//! debug ビルドでは std にリンクする (使わない)。Unix 以外では何もしない
//! (Windows には `LD_PRELOAD` に当たる仕組みが無く、GNU も対応していない)。

#![cfg_attr(all(unix, not(test), panic = "abort"), no_std)]

#[cfg(unix)]
mod imp {
    use core::ffi::{c_char, c_ulonglong, CStr};
    use core::ptr;

    use libc::FILE;

    // libc の標準入出力の `FILE *` (C の `stdin`・`stdout`・`stderr`)。Apple は
    // `__stdinp` 等がその実体 (<stdio.h> のマクロが指す名前)。`no_std` では std が libc を
    // リンクしないので、ここで明示的にリンクする (`DT_NEEDED` に libc を載せる)
    #[cfg_attr(not(target_vendor = "apple"), link(name = "c"))]
    #[cfg_attr(target_vendor = "apple", link(name = "System"))]
    extern "C" {
        #[cfg_attr(target_vendor = "apple", link_name = "__stdinp")]
        static mut stdin: *mut FILE;
        #[cfg_attr(target_vendor = "apple", link_name = "__stdoutp")]
        static mut stdout: *mut FILE;
        #[cfg_attr(target_vendor = "apple", link_name = "__stderrp")]
        static mut stderr: *mut FILE;
    }

    /// `stream` のバッファリングを `mode` (環境変数の値) に変える (GNU の `apply_mode`)。
    /// `name` はエラーメッセージに使うストリームの名前 (GNU の `fileno_to_name`)。
    ///
    /// # Safety
    ///
    /// `stream` は libc の有効な `FILE *` で、まだ入出力をしていないこと。`mode` は NUL 終端の文字列。
    unsafe fn apply_mode(stream: *mut FILE, mode: *const c_char, name: &CStr) {
        let mut buf: *mut c_char = ptr::null_mut();
        let mut size: usize = 0;
        // SAFETY: `mode` は NUL 終端の文字列なので、先頭の 1 バイトは読める。
        let first = unsafe { *mode.cast::<u8>() };
        let setvbuf_mode = if first == b'0' {
            libc::_IONBF
        } else if first == b'L' {
            libc::_IOLBF
        } else {
            let mut end: *mut c_char = ptr::null_mut();
            // SAFETY: `mode` は NUL 終端の文字列。`end` はその中を指す。
            let n = unsafe { libc::strtoull(mode, &mut end, 10) };
            // SAFETY: `end` は `mode` の中 (NUL まで) を指す。
            if n == 0 || unsafe { *end } != 0 {
                // SAFETY: 書式に合う NUL 終端の文字列を渡す。
                unsafe {
                    libc::fprintf(
                        stderr,
                        c"invalid buffering mode %s for %s\n".as_ptr(),
                        mode,
                        name.as_ptr(),
                    )
                };
                return;
            }
            // `size_t` に収まらない大きさは確保できない (GNU と同じく失敗として扱う)
            if let Ok(n) = usize::try_from(n) {
                // SAFETY: 大きさを指定して確保するだけ。ストリームが使い続けるので解放しない (GNU と同じ)。
                buf = unsafe { libc::malloc(n) }.cast();
                size = n;
            }
            if buf.is_null() {
                // SAFETY: 書式に合う値を渡す。
                unsafe {
                    libc::fprintf(
                        stderr,
                        c"failed to allocate a %llu byte stdio buffer\n".as_ptr(),
                        n as c_ulonglong,
                    )
                };
                return;
            }
            libc::_IOFBF
        };
        // SAFETY: `stream` は有効な `FILE *`。`buf` はヌルか、`size` バイトを確保した領域。
        if unsafe { libc::setvbuf(stream, buf, setvbuf_mode, size) } != 0 {
            // SAFETY: 書式に合う NUL 終端の文字列を渡す。`buf` は上で確保した領域かヌルで、
            // setvbuf に失敗したので libc は使っていない。
            unsafe {
                libc::fprintf(
                    stderr,
                    c"could not set buffering of %s to mode %s\n".as_ptr(),
                    name.as_ptr(),
                    mode,
                );
                libc::free(buf.cast());
            }
        }
    }

    /// 読み込まれたときに走る初期化関数 (GNU の `stdbuf` コンストラクタ)。
    extern "C" fn init() {
        // SAFETY: 環境変数を読むだけ (初期化関数の中では他のスレッドは無い)。
        let (e_mode, i_mode, o_mode) = unsafe {
            (
                libc::getenv(c"_STDBUF_E".as_ptr()),
                libc::getenv(c"_STDBUF_I".as_ptr()),
                libc::getenv(c"_STDBUF_O".as_ptr()),
            )
        };
        // SAFETY: libc の初期化の後 (このライブラリは libc に依存するので、libc の初期化関数が
        // 先に走る) で、プログラムの main より前なので、まだどのストリームも使われていない。
        // 値は getenv が返した NUL 終端の文字列。
        unsafe {
            // エラーを標準エラーに書けるよう、最初に変える
            if !e_mode.is_null() {
                apply_mode(stderr, e_mode, c"stderr");
            }
            if !i_mode.is_null() {
                apply_mode(stdin, i_mode, c"stdin");
            }
            if !o_mode.is_null() {
                apply_mode(stdout, o_mode, c"stdout");
            }
        }
    }

    /// 初期化関数の登録。ELF は `.init_array`、Apple は `__DATA,__mod_init_func`
    /// (`fsh_common::stdfds` と同じ書き方)。
    #[cfg(not(target_vendor = "apple"))]
    #[used]
    #[link_section = ".init_array"]
    static INIT: extern "C" fn() = init;

    /// [`INIT`] の Apple 版。
    #[cfg(target_vendor = "apple")]
    #[used]
    #[link_section = "__DATA,__mod_init_func,mod_init_funcs"]
    static INIT: extern "C" fn() = init;
}

/// `no_std` の共有ライブラリに必要なパニックの処理。パニックは起きない (添字や算術のあふれの
/// 検査を使っていない) が、起きたら異常終了する。
#[cfg(all(unix, not(test), panic = "abort"))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    // SAFETY: プロセスを異常終了させるだけ。
    unsafe { libc::abort() }
}
