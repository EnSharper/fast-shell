//! termios の型・定数・関数 (プラットフォームごとの差を吸収する)。
//!
//! - Linux・macOS は libc の定義をそのまま使う。
//! - Windows には termios が無いため、Linux (glibc・x86) と同じ値の定義を置き、
//!   速度の設定・取得は glibc 2.39 と同じ処理で模倣する。端末の属性の取得は常に
//!   `ENOTTY` で失敗するので、Windows で使われるのは引数の検査 (1 回目の適用) だけになる。

#[cfg(unix)]
mod imp {
    pub use libc::{
        cc_t, speed_t as Speed, tcflag_t as Tcflag, termios as Termios, B0, B110, B115200, B1200,
        B134, B150, B1800, B19200, B200, B230400, B2400, B300, B38400, B4800, B50, B57600, B600,
        B75, B9600, BRKINT, BS0, BS1, BSDLY, CLOCAL, CR0, CR1, CR2, CR3, CRDLY, CREAD, CRTSCTS,
        CS5, CS6, CS7, CS8, CSIZE, CSTOPB, ECHO, ECHOCTL, ECHOE, ECHOK, ECHOKE, ECHONL, ECHOPRT,
        EXTPROC, FF0, FF1, FFDLY, FLUSHO, HUPCL, ICANON, ICRNL, IEXTEN, IGNBRK, IGNCR, IGNPAR,
        IMAXBEL, INLCR, INPCK, ISIG, ISTRIP, IUTF8, IXANY, IXOFF, IXON, NCCS, NL0, NL1, NLDLY,
        NOFLSH, OCRNL, OFDEL, OFILL, ONLCR, ONLRET, ONOCR, OPOST, PARENB, PARMRK, PARODD, TAB0,
        TAB1, TAB2, TAB3, TABDLY, TCSADRAIN, TCSANOW, TOSTOP, VDISCARD, VEOF, VEOL, VEOL2, VERASE,
        VINTR, VKILL, VLNEXT, VMIN, VQUIT, VREPRINT, VSTART, VSTOP, VSUSP, VT0, VT1, VTDLY, VTIME,
        VWERASE,
    };

    #[cfg(target_os = "linux")]
    pub use libc::{
        B1000000, B1152000, B1500000, B2000000, B2500000, B3000000, B3500000, B4000000, B460800,
        B500000, B576000, B921600, CMSPAR, IUCLC, OLCUC, VSWTC, XCASE,
    };

    #[cfg(target_vendor = "apple")]
    pub use libc::{VDSUSP, VSTATUS};

    /// `TIOCGWINSZ` 等 (libc に macOS の定義が無いため、macOS の `<sys/ttycom.h>` の値を置く)。
    #[cfg(target_vendor = "apple")]
    pub const TIOCGWINSZ: libc::c_ulong = 0x4008_7468;
    #[cfg(target_vendor = "apple")]
    pub const TIOCSWINSZ: libc::c_ulong = 0x8008_7467;
    /// macOS の `TIOCEXT` (`extproc` は c_lflag ではなくこの ioctl で設定する)。
    #[cfg(target_vendor = "apple")]
    pub const TIOCEXT: libc::c_ulong = 0x8004_7460;
    #[cfg(target_os = "linux")]
    pub use libc::{TIOCGWINSZ, TIOCSWINSZ};

    /// `_POSIX_VDISABLE`。
    #[cfg(target_os = "linux")]
    pub const POSIX_VDISABLE: cc_t = 0;
    #[cfg(target_vendor = "apple")]
    pub const POSIX_VDISABLE: cc_t = libc::_POSIX_VDISABLE;

    pub fn cfgetispeed(t: &Termios) -> Speed {
        // SAFETY: t は有効な termios。
        unsafe { libc::cfgetispeed(t) }
    }

    pub fn cfgetospeed(t: &Termios) -> Speed {
        // SAFETY: t は有効な termios。
        unsafe { libc::cfgetospeed(t) }
    }

    /// 失敗したら偽。
    pub fn cfsetispeed(t: &mut Termios, speed: Speed) -> bool {
        // SAFETY: t は有効な termios。
        unsafe { libc::cfsetispeed(t, speed) == 0 }
    }

