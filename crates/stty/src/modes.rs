//! 設定の名前の表と、設定を termios に反映する処理 (GNU coreutils 9.4 の stty.c の
//! `mode_info`・`control_info`・`speeds`・`set_mode`・`sane_mode` と同じ)。
//!
//! 表の中身はプラットフォームの termios にあるフラグによって変わる (GNU の `#ifdef` と同じ)。
//! Linux と Windows (Linux と同じ定義で模倣する) は同じ表、macOS は `cmspar`・`iuclc`・
//! `olcuc`・`xcase`・`lcase`・`line` 等が無く、`dsusp`・`status` があり、`extproc` は
//! `TIOCEXT` の ioctl で設定する。

use crate::sys::*;

/// 設定が termios のどのメンバーを使うか。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModeType {
    Control,
    Input,
    Output,
    Local,
    Combination,
}

/// `sane` で立てる。
pub const SANE_SET: u8 = 1;
/// `sane` で下ろす。
pub const SANE_UNSET: u8 = 2;
/// 先頭に `-` を付けて下ろせる。
pub const REV: u8 = 4;
/// 表示しない。
pub const OMIT: u8 = 8;
/// tcsetattr で設定しない (macOS の `extproc`)。
pub const NO_SETATTR: u8 = 16;

/// 各フラグの設定。
pub struct ModeInfo {
    pub name: &'static str,
    pub ty: ModeType,
    pub flags: u8,
    /// 立てるビット。
    pub bits: Tcflag,
    /// あわせて下ろすビット。
    pub mask: Tcflag,
}

const fn m(name: &'static str, ty: ModeType, flags: u8, bits: Tcflag, mask: Tcflag) -> ModeInfo {
    ModeInfo {
        name,
        ty,
        flags,
        bits,
        mask,
    }
}

use ModeType::{Combination as Comb, Control as Ctl, Input as In, Local as Loc, Output as Out};

