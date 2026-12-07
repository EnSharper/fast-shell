//! 端末 (標準入力か `-F` で開いたファイル) への操作。
//!
//! GNU は `-F` のファイルを標準入力 (fd 0) に開き直して以降の操作をすべて fd 0 に対して行う。
//! ここでは開いたファイルの fd をそのまま使う (端末への操作としては同じ)。

use std::ffi::OsStr;
use std::io;

use crate::sys::Termios;

/// 端末の大きさ (`struct winsize`)。
#[cfg_attr(
    windows,
    expect(dead_code, reason = "Windows では端末の大きさを扱えない")
)]
#[derive(Clone, Copy, Debug, Default)]
pub struct WinSize {
    pub row: u16,
    pub col: u16,
    pub xpixel: u16,
    pub ypixel: u16,
}

/// `-F` のファイルを開くときのエラー。
#[cfg_attr(
    windows,
    expect(dead_code, reason = "Windows では O_NONBLOCK を使わない")
)]
pub enum OpenError {
    /// 開けなかった。
    Open(io::Error),
    /// `O_NONBLOCK` を外せなかった。
    Nonblock(io::Error),
}

#[cfg(unix)]
mod imp {
    use std::fs::{File, OpenOptions};
    use std::os::fd::{AsRawFd, RawFd};
    use std::os::unix::fs::OpenOptionsExt;

    use super::*;
    use crate::sys;

    pub struct Device {
        fd: RawFd,
        /// `-F` で開いたファイル (閉じないように持っておく)。
        file: Option<File>,
    }

    fn check(ret: libc::c_int) -> io::Result<()> {
        if ret == -1 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    impl Device {
        /// 標準入力。
        pub fn stdin() -> Device {
            Device {
                fd: libc::STDIN_FILENO,
                file: None,
            }
        }

        /// `path` を開く (GNU と同じく `O_RDONLY | O_NONBLOCK` で開き、`O_NONBLOCK` を外す)。
        pub fn open(path: &OsStr) -> Result<Device, OpenError> {
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(path)
                .map_err(OpenError::Open)?;
            let fd = file.as_raw_fd();
            // SAFETY: fd は開いているファイルの fd。
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
            if flags == -1 {
                return Err(OpenError::Nonblock(io::Error::last_os_error()));
            }
            // SAFETY: 同上。
            check(unsafe { libc::fcntl(fd, libc::F_SETFL, flags & !libc::O_NONBLOCK) })
                .map_err(OpenError::Nonblock)?;
            Ok(Device {
                fd,
                file: Some(file),
            })
        }

        pub fn tcgetattr(&self, mode: &mut Termios) -> io::Result<()> {
            // 起動時に閉じていた標準入力は fsh_common::stdfds が /dev/null で埋めているので、
            // GNU と同じ EBADF にする
            if self.file.is_none() {
                if let Some(e) = fsh_common::stdfds::closed_error(libc::STDIN_FILENO) {
                    return Err(e);
                }
            }
            // SAFETY: mode は書き込み可能な termios。
            check(unsafe { libc::tcgetattr(self.fd, mode) })
        }

        pub fn tcsetattr(&self, options: libc::c_int, mode: &Termios) -> io::Result<()> {
            // SAFETY: mode は有効な termios。
            check(unsafe { libc::tcsetattr(self.fd, options, mode) })
        }

        pub fn get_winsize(&self) -> io::Result<WinSize> {
            get_winsize(self.fd)
        }

        pub fn set_winsize(&self, win: WinSize) -> io::Result<()> {
            let w = libc::winsize {
                ws_row: win.row,
                ws_col: win.col,
                ws_xpixel: win.xpixel,
                ws_ypixel: win.ypixel,
            };
            // SAFETY: TIOCSWINSZ は winsize を読むだけ。
            check(unsafe { libc::ioctl(self.fd, sys::TIOCSWINSZ, &w) })
        }

        /// macOS の `extproc` (`TIOCEXT`)。
        #[cfg(target_vendor = "apple")]
        pub fn set_extproc(&self, on: bool) -> io::Result<()> {
            let val: libc::c_int = on.into();
            // SAFETY: TIOCEXT は int を読むだけ。
            check(unsafe { libc::ioctl(self.fd, sys::TIOCEXT, &val) })
        }
    }

    fn get_winsize(fd: RawFd) -> io::Result<WinSize> {
        let mut w = libc::winsize {
            ws_row: 0,
            ws_col: 0,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: TIOCGWINSZ は winsize に書き込むだけ。
        check(unsafe { libc::ioctl(fd, sys::TIOCGWINSZ, &mut w) })?;
        Ok(WinSize {
            row: w.ws_row,
            col: w.ws_col,
            xpixel: w.ws_xpixel,
            ypixel: w.ws_ypixel,
        })
    }

    /// 標準出力が端末ならその列数。
    pub fn stdout_columns() -> Option<u16> {
        get_winsize(libc::STDOUT_FILENO).ok().map(|w| w.col)
    }

    pub fn is_einval(e: &io::Error) -> bool {
        e.raw_os_error() == Some(libc::EINVAL)
    }
}

#[cfg(windows)]
mod imp {
    use std::fs::File;

    use super::*;

    /// Windows には termios が無いので、端末への操作はすべて `ENOTTY` と同じ文言で失敗する。
    pub struct Device {
        _file: Option<File>,
    }

    fn enotty() -> io::Error {
        io::Error::other("Inappropriate ioctl for device")
    }

    impl Device {
        pub fn stdin() -> Device {
            Device { _file: None }
        }

        pub fn open(path: &OsStr) -> Result<Device, OpenError> {
            let file = File::open(path).map_err(OpenError::Open)?;
            Ok(Device { _file: Some(file) })
        }

        pub fn tcgetattr(&self, _mode: &mut Termios) -> io::Result<()> {
            Err(enotty())
        }

        pub fn tcsetattr(&self, _options: i32, _mode: &Termios) -> io::Result<()> {
            Err(enotty())
        }

        pub fn get_winsize(&self) -> io::Result<WinSize> {
            Err(enotty())
        }

        pub fn set_winsize(&self, _win: WinSize) -> io::Result<()> {
            Err(enotty())
        }
    }

    pub fn stdout_columns() -> Option<u16> {
        None
    }

    pub fn is_einval(_e: &io::Error) -> bool {
        false
    }
}

pub use imp::*;
