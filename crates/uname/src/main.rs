//! `uname`: システムの情報 (カーネル名・ホスト名・リリース等) を出力する (GNU coreutils 互換)。
//!
//! 本体はライブラリ (`src/lib.rs`) にあり、`arch` (`src/bin/arch.rs`) と共有する。
//! 起動時間がすべてなので、`true` と同じく Rust の標準の起動処理 (`lang_start`) を省いて
//! `#![no_main]` で C の `main` を直接定義する (理由は true の README を参照)。

#![no_main]

// `#![no_main]` のとき std が引数を受け取れるのは、glibc の Linux (`.init_array`) と
// Apple (`_NSGetArgv`) と Windows (`GetCommandLineW`) だけ。それ以外の Unix (musl の Linux 等) では
// `args_os()` が黙って空になるため、ビルドを止める
#[cfg(all(
    unix,
    not(target_vendor = "apple"),
    not(all(target_os = "linux", target_env = "gnu"))
))]
compile_error!("#![no_main] で引数を受け取れるのは glibc の Linux・Apple・Windows だけ");

/// C の `main`。標準の起動処理を経ずに呼ばれる。
#[no_mangle]
pub extern "C" fn main(
    _argc: std::ffi::c_int,
    _argv: *const *const std::ffi::c_char,
) -> std::ffi::c_int {
    fsh_common::closeout::close_stdout_at_exit("uname");
    uname::run(uname::Mode::Uname)
}