/// GNU の `mode_info` と同じ並び (表示の順序になる)。
pub static MODE_INFO: &[ModeInfo] = &[
    m("parenb", Ctl, REV, PARENB, 0),
    m("parodd", Ctl, REV, PARODD, 0),
    #[cfg(not(target_vendor = "apple"))]
    m("cmspar", Ctl, REV, CMSPAR, 0),
    m("cs5", Ctl, 0, CS5, CSIZE),
    m("cs6", Ctl, 0, CS6, CSIZE),
    m("cs7", Ctl, 0, CS7, CSIZE),
    m("cs8", Ctl, 0, CS8, CSIZE),
    m("hupcl", Ctl, REV, HUPCL, 0),
    m("hup", Ctl, REV | OMIT, HUPCL, 0),
    m("cstopb", Ctl, REV, CSTOPB, 0),
    m("cread", Ctl, SANE_SET | REV, CREAD, 0),
    m("clocal", Ctl, REV, CLOCAL, 0),
    m("crtscts", Ctl, REV, CRTSCTS, 0),
    m("ignbrk", In, SANE_UNSET | REV, IGNBRK, 0),
    m("brkint", In, SANE_SET | REV, BRKINT, 0),
    m("ignpar", In, REV, IGNPAR, 0),
    m("parmrk", In, REV, PARMRK, 0),
    m("inpck", In, REV, INPCK, 0),
    m("istrip", In, REV, ISTRIP, 0),
    m("inlcr", In, SANE_UNSET | REV, INLCR, 0),
    m("igncr", In, SANE_UNSET | REV, IGNCR, 0),
    m("icrnl", In, SANE_SET | REV, ICRNL, 0),
    m("ixon", In, REV, IXON, 0),
    m("ixoff", In, SANE_UNSET | REV, IXOFF, 0),
    m("tandem", In, REV | OMIT, IXOFF, 0),
    #[cfg(not(target_vendor = "apple"))]
    m("iuclc", In, SANE_UNSET | REV, IUCLC, 0),
    m("ixany", In, SANE_UNSET | REV, IXANY, 0),
    m("imaxbel", In, SANE_SET | REV, IMAXBEL, 0),
    m("iutf8", In, SANE_UNSET | REV, IUTF8, 0),
    m("opost", Out, SANE_SET | REV, OPOST, 0),
    #[cfg(not(target_vendor = "apple"))]
    m("olcuc", Out, SANE_UNSET | REV, OLCUC, 0),
    m("ocrnl", Out, SANE_UNSET | REV, OCRNL, 0),
    m("onlcr", Out, SANE_SET | REV, ONLCR, 0),
    m("onocr", Out, SANE_UNSET | REV, ONOCR, 0),
    m("onlret", Out, SANE_UNSET | REV, ONLRET, 0),
    m("ofill", Out, SANE_UNSET | REV, OFILL, 0),
    m("ofdel", Out, SANE_UNSET | REV, OFDEL, 0),
    m("nl1", Out, SANE_UNSET, NL1, NLDLY),
    m("nl0", Out, SANE_SET, NL0, NLDLY),
    m("cr3", Out, SANE_UNSET, CR3, CRDLY),
    m("cr2", Out, SANE_UNSET, CR2, CRDLY),
    m("cr1", Out, SANE_UNSET, CR1, CRDLY),
    m("cr0", Out, SANE_SET, CR0, CRDLY),
    m("tab3", Out, SANE_UNSET, TAB3, TABDLY),
    m("tab2", Out, SANE_UNSET, TAB2, TABDLY),
    m("tab1", Out, SANE_UNSET, TAB1, TABDLY),
    m("tab0", Out, SANE_SET, TAB0, TABDLY),
    m("bs1", Out, SANE_UNSET, BS1, BSDLY),
    m("bs0", Out, SANE_SET, BS0, BSDLY),
    m("vt1", Out, SANE_UNSET, VT1, VTDLY),
    m("vt0", Out, SANE_SET, VT0, VTDLY),
    m("ff1", Out, SANE_UNSET, FF1, FFDLY),
    m("ff0", Out, SANE_SET, FF0, FFDLY),
    m("isig", Loc, SANE_SET | REV, ISIG, 0),
    m("icanon", Loc, SANE_SET | REV, ICANON, 0),
    m("iexten", Loc, SANE_SET | REV, IEXTEN, 0),
    m("echo", Loc, SANE_SET | REV, ECHO, 0),
    m("echoe", Loc, SANE_SET | REV, ECHOE, 0),
    m("crterase", Loc, REV | OMIT, ECHOE, 0),
    m("echok", Loc, SANE_SET | REV, ECHOK, 0),
    m("echonl", Loc, SANE_UNSET | REV, ECHONL, 0),
    m("noflsh", Loc, SANE_UNSET | REV, NOFLSH, 0),
    #[cfg(not(target_vendor = "apple"))]
    m("xcase", Loc, SANE_UNSET | REV, XCASE, 0),
    m("tostop", Loc, SANE_UNSET | REV, TOSTOP, 0),
    m("echoprt", Loc, SANE_UNSET | REV, ECHOPRT, 0),
    m("prterase", Loc, REV | OMIT, ECHOPRT, 0),
    m("echoctl", Loc, SANE_SET | REV, ECHOCTL, 0),
    m("ctlecho", Loc, REV | OMIT, ECHOCTL, 0),
    m("echoke", Loc, SANE_SET | REV, ECHOKE, 0),
    m("crtkill", Loc, REV | OMIT, ECHOKE, 0),
    m("flusho", Loc, SANE_UNSET | REV, FLUSHO, 0),
    #[cfg(target_vendor = "apple")]
    m("extproc", Loc, SANE_UNSET | REV | NO_SETATTR, EXTPROC, 0),
    #[cfg(not(target_vendor = "apple"))]
    m("extproc", Loc, SANE_UNSET | REV, EXTPROC, 0),
    m("evenp", Comb, REV | OMIT, 0, 0),
    m("parity", Comb, REV | OMIT, 0, 0),
    m("oddp", Comb, REV | OMIT, 0, 0),
    m("nl", Comb, REV | OMIT, 0, 0),
    m("ek", Comb, OMIT, 0, 0),
    m("sane", Comb, OMIT, 0, 0),
    m("cooked", Comb, REV | OMIT, 0, 0),
    m("raw", Comb, REV | OMIT, 0, 0),
    m("pass8", Comb, REV | OMIT, 0, 0),
    m("litout", Comb, REV | OMIT, 0, 0),
    m("cbreak", Comb, REV | OMIT, 0, 0),
    m("decctlq", Comb, REV | OMIT, 0, 0),
    m("tabs", Comb, REV | OMIT, 0, 0),
    #[cfg(not(target_vendor = "apple"))]
    m("lcase", Comb, REV | OMIT, 0, 0),
    #[cfg(not(target_vendor = "apple"))]
    m("LCASE", Comb, REV | OMIT, 0, 0),
    m("crt", Comb, OMIT, 0, 0),
    m("dec", Comb, OMIT, 0, 0),
];