    /// 失敗したら偽。
    pub fn cfsetospeed(t: &mut Termios, speed: Speed) -> bool {
        // SAFETY: t は有効な termios。
        unsafe { libc::cfsetospeed(t, speed) == 0 }
    }

    /// すべてのバイトが 0 の termios (GNU の静的変数の初期値)。
    pub fn zeroed() -> Termios {
        // SAFETY: termios は整数と整数の配列だけからなる構造体で、すべて 0 は有効な値。
        unsafe { std::mem::zeroed() }
    }
}

/// Windows で使う、Linux (glibc・x86) と同じ定義 (Linux の単体テストで libc の定義と比べる)。
#[cfg(any(windows, test))]
#[allow(
    dead_code,
    reason = "Linux の定義をまとめて置いており、使わない定数もある"
)]
mod emulated {
    pub type Tcflag = u32;
    #[allow(non_camel_case_types, reason = "libc の型名に合わせる")]
    pub type cc_t = u8;
    pub type Speed = u32;
    pub const NCCS: usize = 32;

    /// glibc の `struct termios` と同じ構成。
    #[derive(Clone, Copy)]
    #[repr(C)]
    pub struct Termios {
        pub c_iflag: Tcflag,
        pub c_oflag: Tcflag,
        pub c_cflag: Tcflag,
        pub c_lflag: Tcflag,
        pub c_line: cc_t,
        pub c_cc: [cc_t; NCCS],
        pub c_ispeed: Speed,
        pub c_ospeed: Speed,
    }

    pub const POSIX_VDISABLE: cc_t = 0;
    pub const TCSANOW: i32 = 0;
    pub const TCSADRAIN: i32 = 1;

    pub const IGNBRK: Tcflag = 0o1;
    pub const BRKINT: Tcflag = 0o2;
    pub const IGNPAR: Tcflag = 0o4;
    pub const PARMRK: Tcflag = 0o10;
    pub const INPCK: Tcflag = 0o20;
    pub const ISTRIP: Tcflag = 0o40;
    pub const INLCR: Tcflag = 0o100;
    pub const IGNCR: Tcflag = 0o200;
    pub const ICRNL: Tcflag = 0o400;
    pub const IUCLC: Tcflag = 0o1000;
    pub const IXON: Tcflag = 0o2000;
    pub const IXANY: Tcflag = 0o4000;
    pub const IXOFF: Tcflag = 0o10000;
    pub const IMAXBEL: Tcflag = 0o20000;
    pub const IUTF8: Tcflag = 0o40000;

    pub const OPOST: Tcflag = 0o1;
    pub const OLCUC: Tcflag = 0o2;
    pub const ONLCR: Tcflag = 0o4;
    pub const OCRNL: Tcflag = 0o10;
    pub const ONOCR: Tcflag = 0o20;
    pub const ONLRET: Tcflag = 0o40;
    pub const OFILL: Tcflag = 0o100;
    pub const OFDEL: Tcflag = 0o200;
    pub const NLDLY: Tcflag = 0o400;
    pub const NL0: Tcflag = 0;
    pub const NL1: Tcflag = 0o400;
    pub const CRDLY: Tcflag = 0o3000;
    pub const CR0: Tcflag = 0;
    pub const CR1: Tcflag = 0o1000;
    pub const CR2: Tcflag = 0o2000;
    pub const CR3: Tcflag = 0o3000;
    pub const TABDLY: Tcflag = 0o14000;
    pub const TAB0: Tcflag = 0;
    pub const TAB1: Tcflag = 0o4000;
    pub const TAB2: Tcflag = 0o10000;
    pub const TAB3: Tcflag = 0o14000;
    pub const BSDLY: Tcflag = 0o20000;
    pub const BS0: Tcflag = 0;
    pub const BS1: Tcflag = 0o20000;
    pub const FFDLY: Tcflag = 0o100000;
    pub const FF0: Tcflag = 0;
    pub const FF1: Tcflag = 0o100000;
    pub const VTDLY: Tcflag = 0o40000;
    pub const VT0: Tcflag = 0;
    pub const VT1: Tcflag = 0o40000;

