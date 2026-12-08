//! 起動時に閉じていた標準入出力 (fd 0〜2) の扱い。
//!
//! Rust の起動処理 (`lang_start` の中の std の `sanitize_standard_fds`) は、閉じている fd 0〜2 に
//! `/dev/null` を読み書き両用 (`O_RDWR`) で開く。そのままでは `cmd >&-` の出力が `/dev/null` に
//! 捨てられて黙って成功してしまう (GNU は `write error: Bad file descriptor` で失敗する)。
//!
//! そこで、std の初期化より前に走る初期化関数 (ELF は `.init_array`、Apple は
//! `__DATA,__mod_init_func`) で閉じている fd を調べ、本来と**逆向き**の `/dev/null` で埋める。
//!
//! - fd 0 は書き込み専用 (`O_WRONLY`)、fd 1・2 は読み込み専用 (`O_RDONLY`) で開く。
//! - std は fd が開いていると判断して何もしない。本来の向きで読み書きすると `EBADF` になるので、
//!   GNU と同じく、実際に読み書きしたときに初めて `Bad file descriptor` で失敗する。
//! - fd 0〜2 が空かないので、後で開いたファイルが標準出力の番号を取ってしまうことも無い
//!   (std が守っている安全性は保たれる)。
//!
//! どの fd が閉じていたかは [`was_closed`] で参照できる。`exec` で別のプログラムに置き換わる
//! コマンド (env・nice など) は、直前に [`reclose`] で閉じた状態に戻して GNU と同じく子に渡す
//! ([`crate::exec::execvp`] が呼ぶ)。
//!
//! 注意: `std::io::stdout()`・`stdin()`・`stderr()` は `EBADF` を握りつぶす (書き込みは成功扱い、
//! 読み込みは 0 バイト扱い) ため、標準入出力の読み書きには [`crate::stdout_file`]・
//! [`crate::stdin_file`] (や [`crate::write_stdout`]) を使うこと。
//!
//! Windows には std の sanitize が無く、渡されなかったハンドルは書いたときに
//! `ERROR_INVALID_HANDLE` で失敗するため、ここでは何もしない ([`was_closed`] は常に偽)。

use std::io;
use std::sync::atomic::{AtomicU8, Ordering};

/// 起動時に閉じていた fd のビット集合 (ビット `n` が fd `n`)。
static CLOSED: AtomicU8 = AtomicU8::new(0);

/// 起動時に fd `fd` (0〜2) が閉じていたか。
///
/// 0〜2 以外の `fd` と、Unix 以外では常に `false`。
pub fn was_closed(fd: i32) -> bool {
    (0..=2).contains(&fd) && CLOSED.load(Ordering::Relaxed) & (1 << fd) != 0
}

/// 起動時に fd `fd` (0〜2) が閉じていたなら、GNU がその fd の `fstat`・`close` で受け取る
/// エラー (`EBADF`、`Bad file descriptor`) を返す。閉じていなければ `None`。
///
/// GNU の cat (標準出力の `fstat`) や `close_stdout` (`fclose`) のように、閉じた fd への
/// 読み書き以外の操作が失敗する場面を再現するのに使う。
pub fn closed_error(fd: i32) -> Option<io::Error> {
    #[cfg(unix)]
    if was_closed(fd) {
        return Some(io::Error::from_raw_os_error(libc::EBADF));
    }
    #[cfg(not(unix))]
    let _ = fd;
    None
}

/// 起動時に閉じていた fd 0〜2 を閉じ直す。
///
/// `exec` で別のプログラムに置き換わる直前に呼び、GNU と同じく閉じた fd のまま子に渡す。
///
/// # Safety
///
/// - 起動時に閉じていた fd 0〜2 を所有する値 (`File::from_raw_fd(1)` の `File` など) が
///   生きていないこと (生きていれば、その値が後で同じ番号を二重に閉じる)。
/// - 呼んだ後は、閉じ直した fd を読み書きしないこと (後で開いたファイルがその番号を取りうる)。
#[cfg(unix)]
pub unsafe fn reclose() {
    let mask = CLOSED.load(Ordering::Relaxed);
    for fd in 0..=2 {
        if mask & (1 << fd) != 0 {
            // SAFETY: 閉じるのは起動時に `fill` が開いた `/dev/null`。それを所有する値が
            // 生きていないことは呼び出し側が保証する。
            unsafe { libc::close(fd) };
        }
    }
}

/// 子プロセスに、起動時に閉じていた fd のうち `fds` (0〜2) を閉じた状態で渡す。
///
/// `cmd` の標準入出力の設定で上書きしない (親からそのまま受け継ぐ) fd を `fds` に渡す。
/// 該当する fd があれば、`exec` の直前 (`pre_exec`。std が標準入出力を付け替えた後) に
/// 子の中で閉じる。GNU は閉じた fd をそのまま子に渡すため、子の側の挙動 (例: 子の cat が
/// `standard output: Bad file descriptor` で失敗する) が GNU と同じになる。該当する fd が
/// 無ければ何もしない (`pre_exec` は `posix_spawn` による高速な起動を妨げるため付けない)。
#[cfg(unix)]
pub fn close_in_child(cmd: &mut std::process::Command, fds: &[i32]) {
    use std::os::unix::process::CommandExt;
    let mask = fds
        .iter()
        .filter(|&&fd| was_closed(fd))
        .fold(0u8, |m, &fd| m | (1 << fd));
    if mask == 0 {
        return;
    }
    // SAFETY: fork 後の子では async-signal-safe な close だけを呼び、メモリを確保しない。
    // 閉じる fd 0〜2 は、子ではこの後 exec するまで誰も使わない。
    unsafe {
        cmd.pre_exec(move || {
            for fd in 0..=2 {
                if mask & (1 << fd) != 0 {
                    libc::close(fd);
                }
            }
            Ok(())
        });
    }
}