/// 制御文字の設定。
pub struct ControlInfo {
    pub name: &'static str,
    /// `sane` で設定する値。
    pub saneval: cc_t,
    /// `c_cc` の添字。
    pub offset: usize,
}

const fn c(name: &'static str, saneval: cc_t, offset: usize) -> ControlInfo {
    ControlInfo {
        name,
        saneval,
        offset,
    }
}

/// `Control (c)`。
const fn ctrl(ch: u8) -> cc_t {
    ch & 0x1f
}

/// GNU の `control_info` と同じ並び。`min` と `time` は最後に置く (表示の処理が前提にしている)。
pub static CONTROL_INFO: &[ControlInfo] = &[
    c("intr", ctrl(b'c'), VINTR),
    c("quit", 28, VQUIT),
    c("erase", 127, VERASE),
    c("kill", ctrl(b'u'), VKILL),
    c("eof", ctrl(b'd'), VEOF),
    c("eol", POSIX_VDISABLE, VEOL),
    c("eol2", POSIX_VDISABLE, VEOL2),
    #[cfg(not(target_vendor = "apple"))]
    c("swtch", POSIX_VDISABLE, VSWTC),
    // macOS には VSWTCH が無く、GNU は VSUSP (既定値は CSUSP) で代用する
    #[cfg(target_vendor = "apple")]
    c("swtch", ctrl(b'z'), VSUSP),
    c("start", ctrl(b'q'), VSTART),
    c("stop", ctrl(b's'), VSTOP),
    c("susp", ctrl(b'z'), VSUSP),
    #[cfg(target_vendor = "apple")]
    c("dsusp", ctrl(b'y'), VDSUSP),
    c("rprnt", ctrl(b'r'), VREPRINT),
    c("werase", ctrl(b'w'), VWERASE),
    c("lnext", ctrl(b'v'), VLNEXT),
    c("flush", ctrl(b'o'), VDISCARD),
    c("discard", ctrl(b'o'), VDISCARD),
    #[cfg(target_vendor = "apple")]
    c("status", ctrl(b't'), VSTATUS),
    c("min", 1, VMIN),
    c("time", 0, VTIME),
];

/// 表示で飛ばす制御文字か (`flush` は `discard` の古い名前、`swtch` が `susp` と同じ位置なら
/// 両方は表示しない)。
pub fn hidden_control(info: &ControlInfo) -> bool {
    info.name == "flush" || (info.name == "swtch" && info.offset == VSUSP)
}

/// 速度の名前と値。
pub struct SpeedMap {
    pub string: &'static str,
    pub speed: Speed,
    pub value: u64,
}

const fn s(string: &'static str, speed: Speed, value: u64) -> SpeedMap {
    SpeedMap {
        string,
        speed,
        value,
    }
}