    pub const CBAUD: Tcflag = 0o10017;
    pub const CSIZE: Tcflag = 0o60;
    pub const CS5: Tcflag = 0;
    pub const CS6: Tcflag = 0o20;
    pub const CS7: Tcflag = 0o40;
    pub const CS8: Tcflag = 0o60;
    pub const CSTOPB: Tcflag = 0o100;
    pub const CREAD: Tcflag = 0o200;
    pub const PARENB: Tcflag = 0o400;
    pub const PARODD: Tcflag = 0o1000;
    pub const HUPCL: Tcflag = 0o2000;
    pub const CLOCAL: Tcflag = 0o4000;
    pub const CBAUDEX: Tcflag = 0o10000;
    pub const CMSPAR: Tcflag = 0o10000000000;
    pub const CRTSCTS: Tcflag = 0o20000000000;
    /// glibc の `IBAUD0` (c_iflag の未使用のビット)。
    pub const IBAUD0: Tcflag = 0o20000000000;

    pub const ISIG: Tcflag = 0o1;
    pub const ICANON: Tcflag = 0o2;
    pub const XCASE: Tcflag = 0o4;
    pub const ECHO: Tcflag = 0o10;
    pub const ECHOE: Tcflag = 0o20;
    pub const ECHOK: Tcflag = 0o40;
    pub const ECHONL: Tcflag = 0o100;
    pub const NOFLSH: Tcflag = 0o200;
    pub const TOSTOP: Tcflag = 0o400;
    pub const ECHOCTL: Tcflag = 0o1000;
    pub const ECHOPRT: Tcflag = 0o2000;
    pub const ECHOKE: Tcflag = 0o4000;
    pub const FLUSHO: Tcflag = 0o10000;
    pub const IEXTEN: Tcflag = 0o100000;
    pub const EXTPROC: Tcflag = 0o200000;

    pub const VINTR: usize = 0;
    pub const VQUIT: usize = 1;
    pub const VERASE: usize = 2;
    pub const VKILL: usize = 3;
    pub const VEOF: usize = 4;
    pub const VTIME: usize = 5;
    pub const VMIN: usize = 6;
    pub const VSWTC: usize = 7;
    pub const VSTART: usize = 8;
    pub const VSTOP: usize = 9;
    pub const VSUSP: usize = 10;
    pub const VEOL: usize = 11;
    pub const VREPRINT: usize = 12;
    pub const VDISCARD: usize = 13;
    pub const VWERASE: usize = 14;
    pub const VLNEXT: usize = 15;
    pub const VEOL2: usize = 16;

    pub const B0: Speed = 0;
    pub const B50: Speed = 1;
    pub const B75: Speed = 2;
    pub const B110: Speed = 3;
    pub const B134: Speed = 4;
    pub const B150: Speed = 5;
    pub const B200: Speed = 6;
    pub const B300: Speed = 7;
    pub const B600: Speed = 8;
    pub const B1200: Speed = 9;
    pub const B1800: Speed = 10;
    pub const B2400: Speed = 11;
    pub const B4800: Speed = 12;
    pub const B9600: Speed = 13;
    pub const B19200: Speed = 14;
    pub const B38400: Speed = 15;
    pub const B57600: Speed = 0o10001;
    pub const B115200: Speed = 0o10002;
    pub const B230400: Speed = 0o10003;
    pub const B460800: Speed = 0o10004;
    pub const B500000: Speed = 0o10005;
    pub const B576000: Speed = 0o10006;
    pub const B921600: Speed = 0o10007;
    pub const B1000000: Speed = 0o10010;
    pub const B1152000: Speed = 0o10011;
    pub const B1500000: Speed = 0o10012;
    pub const B2000000: Speed = 0o10013;
    pub const B2500000: Speed = 0o10014;
    pub const B3000000: Speed = 0o10015;
    pub const B3500000: Speed = 0o10016;
    pub const B4000000: Speed = 0o10017;

