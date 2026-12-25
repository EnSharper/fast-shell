//! パイプの相手をごく短い間だけ、眠らずに待つ (Linux だけ)。
//!
//! `splice`・`tee`・`vmsplice` は、出力のパイプがいっぱいか入力のパイプが空になると眠る。相手が速ければ
//! 数 µs で続けられるが、いったん眠ると起きるまでに数十 µs かかることがあり、その間に相手もパイプを
//! 使い切って眠る。パイプの容量を広げれば眠る回数は減るが、利用者ごとの上限を多く使う
//! ([`crate::pipegrow`])。ここでは容量を変えずに、`SPLICE_F_NONBLOCK` で試し直しながら [`SPIN`] だけ待つ。
//!
//! - 時間内に進まないか、待っても少ししか進まなければ ([`SMALL`])、次に待つまでの回数を倍々に増やし、
//!   その間はすぐに眠る。遅い相手 (`md5sum` など) や止まった相手を待って CPU 時間を使い続けない。
//! - `sched_yield` は使わない。CPU を使い切る他のプロセスがいると、譲るたびにその持ち時間 (数 ms) を待つ
//!   ことになり、数十倍遅くなる。CPU が 1 つだけなら待っても無駄だが、上の仕組みで回数が減る。
//! - 大きな転送が続くときだけ使う ([`START`])。小さい入力のシステムコールは増えない。
//!
//! 待っている間に留めるデータは無い (試し直すのは、何も転送できなかったシステムコールだけ)。

use std::time::{Duration, Instant};

/// 眠らずに待つ時間の最大。
const SPIN: Duration = Duration::from_micros(20);

/// 試し直す間隔。短すぎると、パイプのロックを相手と取り合い、空いた 1 ページずつを何度も転送して
/// かえって遅くなる (`yes | head -c N | wc -l` の CPU 時間が 2 倍になった)。
const PAUSE: Duration = Duration::from_micros(4);

/// これだけ転送してから使い始める。
const START: u64 = 1 << 20;

/// 待っても転送がこれ (要求した長さがこれより短ければその長さ) より少なければ、待たずに眠って相手がまとめて進むのを待つ方がよいとみなす。
const SMALL: usize = 64 * 1024;

/// 待たずに眠る回数の最大。
const MAX_SKIP: u32 = 255;

/// 1 つのコピーの間の状態。
#[derive(Debug, Default)]
pub struct PipeSpin {
    /// それまでに転送した量。
    copied: u64,
    /// 残りの、待たずに眠る回数。
    skip: u32,
    /// 最後に待つのをやめたときの `skip`。
    last_skip: u32,
}

impl PipeSpin {
    /// `call` を、必要なら眠らずに待ってから呼び、その結果を返す。
    ///
    /// `call` は、`splice` などのシステムコールに引数のフラグを付けて 1 回呼び、戻り値をそのまま返すこと。
    /// `len` は `call` が転送しようとする長さ。`errno` は最後の `call` のものになる。
    ///
    /// 眠りうる呼び出し (フラグが 0) の直前に `interrupted` を呼び、真なら呼び出さずに `None` を返す。
    /// シグナルを `EINTR` で知る呼び出し側が、それまでに届いたシグナルを見落として眠るのを防ぐ。
    #[inline]
    pub fn run(
        &mut self,
        len: usize,
        interrupted: impl Fn() -> bool,
        mut call: impl FnMut(libc::c_uint) -> isize,
    ) -> Option<isize> {
        let polled = if self.copied < START {
            None
        } else if self.skip > 0 {
            self.skip -= 1;
            None
        } else {
            self.poll(len, &mut call)
        };
        let n = match polled {
            Some(n) => n,
            None if interrupted() => return None,
            None => call(0),
        };
        self.copied = self.copied.saturating_add(u64::try_from(n).unwrap_or(0));
        Some(n)
    }

    /// 眠らずに待ちながら試す。時間内に進まなければ `None` を返す。
    fn poll(&mut self, len: usize, mut call: impl FnMut(libc::c_uint) -> isize) -> Option<isize> {
        let n = call(libc::SPLICE_F_NONBLOCK);
        if !would_block(n) {
            return Some(n);
        }
        let start = Instant::now();
        let mut next = PAUSE;
        while next <= SPIN {
            while start.elapsed() < next {
                std::hint::spin_loop();
            }
            let n = call(libc::SPLICE_F_NONBLOCK);
            if !would_block(n) {
                // 要求した分をすべて転送できたなら、少なくても相手は遅くない
                if usize::try_from(n).is_ok_and(|n| 0 < n && n < SMALL.min(len)) {
                    self.back_off();
                } else {
                    self.last_skip = 0;
                }
                return Some(n);
            }
            next = start.elapsed() + PAUSE;
        }
        self.back_off();
        None
    }

    /// 次に待つまでの回数を増やす。
    fn back_off(&mut self) {
        self.last_skip = (self.last_skip * 2 + 1).min(MAX_SKIP);
        self.skip = self.last_skip;
    }
}