/// 閉じている fd 0〜2 を逆向きの `/dev/null` で埋め、[`CLOSED`] に記録する。
///
/// std の初期化 (メモリの確保・スレッド・環境変数など) より前に走るので、libc だけを使う。
///
/// `/dev/null` を開けない場合 (chroot の中など) は、その fd を閉じたまま何もしない。
/// - `lang_start` を使うコマンドでは、std が後で `/dev/null` を開こうとして失敗し、abort
///   する。これはこの初期化関数が無い場合と同じ結果になる。
/// - `#![no_main]` のコマンド (std の sanitize が走らない) では、GNU と同じく閉じた fd の
///   まま動き、読み書きが `EBADF` になる。ここで abort すると、これらのコマンドを
///   不必要に動かなくしてしまう。
#[cfg(any(
    target_os = "linux",
    target_os = "android",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "dragonfly",
    target_os = "illumos",
    target_os = "solaris",
    target_vendor = "apple"
))]
extern "C" fn fill() {
    let mask = closed_fds();
    if mask == 0 {
        return;
    }
    CLOSED.store(mask, Ordering::Relaxed);
    // 32bit の glibc では LFS の版 (open64) を使う (libc クレートの open は open@GLIBC_2.0 に
    // 結び付く)
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    use libc::open;
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    use libc::open64 as open;
    // 小さい番号から順に開く (open は空いている最小の番号を返すので、閉じている fd に入る)
    for fd in 0..=2 {
        if mask & (1 << fd) == 0 {
            continue;
        }
        let flags = if fd == 0 {
            libc::O_WRONLY
        } else {
            libc::O_RDONLY
        };
        // SAFETY: NUL 終端の文字列を渡す。O_CLOEXEC は付けない (exec した子にも閉じた向きの
        // まま渡す。env は `reclose` で閉じ直す)。
        let got = unsafe { open(c"/dev/null".as_ptr(), flags) };
        if got < 0 {
            continue;
        }
        if got != fd {
            // 通常は起こらない (fd 0〜2 より小さい番号は無い) が、念のため付け替える
            // SAFETY: `got` はここで開いた fd で、他の誰も所有していない。
            unsafe {
                libc::dup2(got, fd);
                libc::close(got);
            }
        }
    }
}

/// 閉じている fd 0〜2 のビット集合を返す。
#[cfg(any(
    target_os = "linux",
    target_os = "android",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "dragonfly",
    target_os = "illumos",
    target_os = "solaris",
    target_vendor = "apple"
))]
fn closed_fds() -> u8 {
    // Linux 等では std と同じく poll 1 回で調べる (Apple の poll は閉じた fd に
    // POLLNVAL を立てないので fcntl で調べる)
    #[cfg(not(target_vendor = "apple"))]
    {
        let mut pfds = [0, 1, 2].map(|fd| libc::pollfd {
            fd,
            events: 0,
            revents: 0,
        });
        // SAFETY: `pfds` は 3 要素の配列で、呼び出しの間有効。timeout 0 なので待たない。
        let r = unsafe { libc::poll(pfds.as_mut_ptr(), 3, 0) };
        if r >= 0 {
            let mut mask = 0;
            for (i, p) in pfds.iter().enumerate() {
                if p.revents & libc::POLLNVAL != 0 {
                    mask |= 1 << i;
                }
            }
            return mask;
        }
    }
    let mut mask = 0;
    for fd in 0..=2 {
        // SAFETY: F_GETFD は fd の状態を読むだけ。閉じていれば -1 (EBADF) を返す。
        if unsafe { libc::fcntl(fd, libc::F_GETFD) } == -1 {
            mask |= 1 << fd;
        }
    }
    mask
}

/// 起動時 (std の初期化より前) に [`fill`] を呼ばせるための、初期化関数の表の項目。
///
/// rlib の中の `#[used]` の static は、この crate を使うバイナリには必ずリンクされる
/// (rustc が `#[used]` の項目を参照するオブジェクトをリンクに加える)。
///
/// ELF の OS は `.init_array`、Apple は `__DATA,__mod_init_func` (型 `mod_init_funcs`。`ctor`
/// crate と同じ書き方) に置く。それ以外の Unix (AIX など) では登録せず、[`was_closed`] は常に偽。
/// macOS は CI の debug ビルドのテスト (`tests/stdfds.rs`) で確認しているが、release (LTO) の
/// ビルドでは CI で確かめていない (Linux では release でも確認済み)。
#[cfg(any(
    target_os = "linux",
    target_os = "android",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "dragonfly",
    target_os = "illumos",
    target_os = "solaris"
))]
#[used]
#[link_section = ".init_array"]
static INIT: extern "C" fn() = fill;

/// [`INIT`] の Apple 版。
#[cfg(target_vendor = "apple")]
#[used]
#[link_section = "__DATA,__mod_init_func,mod_init_funcs"]
static INIT: extern "C" fn() = fill;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn was_closed_out_of_range() {
        assert!(!was_closed(-1));
        assert!(!was_closed(3));
        assert!(closed_error(3).is_none());
    }

    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    #[test]
    fn closed_fds_in_test_process() {
        // テストの実行中は fd 0〜2 が開いている (std の sanitize か `fill` が埋めている)
        assert_eq!(closed_fds(), 0);
    }
}