    pub fn cfgetispeed(t: &Termios) -> Speed {
        if t.c_iflag & IBAUD0 != 0 {
            0
        } else {
            t.c_cflag & CBAUD
        }
    }

    pub fn cfgetospeed(t: &Termios) -> Speed {
        t.c_cflag & CBAUD
    }

    fn valid_speed(speed: Speed) -> bool {
        speed & !CBAUD == 0 || (B57600..=B4000000).contains(&speed)
    }

    pub fn cfsetispeed(t: &mut Termios, speed: Speed) -> bool {
        if !valid_speed(speed) {
            return false;
        }
        t.c_ispeed = speed;
        if speed == 0 {
            t.c_iflag |= IBAUD0;
        } else {
            t.c_iflag &= !IBAUD0;
            t.c_cflag = (t.c_cflag & !CBAUD) | speed;
        }
        true
    }

    pub fn cfsetospeed(t: &mut Termios, speed: Speed) -> bool {
        if !valid_speed(speed) {
            return false;
        }
        t.c_ospeed = speed;
        t.c_cflag = (t.c_cflag & !CBAUD) | speed;
        true
    }

    pub fn zeroed() -> Termios {
        Termios {
            c_iflag: 0,
            c_oflag: 0,
            c_cflag: 0,
            c_lflag: 0,
            c_line: 0,
            c_cc: [0; NCCS],
            c_ispeed: 0,
            c_ospeed: 0,
        }
    }
}

#[cfg(windows)]
mod imp {
    pub use super::emulated::*;
}

pub use imp::*;

#[cfg(test)]
mod tests {
    use super::emulated as e;