/// GNU の `speeds` と同じ並び。
pub static SPEEDS: &[SpeedMap] = &[
    s("0", B0, 0),
    s("50", B50, 50),
    s("75", B75, 75),
    s("110", B110, 110),
    s("134", B134, 134),
    s("134.5", B134, 134),
    s("150", B150, 150),
    s("200", B200, 200),
    s("300", B300, 300),
    s("600", B600, 600),
    s("1200", B1200, 1200),
    s("1800", B1800, 1800),
    s("2400", B2400, 2400),
    s("4800", B4800, 4800),
    s("9600", B9600, 9600),
    s("19200", B19200, 19200),
    s("38400", B38400, 38400),
    s("exta", B19200, 19200),
    s("extb", B38400, 38400),
    s("57600", B57600, 57600),
    s("115200", B115200, 115200),
    s("230400", B230400, 230400),
    #[cfg(not(target_vendor = "apple"))]
    s("460800", B460800, 460800),
    #[cfg(not(target_vendor = "apple"))]
    s("500000", B500000, 500000),
    #[cfg(not(target_vendor = "apple"))]
    s("576000", B576000, 576000),
    #[cfg(not(target_vendor = "apple"))]
    s("921600", B921600, 921600),
    #[cfg(not(target_vendor = "apple"))]
    s("1000000", B1000000, 1000000),
    #[cfg(not(target_vendor = "apple"))]
    s("1152000", B1152000, 1152000),
    #[cfg(not(target_vendor = "apple"))]
    s("1500000", B1500000, 1500000),
    #[cfg(not(target_vendor = "apple"))]
    s("2000000", B2000000, 2000000),
    #[cfg(not(target_vendor = "apple"))]
    s("2500000", B2500000, 2500000),
    #[cfg(not(target_vendor = "apple"))]
    s("3000000", B3000000, 3000000),
    #[cfg(not(target_vendor = "apple"))]
    s("3500000", B3500000, 3500000),
    #[cfg(not(target_vendor = "apple"))]
    s("4000000", B4000000, 4000000),
];

/// 速度の名前から値 (`string_to_baud`)。
pub fn string_to_baud(arg: &[u8]) -> Option<Speed> {
    SPEEDS
        .iter()
        .find(|s| s.string.as_bytes() == arg)
        .map(|s| s.speed)
}

/// 速度の値からボーの数 (`baud_to_value`)。表に無ければ 0。
pub fn baud_to_value(speed: Speed) -> u64 {
    SPEEDS
        .iter()
        .find(|s| s.speed == speed)
        .map_or(0, |s| s.value)
}

/// 設定の種類に対応する termios のメンバー。組み合わせの設定は `None`。
pub fn mode_type_flag(ty: ModeType, mode: &mut Termios) -> Option<&mut Tcflag> {
    match ty {
        ModeType::Control => Some(&mut mode.c_cflag),
        ModeType::Input => Some(&mut mode.c_iflag),
        ModeType::Output => Some(&mut mode.c_oflag),
        ModeType::Local => Some(&mut mode.c_lflag),
        ModeType::Combination => None,
    }
}

/// 設定を反映する。`-` を付けられない設定に `-` が付いていれば偽。
pub fn set_mode(info: &ModeInfo, reversed: bool, mode: &mut Termios) -> bool {
    if reversed && info.flags & REV == 0 {
        return false;
    }
    if let Some(bits) = mode_type_flag(info.ty, mode) {
        if reversed {
            *bits &= !info.mask & !info.bits;
        } else {
            *bits = (*bits & !info.mask) | info.bits;
        }
        return true;
    }
    set_combination(info.name, reversed, mode);
    true
}

