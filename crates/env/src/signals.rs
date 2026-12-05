//! シグナル名と番号の変換 (gnulib の `sig2str`・`str2sig` と coreutils の `operand2sig`) と、
//! `--default-signal` などで指定されたシグナルの集合。
//!
//! 名前の表は gnulib の `numname_table` と同じ並び (同じ番号に複数の名前があれば先の名前を使う)。
//! 番号はターゲットごとに固定 (Linux は x86・ARM で共通の番号)。

/// gnulib の `SIGNUM_BOUND` (シグナル番号の上限)。
#[cfg(target_os = "linux")]
pub const SIGNUM_BOUND: usize = 64;
#[cfg(target_vendor = "apple")]
pub const SIGNUM_BOUND: usize = 31;
#[cfg(windows)]
pub const SIGNUM_BOUND: usize = 22;
#[cfg(not(any(target_os = "linux", target_vendor = "apple", windows)))]
pub const SIGNUM_BOUND: usize = 31;

/// (番号, 名前)。先に書いた名前を優先する。最後の `EXIT` (0) は bash 等の名残。
#[cfg(target_os = "linux")]
const NUMNAME: &[(usize, &str)] = &[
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

#[cfg(not(any(target_os = "linux", windows)))]
const NUMNAME: &[(usize, &str)] = &[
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

/// MSVC の `signal.h` の番号。
#[cfg(windows)]
const NUMNAME: &[(usize, &str)] = &[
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
fn rt_range() -> Option<(usize, usize)> {
    let (min, max) = (libc::SIGRTMIN(), libc::SIGRTMAX());
    Some((usize::try_from(min).ok()?, usize::try_from(max).ok()?))
}

#[cfg(not(target_os = "linux"))]
fn rt_range() -> Option<(usize, usize)> {
    None
}

/// 番号をシグナル名 (`SIG` を除く) にする (gnulib の `sig2str`)。名前が無ければ `None`。
pub fn sig2str(signum: usize) -> Option<String> {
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
    Some(match signum.cmp(&base) {
        std::cmp::Ordering::Equal => name.to_owned(),
        std::cmp::Ordering::Greater => format!("{name}+{}", signum - base),
        std::cmp::Ordering::Less => format!("{name}-{}", base - signum),
    })
}

/// C の `strtol (s, &end, 10)` で `s` 全体を読めたときの値 (範囲外は飽和させる)。
/// 先頭の空白と符号を受け付ける。数字が無い・後ろに余りがあれば `None`。
fn strtol_whole(s: &[u8]) -> Option<i128> {
    let mut i = 0;
    while i < s.len() && fsh_common::ctype::is_space(s[i]) {
        i += 1;
    }
    let negative = match s.get(i) {
        Some(b'-') => {
            i += 1;
            true
        }
        Some(b'+') => {
            i += 1;
            false
        }
        _ => false,
    };
    let digits = s[i..].iter().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 || i + digits != s.len() {
        return None;
    }
    let mut n: i128 = 0;
    for &b in &s[i..] {
        n = n.saturating_mul(10).saturating_add(i128::from(b - b'0'));
    }
    Some(if negative { -n } else { n })
}

/// シグナル名 (大文字、`SIG` を除く) か番号を番号にする (gnulib の `str2signum`)。
fn str2signum(name: &[u8]) -> Option<usize> {
    if name.first().is_some_and(u8::is_ascii_digit) {
        let n = strtol_whole(name)?;
        return usize::try_from(n).ok().filter(|&n| n <= SIGNUM_BOUND);
    }
    if let Some(&(n, _)) = NUMNAME.iter().find(|&&(_, s)| s.as_bytes() == name) {
        return Some(n);
    }
    let (min, max) = rt_range()?;
    let (min, max) = (min as i128, max as i128);
    if let Some(rest) = name.strip_prefix(b"RTMIN") {
        if min > 0 {
            let n = strtol_whole(rest).or_else(|| rest.is_empty().then_some(0))?;
            if 0 <= n && n <= max - min {
                return usize::try_from(min + n).ok();
            }
        }
    } else if let Some(rest) = name.strip_prefix(b"RTMAX") {
        if max > 0 {
            let n = strtol_whole(rest).or_else(|| rest.is_empty().then_some(0))?;
            if min - max <= n && n <= 0 {
                return usize::try_from(max + n).ok();
            }
        }
    }
    None
}

/// `--default-signal=SIG` などの 1 つの SIG を番号にする (coreutils の `operand2sig`)。
/// 名前は大文字・小文字を区別せず、`SIG` を付けてもよい。番号は (シェルの `$?` の値を
/// 想定して) 0x7F (255 以上なら 0xFF) で切り詰める。`EXIT` (0) と不正な値は `None`
/// (env は `'X': invalid signal` のエラーにする)。
pub fn operand2sig(operand: &[u8]) -> Option<usize> {
    let signum = if operand.first().is_some_and(u8::is_ascii_digit) {
        // ここでは先頭が数字なので空白・符号は来ない。int に収まらなければ不正
        let n = strtol_whole(operand)?;
        let n = i32::try_from(n).ok()?;
        let n = n & if n >= 0xFF { 0xFF } else { 0x7F };
        usize::try_from(n).ok()?
    } else {
        let upper = operand.to_ascii_uppercase();
        str2signum(&upper).or_else(|| upper.strip_prefix(b"SIG").and_then(str2signum))?
    };
    (signum != 0 && sig2str(signum).is_some()).then_some(signum)
}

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
    rt_range().is_some_and(|(min, _)| (32..min).contains(&signum))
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
        let signum = operand2sig(sig).ok_or_else(|| InvalidSignal(sig.to_vec()))?;
        f(signum);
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
                if sig2str(i).is_some() {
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

    #[test]
    fn names_and_numbers() {
        assert_eq!(
            operand2sig(b"PIPE"),
            operand2sig(b"13").filter(|_| cfg!(unix))
        );
        assert_eq!(operand2sig(b"sigInt"), Some(2));
        assert_eq!(operand2sig(b"INT"), Some(2));
        assert_eq!(operand2sig(b"0"), None);
        assert_eq!(operand2sig(b"EXIT"), None);
        assert_eq!(operand2sig(b"FOO"), None);
        assert_eq!(operand2sig(b""), None);
        assert_eq!(operand2sig(b"2x"), None);
        assert_eq!(operand2sig(b"99999999999999999999"), None);
        // シェルの $? を想定した切り詰め (129 → 1)
        assert_eq!(operand2sig(b"130"), Some(2));
        assert_eq!(operand2sig(b"258"), Some(2));
        assert_eq!(sig2str(2).as_deref(), Some("INT"));
        assert_eq!(sig2str(0).as_deref(), Some("EXIT"));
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
        assert_eq!(operand2sig(b"rtmin+2"), Some(min + 2));
        assert_eq!(operand2sig(b"SIGRTMAX-1"), Some(max - 1));
        assert_eq!(operand2sig(b"RTMIN-1"), None);
        assert_eq!(operand2sig(b"RTMIN "), None);
        assert_eq!(operand2sig(b"RTMIN 1"), Some(min + 1));
        assert!(!SigSet::full().contains(32));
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
        let mut s = Signals::default();
        s.block(Some(b""), true).unwrap();
        assert!(s.mask_changed);
        s.block(None, true).unwrap();
        s.block(Some(b"INT"), false).unwrap();
        assert!(!s.block.contains(2) && s.unblock.contains(2) && s.block.contains(15));
    }
}