    /// Windows 用の定義が Linux (glibc。x86 と aarch64 は asm-generic の同じ値) と同じ。
    #[cfg(all(
        target_os = "linux",
        target_env = "gnu",
        any(target_arch = "x86_64", target_arch = "x86", target_arch = "aarch64")
    ))]
    #[test]
    fn emulated_constants_match_linux() {
        macro_rules! same {
            ($($name:ident),* $(,)?) => {
                $(assert_eq!(u64::from(e::$name), u64::from(libc::$name), stringify!($name));)*
            };
        }
        same!(
            IGNBRK, BRKINT, IGNPAR, PARMRK, INPCK, ISTRIP, INLCR, IGNCR, ICRNL, IUCLC, IXON, IXANY,
            IXOFF, IMAXBEL, IUTF8, OPOST, OLCUC, ONLCR, OCRNL, ONOCR, ONLRET, OFILL, OFDEL, NLDLY,
            NL0, NL1, CRDLY, CR0, CR1, CR2, CR3, TABDLY, TAB0, TAB1, TAB2, TAB3, BSDLY, BS0, BS1,
            FFDLY, FF0, FF1, VTDLY, VT0, VT1, CBAUD, CSIZE, CS5, CS6, CS7, CS8, CSTOPB, CREAD,
            PARENB, PARODD, HUPCL, CLOCAL, CBAUDEX, CMSPAR, CRTSCTS, ISIG, ICANON, XCASE, ECHO,
            ECHOE, ECHOK, ECHONL, NOFLSH, TOSTOP, ECHOCTL, ECHOPRT, ECHOKE, FLUSHO, IEXTEN,
            EXTPROC, B0, B50, B75, B110, B134, B150, B200, B300, B600, B1200, B1800, B2400, B4800,
            B9600, B19200, B38400, B57600, B115200, B230400, B460800, B500000, B576000, B921600,
            B1000000, B1152000, B1500000, B2000000, B2500000, B3000000, B3500000, B4000000,
        );
        macro_rules! same_index {
            ($($name:ident),* $(,)?) => {
                $(assert_eq!(e::$name, libc::$name, stringify!($name));)*
            };
        }
        same_index!(
            VINTR, VQUIT, VERASE, VKILL, VEOF, VTIME, VMIN, VSWTC, VSTART, VSTOP, VSUSP, VEOL,
            VREPRINT, VDISCARD, VWERASE, VLNEXT, VEOL2, NCCS,
        );
        assert_eq!(e::TCSANOW, libc::TCSANOW);
        assert_eq!(e::TCSADRAIN, libc::TCSADRAIN);
        assert_eq!(
            std::mem::size_of::<e::Termios>(),
            std::mem::size_of::<libc::termios>()
        );
    }

    /// 速度の設定・取得の模倣が glibc 2.39 と同じ結果になる。
    ///
    /// 期待値は glibc 2.39 (x86-64) で `c_cflag = CBAUD` の termios に `cfsetispeed`・`cfsetospeed` を
    /// 呼んだ結果。glibc 2.42 以降は速度の扱いが変わった (`IBAUD0` を使わず、入力と出力に別の速度を
    /// 持てる) ため、ホストの glibc とは比べない。
    #[test]
    fn emulated_speed_matches_glibc_2_39() {
        // (速度, 入力に設定, 出力に設定, 成功, cfgetispeed, cfgetospeed, c_iflag, c_cflag)
        type Case = (u32, bool, bool, bool, u32, u32, u32, u32);
        #[rustfmt::skip]
        let expected: &[Case] = &[
            (0o0, true, false, true, 0o0, 0o10017, 0o20000000000, 0o10017),
            (0o0, false, true, true, 0o0, 0o0, 0o0, 0o0),
            (0o0, true, true, true, 0o0, 0o0, 0o20000000000, 0o0),
            (0o1, true, false, true, 0o1, 0o1, 0o0, 0o1),
            (0o1, false, true, true, 0o1, 0o1, 0o0, 0o1),
            (0o1, true, true, true, 0o1, 0o1, 0o0, 0o1),
            (0o15, true, false, true, 0o15, 0o15, 0o0, 0o15),
            (0o15, false, true, true, 0o15, 0o15, 0o0, 0o15),
            (0o15, true, true, true, 0o15, 0o15, 0o0, 0o15),
            (0o17, true, false, true, 0o17, 0o17, 0o0, 0o17),
            (0o17, false, true, true, 0o17, 0o17, 0o0, 0o17),
            (0o17, true, true, true, 0o17, 0o17, 0o0, 0o17),
            (0o20, true, false, false, 0o10017, 0o10017, 0o0, 0o10017),
            (0o20, false, true, false, 0o10017, 0o10017, 0o0, 0o10017),
            (0o20, true, true, false, 0o10017, 0o10017, 0o0, 0o10017),
            (0o10001, true, false, true, 0o10001, 0o10001, 0o0, 0o10001),
            (0o10001, false, true, true, 0o10001, 0o10001, 0o0, 0o10001),
            (0o10001, true, true, true, 0o10001, 0o10001, 0o0, 0o10001),
            (0o10017, true, false, true, 0o10017, 0o10017, 0o0, 0o10017),
            (0o10017, false, true, true, 0o10017, 0o10017, 0o0, 0o10017),
            (0o10017, true, true, true, 0o10017, 0o10017, 0o0, 0o10017),
            (0o10020, true, false, false, 0o10017, 0o10017, 0o0, 0o10017),
            (0o10020, false, true, false, 0o10017, 0o10017, 0o0, 0o10017),
            (0o10020, true, true, false, 0o10017, 0o10017, 0o0, 0o10017),
            (0o20000, true, false, false, 0o10017, 0o10017, 0o0, 0o10017),
            (0o20000, false, true, false, 0o10017, 0o10017, 0o0, 0o10017),
            (0o20000, true, true, false, 0o10017, 0o10017, 0o0, 0o10017),
        ];
        for &(speed, input, output, ok, ispeed, ospeed, iflag, cflag) in expected {
            let mut t = e::zeroed();
            t.c_cflag = 0o10017;
            let mut r = true;
            if input {
                r &= e::cfsetispeed(&mut t, speed);
            }
            if output {
                r &= e::cfsetospeed(&mut t, speed);
            }
            let got = (
                r,
                e::cfgetispeed(&t),
                e::cfgetospeed(&t),
                t.c_iflag,
                t.c_cflag,
            );
            assert_eq!(
                got,
                (ok, ispeed, ospeed, iflag, cflag),
                "{speed:#o} {input} {output}"
            );
        }
    }
}