/// 組み合わせの設定を反映する。
fn set_combination(name: &str, reversed: bool, mode: &mut Termios) {
    match name {
        "evenp" | "parity" => {
            mode.c_cflag = if reversed {
                (mode.c_cflag & !PARENB & !CSIZE) | CS8
            } else {
                (mode.c_cflag & !PARODD & !CSIZE) | PARENB | CS7
            };
        }
        "oddp" => {
            mode.c_cflag = if reversed {
                (mode.c_cflag & !PARENB & !CSIZE) | CS8
            } else {
                (mode.c_cflag & !CSIZE) | CS7 | PARODD | PARENB
            };
        }
        "nl" => {
            if reversed {
                mode.c_iflag = (mode.c_iflag | ICRNL) & !INLCR & !IGNCR;
                mode.c_oflag = (mode.c_oflag | ONLCR) & !OCRNL & !ONLRET;
            } else {
                mode.c_iflag &= !ICRNL;
                mode.c_oflag &= !ONLCR;
            }
        }
        "ek" => {
            mode.c_cc[VERASE] = 127;
            mode.c_cc[VKILL] = ctrl(b'u');
        }
        "sane" => sane_mode(mode),
        "cbreak" => {
            if reversed {
                mode.c_lflag |= ICANON;
            } else {
                mode.c_lflag &= !ICANON;
            }
        }
        "pass8" => {
            if reversed {
                mode.c_cflag = (mode.c_cflag & !CSIZE) | CS7 | PARENB;
                mode.c_iflag |= ISTRIP;
            } else {
                mode.c_cflag = (mode.c_cflag & !PARENB & !CSIZE) | CS8;
                mode.c_iflag &= !ISTRIP;
            }
        }
        "litout" => {
            if reversed {
                mode.c_cflag = (mode.c_cflag & !CSIZE) | CS7 | PARENB;
                mode.c_iflag |= ISTRIP;
                mode.c_oflag |= OPOST;
            } else {
                mode.c_cflag = (mode.c_cflag & !PARENB & !CSIZE) | CS8;
                mode.c_iflag &= !ISTRIP;
                mode.c_oflag &= !OPOST;
            }
        }
        "raw" | "cooked" => {
            // VMIN と VEOF、VTIME と VEOL は対応するどのプラットフォームでも別の位置なので、
            // GNU の `#if VMIN == VEOF` 等の処理は要らない
            if (name == "raw") == reversed {
                // cooked
                mode.c_iflag |= BRKINT | IGNPAR | ISTRIP | ICRNL | IXON;
                mode.c_oflag |= OPOST;
                mode.c_lflag |= ISIG | ICANON;
            } else {
                // raw
                mode.c_iflag = 0;
                mode.c_oflag &= !OPOST;
                #[cfg(not(target_vendor = "apple"))]
                let lflags = ISIG | ICANON | XCASE;
                #[cfg(target_vendor = "apple")]
                let lflags = ISIG | ICANON;
                mode.c_lflag &= !lflags;
                mode.c_cc[VMIN] = 1;
                mode.c_cc[VTIME] = 0;
            }
        }
        "decctlq" => {
            if reversed {
                mode.c_iflag |= IXANY;
            } else {
                mode.c_iflag &= !IXANY;
            }
        }
        "tabs" => {
            mode.c_oflag = (mode.c_oflag & !TABDLY) | if reversed { TAB3 } else { TAB0 };
        }
        #[cfg(not(target_vendor = "apple"))]
        "lcase" | "LCASE" => {
            if reversed {
                mode.c_lflag &= !XCASE;
                mode.c_iflag &= !IUCLC;
                mode.c_oflag &= !OLCUC;
            } else {
                mode.c_lflag |= XCASE;
                mode.c_iflag |= IUCLC;
                mode.c_oflag |= OLCUC;
            }
        }
        "crt" => mode.c_lflag |= ECHOE | ECHOCTL | ECHOKE,
        "dec" => {
            mode.c_cc[VINTR] = 3;
            mode.c_cc[VERASE] = 127;
            mode.c_cc[VKILL] = 21;
            mode.c_lflag |= ECHOE | ECHOCTL | ECHOKE;
            mode.c_iflag &= !IXANY;
        }
        _ => unreachable!("unknown combination mode {name}"),
    }
}

