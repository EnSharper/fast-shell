//! `--default-signal`・`--ignore-signal`・`--block-signal` で指定されたシグナルの集合。
//!
//! シグナル名と番号の変換 (`operand2sig` 等) は [`fsh_common::signal`] を使う。

use fsh_common::signal::{operand2sig, sig2str};

/// シグナル番号の上限 ([`fsh_common::signal::SIGNUM_BOUND`]。添字に使うため `usize`)。
pub const SIGNUM_BOUND: usize = fsh_common::signal::SIGNUM_BOUND as usize;

/// シグナルの処理の変更 (GNU の `enum SIGNAL_MODE`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Unchanged,
    /// SIG_DFL にする。
    Default,
    /// SIG_DFL にする (`sigaction` の失敗は無視する)。
    DefaultNoErr,
    /// SIG_IGN にする。
    Ignore,
    /// SIG_IGN にする (`sigaction` の失敗は無視する)。
    IgnoreNoErr,
}

/// シグナルの集合 (番号 1..=[`SIGNUM_BOUND`])。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SigSet(u128);

impl SigSet {
    /// glibc の `sigfillset` と同じく、すべてのシグナル (glibc が内部で使う 32・33 を除く)。
    pub fn full() -> Self {
        let mut set = SigSet(0);
        for i in 1..=SIGNUM_BOUND {
            if !is_internal(i) {
                set.add(i);
            }
        }
        set
    }

    pub fn add(&mut self, signum: usize) {
        self.0 |= 1 << signum;
    }

    pub fn remove(&mut self, signum: usize) {
        self.0 &= !(1 << signum);
    }

    #[cfg_attr(
        all(windows, not(test)),
        expect(dead_code, reason = "Windows ではシグナルのマスクを変更しない")
    )]
    pub fn contains(self, signum: usize) -> bool {
        self.0 & (1 << signum) != 0
    }
}

/// glibc (NPTL) が内部で使うシグナル (`SIGCANCEL`・`SIGSETXID`)。
#[cfg(target_os = "linux")]
fn is_internal(signum: usize) -> bool {
    (32..libc::SIGRTMIN() as usize).contains(&signum)
}

#[cfg(not(target_os = "linux"))]
fn is_internal(_signum: usize) -> bool {
    false
}

/// シグナルについての指定 (`--default-signal`・`--ignore-signal`・`--block-signal`)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signals {
    /// 番号ごとの処理の変更 (添字 0 は使わない)。
    pub modes: Vec<Mode>,
    /// ブロックするシグナル。
    pub block: SigSet,
    /// ブロックを解除するシグナル。
    pub unblock: SigSet,
    /// シグナルマスクを変更するか。
    pub mask_changed: bool,
}

impl Default for Signals {
    fn default() -> Self {
        Signals {
            modes: vec![Mode::Unchanged; SIGNUM_BOUND + 1],
            block: SigSet::default(),
            unblock: SigSet::default(),
            mask_changed: false,
        }
    }
}

/// 不正な SIG。値はエラーメッセージに表示する SIG。
#[derive(Debug, PartialEq, Eq)]
pub struct InvalidSignal(pub Vec<u8>);

/// `,` で区切った SIG を順に番号にする (C の `strtok` と同じく空の要素は読み飛ばす)。
fn for_each_signal(arg: &[u8], mut f: impl FnMut(usize)) -> Result<(), InvalidSignal> {
    for sig in arg.split(|&b| b == b',').filter(|s| !s.is_empty()) {
        // GNU と同じく、operand2sig が受け付ける 0 (EXIT) も不正として拒否する
        let signum = operand2sig(sig)
            .filter(|&n| n != 0)
            .ok_or_else(|| InvalidSignal(sig.to_vec()))?;
        // ここでの signum は 1..=SIGNUM_BOUND
        f(signum as usize);
    }
    Ok(())
}

impl Signals {
    /// `--default-signal[=SIG]` (`set_default`) と `--ignore-signal[=SIG]` の処理の変更
    /// (GNU の `parse_signal_action_params`)。
    pub fn action(&mut self, arg: Option<&[u8]>, set_default: bool) -> Result<(), InvalidSignal> {
        let Some(arg) = arg else {
            // SIGKILL など変更できないシグナルがあるため、失敗を無視する
            let mode = if set_default {
                Mode::DefaultNoErr
            } else {
                Mode::IgnoreNoErr
            };
            for (i, m) in self.modes.iter_mut().enumerate().skip(1) {
                if sig2str(i as i32).is_some() {
                    *m = mode;
                }
            }
            return Ok(());
        };
        let mode = if set_default {
            Mode::Default
        } else {
            Mode::Ignore
        };
        for_each_signal(arg, |signum| self.modes[signum] = mode)
    }

    /// `--block-signal[=SIG]` (`block`) と、`--default-signal[=SIG]` によるブロックの解除
    /// (GNU の `parse_block_signal_params`)。
    pub fn block(&mut self, arg: Option<&[u8]>, block: bool) -> Result<(), InvalidSignal> {
        let Some(arg) = arg else {
            let (fill, empty) = if block {
                (&mut self.block, &mut self.unblock)
            } else {
                (&mut self.unblock, &mut self.block)
            };
            *fill = SigSet::full();
            *empty = SigSet::default();
            self.mask_changed = true;
            return Ok(());
        };
        if !self.mask_changed {
            self.block = SigSet::default();
            self.unblock = SigSet::default();
        }
        self.mask_changed = true;
        for_each_signal(arg, |signum| {
            if block {
                self.block.add(signum);
                self.unblock.remove(signum);
            } else {
                self.unblock.add(signum);
                self.block.remove(signum);
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn full_set_skips_internal_signals() {
        assert!(!SigSet::full().contains(32));
        assert!(!SigSet::full().contains(33));
        assert!(SigSet::full().contains(31));
        assert!(SigSet::full().contains(64));
    }

    #[test]
    fn signal_lists() {
        let mut s = Signals::default();
        assert_eq!(s.action(Some(b",INT,,TERM,"), true), Ok(()));
        assert_eq!((s.modes[2], s.modes[15]), (Mode::Default, Mode::Default));
        assert_eq!(
            s.action(Some(b"INT,bad"), false),
            Err(InvalidSignal(b"bad".to_vec()))
        );
        assert_eq!(s.modes[2], Mode::Ignore);
        // 0 (EXIT) は拒否する (GNU の env と同じ)
        for zero in [&b"0"[..], b"EXIT", b"sigexit", b"128", b"256"] {
            assert_eq!(
                s.action(Some(zero), true),
                Err(InvalidSignal(zero.to_vec()))
            );
            assert_eq!(s.block(Some(zero), true), Err(InvalidSignal(zero.to_vec())));
        }
        let mut s = Signals::default();
        s.action(None, false).unwrap();
        assert_eq!(
            (s.modes[0], s.modes[2]),
            (Mode::Unchanged, Mode::IgnoreNoErr)
        );
        let mut s = Signals::default();
        s.block(Some(b""), true).unwrap();
        assert!(s.mask_changed);
        s.block(None, true).unwrap();
        s.block(Some(b"INT"), false).unwrap();
        assert!(!s.block.contains(2) && s.unblock.contains(2) && s.block.contains(15));
    }
}