fn would_block(n: isize) -> bool {
    n < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EAGAIN)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// `EAGAIN` で失敗したシステムコールの代わり。
    fn eagain() -> isize {
        // SAFETY: このスレッドの errno への有効なポインタ。
        unsafe { *libc::__errno_location() = libc::EAGAIN };
        -1
    }

    /// 短い待ちを使い始めた状態。
    fn started() -> PipeSpin {
        let mut spin = PipeSpin::default();
        let first = spin.run(
            SMALL,
            || false,
            |flags| if flags == 0 { START as isize } else { -9 },
        );
        assert_eq!(first, Some(START as isize));
        spin
    }

    /// いつも `EAGAIN` になる相手に `calls` 回転送したときの、眠らない呼び出しの数。
    fn stalled(spin: &mut PipeSpin, calls: usize) -> usize {
        let polls = Cell::new(0);
        for _ in 0..calls {
            let n = spin.run(
                SMALL,
                || false,
                |flags| {
                    if flags == 0 {
                        return SMALL as isize;
                    }
                    polls.set(polls.get() + 1);
                    eagain()
                },
            );
            assert_eq!(n, Some(SMALL as isize));
        }
        polls.get()
    }

    #[test]
    fn small_transfers_do_not_poll() {
        let mut spin = PipeSpin::default();
        assert_eq!(stalled(&mut spin, START as usize / SMALL), 0);
        assert!(stalled(&mut spin, 1) >= 2);
    }

    #[test]
    fn waits_without_sleeping_for_a_fast_peer() {
        let mut spin = started();
        for _ in 0..1000 {
            let tries = Cell::new(0);
            let n = spin.run(
                SMALL,
                || false,
                |flags| {
                    assert_eq!(flags, libc::SPLICE_F_NONBLOCK);
                    tries.set(tries.get() + 1);
                    if tries.get() == 1 {
                        eagain()
                    } else {
                        SMALL as isize
                    }
                },
            );
            assert_eq!((n, tries.get()), (Some(SMALL as isize), 2));
        }
    }

    /// 進まない相手を待つ頻度は下がっていく。
    #[test]
    fn backs_off_from_a_slow_peer() {
        let mut spin = started();
        stalled(
            &mut spin,
            1 + 1 + 1 + 3 + 1 + 7 + 1 + 15 + 1 + 31 + 1 + 63 + 1 + 127,
        );
        // 1 回だけ待ち、続く 255 回はすぐに眠る
        let polls = stalled(&mut spin, 256);
        assert!((2..=6).contains(&polls), "{polls}");
        assert_eq!(spin.skip, 0);
    }

    /// 待っても少しずつしか進まない相手も同じ。
    #[test]
    fn backs_off_from_a_dripping_peer() {
        let mut spin = started();
        let mut slept = 0;
        for i in 0..100 {
            let mut polled = false;
            spin.run(
                SMALL,
                || false,
                |flags| {
                    if flags == 0 {
                        slept += 1;
                    } else if !polled {
                        polled = true;
                        return eagain();
                    }
                    4096
                },
            );
            assert!(i == 0 || slept > 0);
        }
        assert!(slept > 90, "{slept}");
    }

    /// 要求した長さが短いだけなら、待つ頻度を下げない。
    #[test]
    fn short_requests_do_not_back_off() {
        let mut spin = started();
        for _ in 0..100 {
            let mut polled = false;
            let n = spin.run(
                100,
                || false,
                |flags| {
                    assert_eq!(flags, libc::SPLICE_F_NONBLOCK);
                    if polled {
                        return 100;
                    }
                    polled = true;
                    eagain()
                },
            );
            assert_eq!(n, Some(100));
        }
    }

    /// 使い始める前、眠らずに待った後、待たない間のどれでも、眠りうる呼び出しの前に確かめる。
    #[test]
    fn interruption_is_checked_before_sleeping() {
        let interrupted = |spin: &mut PipeSpin| {
            let polls = Cell::new(0);
            let n = spin.run(
                SMALL,
                || true,
                |flags| {
                    assert_ne!(flags, 0);
                    polls.set(polls.get() + 1);
                    eagain()
                },
            );
            assert_eq!(n, None);
            polls.get()
        };
        assert_eq!(interrupted(&mut PipeSpin::default()), 0);
        let mut spin = started();
        assert!(interrupted(&mut spin) >= 2);
        assert_eq!(spin.skip, 1);
        assert_eq!(interrupted(&mut spin), 0);
    }

    /// `EAGAIN` 以外のエラーと入力の終わりは、そのまま返す。
    #[test]
    fn other_results_are_returned_as_is() {
        let mut spin = started();
        assert_eq!(spin.run(SMALL, || false, |_| 0), Some(0));
        let n = spin.run(
            SMALL,
            || false,
            |_| {
                // SAFETY: このスレッドの errno への有効なポインタ。
                unsafe { *libc::__errno_location() = libc::EPIPE };
                -1
            },
        );
        assert_eq!(n, Some(-1));
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::EPIPE)
        );
    }
}