/// `sane` (制御文字を既定値に、各フラグを `SANE_SET` / `SANE_UNSET` のとおりに)。
pub fn sane_mode(mode: &mut Termios) {
    for info in CONTROL_INFO {
        mode.c_cc[info.offset] = info.saneval;
    }
    for info in MODE_INFO {
        if info.flags & NO_SETATTR != 0 {
            continue;
        }
        if info.flags & SANE_SET != 0 {
            if let Some(bits) = mode_type_flag(info.ty, mode) {
                *bits = (*bits & !info.mask) | info.bits;
            }
        } else if info.flags & SANE_UNSET != 0 {
            if let Some(bits) = mode_type_flag(info.ty, mode) {
                *bits &= !info.mask & !info.bits;
            }
        }
    }
}

/// 制御文字の表示形式 (`visible`)。
pub fn visible(ch: cc_t) -> String {
    if ch == POSIX_VDISABLE {
        return "<undef>".into();
    }
    let mut out = String::with_capacity(4);
    if ch >= 32 {
        if ch < 127 {
            out.push(char::from(ch));
        } else if ch == 127 {
            out.push_str("^?");
        } else {
            out.push_str("M-");
            if ch >= 128 + 32 {
                if ch < 128 + 127 {
                    out.push(char::from(ch - 128));
                } else {
                    out.push_str("^?");
                }
            } else {
                out.push('^');
                out.push(char::from(ch - 128 + 64));
            }
        }
    } else {
        out.push('^');
        out.push(char::from(ch + 64));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_chars() {
        assert_eq!(visible(3), "^C");
        assert_eq!(visible(28), "^\\");
        assert_eq!(visible(b'a'), "a");
        assert_eq!(visible(127), "^?");
        assert_eq!(visible(128), "M-^@");
        assert_eq!(visible(128 + 65), "M-A");
        assert_eq!(visible(POSIX_VDISABLE), "<undef>");
        // GNU の visible() と同じく、_POSIX_VDISABLE (Linux は 0、macOS は 0xff) を先に判定する
        #[cfg(not(target_vendor = "apple"))]
        assert_eq!(visible(255), "M-^?");
        #[cfg(target_vendor = "apple")]
        assert_eq!(visible(0), "^@");
    }

    #[test]
    fn speeds() {
        assert_eq!(string_to_baud(b"134.5"), Some(B134));
        assert_eq!(string_to_baud(b"exta"), Some(B19200));
        assert_eq!(string_to_baud(b"9601"), None);
        assert_eq!(baud_to_value(B134), 134);
        assert_eq!(baud_to_value(B38400), 38400);
    }

    #[test]
    fn names_are_unique() {
        for (i, a) in MODE_INFO.iter().enumerate() {
            assert!(
                MODE_INFO[i + 1..].iter().all(|b| b.name != a.name),
                "{}",
                a.name
            );
            assert!(CONTROL_INFO.iter().all(|c| c.name != a.name), "{}", a.name);
        }
    }

    #[test]
    fn sane_and_raw() {
        let mut t = zeroed();
        assert!(set_mode(
            MODE_INFO.iter().find(|m| m.name == "sane").unwrap(),
            false,
            &mut t
        ));
        assert_eq!(t.c_cc[VINTR], 3);
        assert_ne!(t.c_lflag & ICANON, 0);
        let raw = MODE_INFO.iter().find(|m| m.name == "raw").unwrap();
        assert!(set_mode(raw, false, &mut t));
        assert_eq!(t.c_iflag, 0);
        assert_eq!(t.c_lflag & ICANON, 0);
        let ek = MODE_INFO.iter().find(|m| m.name == "ek").unwrap();
        assert!(!set_mode(ek, true, &mut t));
    }
}
