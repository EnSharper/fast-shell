//! `stty`: 端末の設定を表示・変更する (GNU coreutils 互換)。
//!
//! 処理の流れは GNU coreutils 9.4 の stty.c と同じ。
//!
//! 1. getopt で `-a`・`-g`・`-F` を解釈し、残りを設定として扱う ([`args`])。
//! 2. 設定があれば、端末を開く前に 0 で初期化した termios に適用して引数を検査する。
//! 3. 端末 (標準入力か `-F` のファイル) の設定を `tcgetattr` で読む。
//! 4. 表示 (`-a`・`-g`・引数なし) するか、設定を適用して `tcsetattr` で書き、読み戻して
//!    すべて反映されたかを確かめる。
//!
//! 終了コードは GNU と同じく、成功なら 0、それ以外 (引数の誤り・端末でない等) は 1。
//!
//! 起動時間を短くするため、Rust の標準の起動処理 (`lang_start`) を省いて `#![no_main]` で
//! C の `main` を直接定義する (`true` と同じ。理由は true の README を参照)。

#![cfg_attr(not(test), no_main)]

// `#![no_main]` のとき std が引数を受け取れるのは、glibc の Linux (`.init_array`) と
// Apple (`_NSGetArgv`) と Windows (`GetCommandLineW`) だけ。それ以外の Unix (musl の Linux 等) では
// `args_os()` が黙って空になるため、ビルドを止める
#[cfg(all(
    unix,
    not(target_vendor = "apple"),
    not(all(target_os = "linux", target_env = "gnu"))
))]
compile_error!("#![no_main] で引数を受け取れるのは glibc の Linux・Apple・Windows だけ");

mod args;
mod device;
mod help;
mod modes;
mod sys;

use std::ffi::c_ulong;
use std::fmt::Write as _;
use std::io::Write as _;

use args::{Command, Options};
use device::{Device, OpenError, WinSize};
use fsh_common::quote::{locale_quote_bytes, shell_quote, Style};
use fsh_common::xstrtol::{self, Status};
use fsh_common::{io_error_message, is_broken_pipe, locale};
use modes::{
    baud_to_value, hidden_control, set_mode, string_to_baud, ModeType, CONTROL_INFO, MODE_INFO,
    NO_SETATTR, OMIT, REV, SANE_SET, SANE_UNSET,
};
use sys::*;

const PROG: &str = "stty";

// 次の 2 つは、型の大きさがプラットフォームによって u64 と同じになる (同じ型への変換になる)
/// C の `ULONG_MAX`。
#[allow(
    clippy::unnecessary_cast,
    reason = "unsigned long が 64 ビットなら同じ型"
)]
const ULONG_MAX: u64 = c_ulong::MAX as u64;
/// `tcflag_t` の最大値。
#[allow(clippy::unnecessary_cast, reason = "macOS の tcflag_t は u64")]
const TCFLAG_MAX: u64 = Tcflag::MAX as u64;

/// 失敗時の終了コード。
const EXIT_FAILURE: i32 = 1;

/// C の `main`。標準の起動処理を経ずに呼ばれる。
#[cfg(not(test))]
#[no_mangle]
pub extern "C" fn main(
    _argc: std::ffi::c_int,
    _argv: *const *const std::ffi::c_char,
) -> std::ffi::c_int {
    run()
}

/// 終了の原因となるエラー。
#[derive(Debug, PartialEq, Eq)]
enum Fail {
    /// `Try 'stty --help' ...` を続けて表示するもの (GNU の `usage (EXIT_FAILURE)`)。
    Usage(String),
    /// メッセージだけを表示するもの。
    Fatal(String),
}

/// コマンド本体。終了コードを返す。
#[cfg_attr(
    test,
    expect(dead_code, reason = "単体テストでは C の main から呼ばれない")
)]
fn run() -> i32 {
    // 他のコマンドと同じく SIGPIPE を無視し、読み手が終了したら EPIPE で静かに終了する
    fsh_common::signal::ignore_sigpipe();
    let utf8 = locale::ctype_is_utf8();
    let mut stty = Stty::new(utf8);
    let result = match args::parse(std::env::args_os().skip(1)) {
        Ok(Command::Help) => {
            stty.out = help::text().into_bytes();
            Ok(())
        }
        Ok(Command::Version) => {
            stty.out = format!("{PROG} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).into_bytes();
            Ok(())
        }
        Ok(Command::Run(opts)) => stty.main(opts),
        Err(args::OnlyOneDevice) => Err(Fail::Fatal("only one device may be specified".into())),
    };
    // GNU の error() は標準出力を書き出してからメッセージを表示し、終了時の close_stdout で
    // 書き込みの失敗を報告する
    stty.flush_out();
    let written = stty.write_error.take().map_or(Ok(()), Err);
    let mut status = 0;
    if let Err(fail) = result {
        status = EXIT_FAILURE;
        match fail {
            Fail::Usage(msg) => {
                fsh_common::getopt::report_usage_error(PROG, &fsh_common::getopt::UsageError(msg));
            }
            Fail::Fatal(msg) => fsh_common::report_error(PROG, msg),
        }
    }
    match written {
        Ok(()) => status,
        // 読み手が先に終了した場合は静かに終了する (SIGPIPE が無視されている場合だけ起きる)
        Err(e) if is_broken_pipe(&e) => status,
        Err(e) => {
            fsh_common::report_error(PROG, format!("write error: {}", io_error_message(&e)));
            EXIT_FAILURE
        }
    }
}

/// どちらの速度を設定するか。
#[derive(Clone, Copy, PartialEq, Eq)]
enum SpeedSetting {
    Input,
    Output,
    Both,
}

/// GNU の stty.c の大域変数に当たる状態。
struct Stty {
    /// 標準出力に書く内容 (GNU と同じく終了時にまとめて書く)。
    out: Vec<u8>,
    /// 折り返す幅。
    max_col: i32,
    /// 現在の行の桁。
    current_col: i32,
    /// `tcsetattr` の動作 (`drain` / `-drain`)。
    tcsetattr_options: i32,
    /// 最後に設定した入力・出力の速度。
    last_ibaud: Option<Speed>,
    last_obaud: Option<Speed>,
    /// 端末 (1 回目の適用の時点ではまだ開いていない)。
    device: Option<Device>,
    /// エラーメッセージでの端末の名前 (`standard input` か `-F` のファイル名)。
    device_name: Vec<u8>,
    utf8: bool,
    /// 標準出力への書き込みで最初に起きたエラー (GNU は終了時の close_stdout で報告する)。
    write_error: Option<std::io::Error>,
}

impl Stty {
    fn new(utf8: bool) -> Stty {
        Stty {
            out: Vec::new(),
            max_col: 0,
            current_col: 0,
            tcsetattr_options: TCSADRAIN,
            last_ibaud: None,
            last_obaud: None,
            device: None,
            device_name: b"standard input".to_vec(),
            utf8,
            write_error: None,
        }
    }

    /// ためた出力を標準出力に書き出す (GNU の `fflush (stdout)`)。失敗したら最初のエラーを残す。
    fn flush_out(&mut self) {
        if self.out.is_empty() {
            return;
        }
        let out = std::mem::take(&mut self.out);
        if self.write_error.is_none() {
            if let Err(e) = fsh_common::stdout_file().and_then(|mut f| f.write_all(&out)) {
                self.write_error = Some(e);
            }
        }
    }

    /// gnulib の `quote` (ロケールに応じた引用符)。
    fn quote(&self, s: &[u8]) -> String {
        locale_quote_bytes(s, self.utf8)
    }

    /// gnulib の `quotef (device_name)`。
    fn quoted_device(&self) -> String {
        shell_quote(&self.device_name, Style::IfNeeded, self.utf8)
    }

    /// `<端末>: <errno の文言>`。
    fn device_error(&self, e: &std::io::Error) -> Fail {
        Fail::Fatal(format!("{}: {}", self.quoted_device(), io_error_message(e)))
    }

    fn device(&self) -> &Device {
        self.device.as_ref().expect("device is opened")
    }

    fn main(&mut self, opts: Options) -> Result<(), Fail> {
        if opts.all && opts.save {
            return Err(Fail::Fatal(
                "the options for verbose and stty-readable output styles are\nmutually exclusive"
                    .into(),
            ));
        }
        if !opts.noargs && (opts.all || opts.save) {
            return Err(Fail::Fatal(
                "when specifying an output style, modes may not be set".into(),
            ));
        }
        if let Some(file) = &opts.file {
            self.device_name = fsh_common::osstr::to_bytes(file).into_owned();
        }

        if !opts.noargs && !opts.all && !opts.save {
            let mut check_mode = sys::zeroed();
            let mut require_set_attr = false;
            self.apply_settings(true, &opts.settings, &mut check_mode, &mut require_set_attr)?;
        }

        let device = match &opts.file {
            Some(file) => Device::open(file).map_err(|e| match e {
                OpenError::Open(e) => self.device_error(&e),
                OpenError::Nonblock(e) => Fail::Fatal(format!(
                    "{}: couldn't reset non-blocking mode: {}",
                    self.quoted_device(),
                    io_error_message(&e)
                )),
            })?,
            None => Device::stdin(),
        };
        self.device = Some(device);

        let mut mode = sys::zeroed();
        self.device()
            .tcgetattr(&mut mode)
            .map_err(|e| self.device_error(&e))?;

        if opts.all || opts.save || opts.noargs {
            self.max_col = screen_columns();
            self.current_col = 0;
            if opts.save {
                self.display_recoverable(&mode);
            } else if opts.all {
                self.display_all(&mode)?;
            } else {
                self.display_changed(&mode);
            }
            return Ok(());
        }

        let mut require_set_attr = false;
        self.apply_settings(false, &opts.settings, &mut mode, &mut require_set_attr)?;
        if require_set_attr {
            self.device()
                .tcsetattr(self.tcsetattr_options, &mode)
                .map_err(|e| self.device_error(&e))?;
            // tcsetattr は要求の一部でも反映できれば成功を返すので、読み戻して比べる
            let mut new_mode = sys::zeroed();
            self.device()
                .tcgetattr(&mut new_mode)
                .map_err(|e| self.device_error(&e))?;
            if !eq_mode(&mode, &new_mode) {
                if opts.dev_debug {
                    report_mode_difference(&mode, &new_mode);
                }
                return Err(Fail::Fatal(format!(
                    "{}: unable to perform all requested operations",
                    self.quoted_device()
                )));
            }
        }
        Ok(())
    }

    /// 設定を `mode` に適用する (GNU の `apply_settings`)。
    ///
    /// `checking` が真なら端末には触れず、引数の検査だけを行う。
    fn apply_settings(
        &mut self,
        checking: bool,
        settings: &[Option<Vec<u8>>],
        mode: &mut Termios,
        require_set_attr: &mut bool,
    ) -> Result<(), Fail> {
        let n = settings.len();
        let utf8 = self.utf8;
        let mut k = 0;
        while k < n {
            let Some(full) = settings[k].as_deref() else {
                k += 1;
                continue;
            };
            let (arg, reversed) = match full.strip_prefix(b"-") {
                Some(rest) => (rest, true),
                None => (full, false),
            };
            // 設定の値 (次の引数) を取り出す
            let take_value = |k: &mut usize| -> Result<&[u8], Fail> {
                match settings.get(*k + 1) {
                    Some(Some(v)) => {
                        *k += 1;
                        Ok(v.as_slice())
                    }
                    _ => Err(Fail::Usage(format!(
                        "missing argument to {}",
                        locale_quote_bytes(arg, utf8)
                    ))),
                }
            };

            if arg == b"drain" {
                self.tcsetattr_options = if reversed { TCSANOW } else { TCSADRAIN };
                k += 1;
                continue;
            }
            let mut match_found = false;
            let mut not_set_attr = false;
            if let Some(info) = MODE_INFO.iter().find(|m| m.name.as_bytes() == arg) {
                if info.flags & NO_SETATTR == 0 {
                    match_found = set_mode(info, reversed, mode);
                    *require_set_attr = true;
                } else {
                    match_found = true;
                    not_set_attr = true;
                }
            }
            if !match_found && reversed {
                return Err(Fail::Usage(format!(
                    "invalid argument {}",
                    self.quote(full)
                )));
            }
            if !match_found {
                if let Some(info) = CONTROL_INFO.iter().find(|c| c.name.as_bytes() == arg) {
                    let value = take_value(&mut k)?;
                    match_found = true;
                    mode.c_cc[info.offset] = self.control_char_value(info.name, value)?;
                    *require_set_attr = true;
                }
            }
            if !match_found || not_set_attr {
                match arg {
                    b"ispeed" | b"ospeed" => {
                        let value = take_value(&mut k)?;
                        if string_to_baud(value).is_none() {
                            return Err(Fail::Usage(format!(
                                "invalid {} {}",
                                String::from_utf8_lossy(arg),
                                self.quote(value)
                            )));
                        }
                        let which = if arg == b"ispeed" {
                            SpeedSetting::Input
                        } else {
                            SpeedSetting::Output
                        };
                        self.set_speed(which, value, mode)?;
                        if !checking {
                            *require_set_attr = true;
                        }
                    }
                    #[cfg(target_vendor = "apple")]
                    b"extproc" => {
                        if !checking {
                            self.device().set_extproc(!reversed).map_err(|e| {
                                Fail::Fatal(format!(
                                    "{}: error setting {}: {}",
                                    self.quoted_device(),
                                    self.quote(arg),
                                    io_error_message(&e)
                                ))
                            })?;
                        }
                    }
                    b"rows" | b"cols" | b"columns" => {
                        let value = take_value(&mut k)?;
                        if !checking {
                            let n = integer_arg(value, i32::MAX as u64, self.utf8)?;
                            // ws_row / ws_col (unsigned short) に収まらない値は下位のビットだけになる
                            let n = n as u16;
                            if arg == b"rows" {
                                self.set_window_size(Some(n), None)?;
                            } else {
                                self.set_window_size(None, Some(n))?;
                            }
                        }
                    }
                    b"size" => {
                        if !checking {
                            self.max_col = screen_columns();
                            self.current_col = 0;
                            self.display_window_size(false)?;
                        }
                    }
                    #[cfg(not(target_vendor = "apple"))]
                    b"line" => {
                        let value = take_value(&mut k)?;
                        let n = integer_arg(value, ULONG_MAX, self.utf8)?;
                        // GNU と同じく cc_t に切り詰めてから比べる
                        let line = n as cc_t;
                        mode.c_line = line;
                        if u64::from(line) != n {
                            // GNU の error() と同じく、ここまでの出力を先に書き出す
                            self.flush_out();
                            fsh_common::report_error(
                                PROG,
                                format!("invalid line discipline {}", self.quote(value)),
                            );
                        }
                        *require_set_attr = true;
                    }
                    b"speed" => {
                        if !checking {
                            self.max_col = screen_columns();
                            self.display_speed(mode, false);
                        }
                    }
                    _ if string_to_baud(arg).is_some() => {
                        self.set_speed(SpeedSetting::Both, arg, mode)?;
                        if !checking {
                            *require_set_attr = true;
                        }
                    }
                    _ => {
                        if !recover_mode(arg, mode) {
                            return Err(Fail::Usage(format!(
                                "invalid argument {}",
                                self.quote(arg)
                            )));
                        }
                        *require_set_attr = true;
                    }
                }
            }
            k += 1;
        }
        if checking {
            self.check_speed(mode)?;
        }
        Ok(())
    }

    /// 制御文字の値 (GNU の `set_control_char`)。
    fn control_char_value(&self, name: &str, arg: &[u8]) -> Result<cc_t, Fail> {
        let max = u64::from(cc_t::MAX);
        let value = if name == "min" || name == "time" {
            integer_arg(arg, max, self.utf8)?
        } else if arg.len() <= 1 {
            // 1 文字ならその文字 (空なら NUL)
            return Ok(arg.first().copied().unwrap_or(0));
        } else if arg == b"^-" || arg == b"undef" {
            return Ok(POSIX_VDISABLE);
        } else if arg[0] == b'^' {
            // 3 文字目以降は無視する
            return Ok(if arg[1] == b'?' { 127 } else { arg[1] & !0o140 });
        } else {
            integer_arg(arg, max, self.utf8)?
        };
        Ok(cc_t::try_from(value).expect("integer_arg checks the maximum"))
    }

    /// 速度を設定する (GNU の `set_speed`)。`arg` は速度の表にあること。
    fn set_speed(
        &mut self,
        which: SpeedSetting,
        arg: &[u8],
        mode: &mut Termios,
    ) -> Result<(), Fail> {
        let baud = string_to_baud(arg).expect("speed is checked by the caller");
        let unsupported = |kind: &str| {
            Fail::Fatal(format!(
                "unsupported {kind} {}",
                shell_quote(arg, Style::Always, self.utf8)
            ))
        };
        if which != SpeedSetting::Output {
            self.last_ibaud = Some(baud);
            if !cfsetispeed(mode, baud) {
                return Err(unsupported("ispeed"));
            }
        }
        if which != SpeedSetting::Input {
            self.last_obaud = Some(baud);
            if !cfsetospeed(mode, baud) {
                return Err(unsupported("ospeed"));
            }
        }
        Ok(())
    }

    /// 入力と出力に別の速度を指定した場合に、それを設定できるか (GNU の `check_speed`)。
    fn check_speed(&self, mode: &Termios) -> Result<(), Fail> {
        if let (Some(i), Some(o)) = (self.last_ibaud, self.last_obaud) {
            if cfgetispeed(mode) != i || cfgetospeed(mode) != o {
                return Err(Fail::Fatal(format!(
                    "asymmetric input ({}), output ({}) speeds not supported",
                    baud_to_value(i),
                    baud_to_value(o)
                )));
            }
        }
        Ok(())
    }

    /// 端末の大きさを変える (GNU の `set_window_size`)。`None` は変えない。
    fn set_window_size(&self, rows: Option<u16>, cols: Option<u16>) -> Result<(), Fail> {
        let mut win = match self.device().get_winsize() {
            Ok(w) => w,
            Err(e) if device::is_einval(&e) => WinSize::default(),
            Err(e) => return Err(self.device_error(&e)),
        };
        if let Some(r) = rows {
            win.row = r;
        }
        if let Some(c) = cols {
            win.col = c;
        }
        self.device()
            .set_winsize(win)
            .map_err(|e| self.device_error(&e))
    }

    /// 端末の大きさを表示する (GNU の `display_window_size`)。
    fn display_window_size(&mut self, fancy: bool) -> Result<(), Fail> {
        match self.device().get_winsize() {
            Ok(w) => {
                if fancy {
                    self.wrapf(&format!("rows {}; columns {};", w.row, w.col));
                } else {
                    self.wrapf(&format!("{} {}\n", w.row, w.col));
                    self.current_col = 0;
                }
            }
            Err(e) if !device::is_einval(&e) => return Err(self.device_error(&e)),
            Err(_) => {
                if !fancy {
                    return Err(Fail::Fatal(format!(
                        "{}: no size information for this device",
                        self.quoted_device()
                    )));
                }
            }
        }
        Ok(())
    }

    /// 項目を出力する。収まらなければ先に改行し、行の途中なら空白で区切る (GNU の `wrapf`)。
    fn wrapf(&mut self, s: &str) {
        let len = i32::try_from(s.len()).unwrap_or(i32::MAX);
        if self.current_col > 0 {
            if self.max_col - self.current_col <= len {
                self.out.push(b'\n');
                self.current_col = 0;
            } else {
                self.out.push(b' ');
                self.current_col += 1;
            }
        }
        self.out.extend_from_slice(s.as_bytes());
        self.current_col = self.current_col.saturating_add(len);
    }

    fn newline(&mut self) {
        self.out.push(b'\n');
        self.current_col = 0;
    }

    /// 速度を表示する (GNU の `display_speed`)。
    fn display_speed(&mut self, mode: &Termios, fancy: bool) {
        let ispeed = cfgetispeed(mode);
        let ospeed = cfgetospeed(mode);
        let s = if ispeed == 0 || ispeed == ospeed {
            let o = baud_to_value(ospeed);
            if fancy {
                format!("speed {o} baud;")
            } else {
                format!("{o}\n")
            }
        } else {
            let (i, o) = (baud_to_value(ispeed), baud_to_value(ospeed));
            if fancy {
                format!("ispeed {i} baud; ospeed {o} baud;")
            } else {
                format!("{i} {o}\n")
            }
        };
        self.wrapf(&s);
        if !fancy {
            self.current_col = 0;
        }
    }

    /// `line = N;` (行規則のあるプラットフォームだけ)。
    fn display_line(&mut self, mode: &Termios) {
        #[cfg(not(target_vendor = "apple"))]
        self.wrapf(&format!("line = {};", mode.c_line));
        #[cfg(target_vendor = "apple")]
        let _ = mode;
    }

    /// 引数なしの表示 (`sane` と異なる設定だけ。GNU の `display_changed`)。
    fn display_changed(&mut self, mode: &Termios) {
        self.display_speed(mode, true);
        self.display_line(mode);
        self.newline();

        let mut empty_line = true;
        for info in CONTROL_INFO.iter().take_while(|c| c.name != "min") {
            let ch = mode.c_cc[info.offset];
            if ch == info.saneval || hidden_control(info) {
                continue;
            }
            empty_line = false;
            self.wrapf(&format!("{} = {};", info.name, modes::visible(ch)));
        }
        if mode.c_lflag & ICANON == 0 {
            self.wrapf(&format!(
                "min = {}; time = {};\n",
                mode.c_cc[VMIN], mode.c_cc[VTIME]
            ));
        } else if !empty_line {
            self.out.push(b'\n');
        }
        self.current_col = 0;

        let mut empty_line = true;
        let mut prev_type = ModeType::Control;
        for info in MODE_INFO {
            if info.flags & OMIT != 0 {
                continue;
            }
            if info.ty != prev_type {
                if !empty_line {
                    self.newline();
                    empty_line = true;
                }
                prev_type = info.ty;
            }
            let bits = mode_flag(info.ty, mode);
            let mask = if info.mask != 0 { info.mask } else { info.bits };
            if bits & mask == info.bits {
                if info.flags & SANE_UNSET != 0 {
                    self.wrapf(info.name);
                    empty_line = false;
                }
            } else if info.flags & (SANE_SET | REV) == SANE_SET | REV {
                self.wrapf(&format!("-{}", info.name));
                empty_line = false;
            }
        }
        if !empty_line {
            self.out.push(b'\n');
        }
        self.current_col = 0;
    }

    /// `-a` の表示 (GNU の `display_all`)。
    fn display_all(&mut self, mode: &Termios) -> Result<(), Fail> {
        self.display_speed(mode, true);
        self.display_window_size(true)?;
        self.display_line(mode);
        self.newline();

        for info in CONTROL_INFO.iter().take_while(|c| c.name != "min") {
            if hidden_control(info) {
                continue;
            }
            self.wrapf(&format!(
                "{} = {};",
                info.name,
                modes::visible(mode.c_cc[info.offset])
            ));
        }
        self.wrapf(&format!(
            "min = {}; time = {};",
            mode.c_cc[VMIN], mode.c_cc[VTIME]
        ));
        if self.current_col != 0 {
            self.out.push(b'\n');
        }
        self.current_col = 0;

        let mut prev_type = ModeType::Control;
        for info in MODE_INFO {
            if info.flags & OMIT != 0 {
                continue;
            }
            if info.ty != prev_type {
                self.newline();
                prev_type = info.ty;
            }
            let bits = mode_flag(info.ty, mode);
            let mask = if info.mask != 0 { info.mask } else { info.bits };
            if bits & mask == info.bits {
                self.wrapf(info.name);
            } else if info.flags & REV != 0 {
                self.wrapf(&format!("-{}", info.name));
            }
        }
        self.newline();
        Ok(())
    }

    /// `-g` の表示 (GNU の `display_recoverable`)。
    fn display_recoverable(&mut self, mode: &Termios) {
        let mut s = format!(
            "{:x}:{:x}:{:x}:{:x}",
            mode.c_iflag, mode.c_oflag, mode.c_cflag, mode.c_lflag
        );
        for ch in mode.c_cc {
            let _ = write!(s, ":{ch:x}");
        }
        s.push('\n');
        self.out.extend_from_slice(s.as_bytes());
    }
}

/// 設定の種類に対応する termios のメンバーの値。
fn mode_flag(ty: ModeType, mode: &Termios) -> Tcflag {
    match ty {
        ModeType::Control => mode.c_cflag,
        ModeType::Input => mode.c_iflag,
        ModeType::Output => mode.c_oflag,
        ModeType::Local => mode.c_lflag,
        ModeType::Combination => 0,
    }
}

/// 折り返しの幅 (GNU の `screen_columns`)。標準出力が端末ならその列数、そうでなければ
/// 環境変数 `COLUMNS` (1〜`INT_MAX`)、どちらも無ければ 80。
fn screen_columns() -> i32 {
    if let Some(cols) = device::stdout_columns().filter(|&c| c > 0) {
        return i32::from(cols);
    }
    if let Some(s) = std::env::var_os("COLUMNS") {
        let s = fsh_common::osstr::to_bytes(&s);
        let r = xstrtol::xstrtoimax_base(&s, 0, Some(""));
        // C の long が 32 ビットのプラットフォームでも、INT_MAX 以下かどうかの判定は同じ
        if r.status == Status::Ok && 0 < r.value && r.value <= i64::from(i32::MAX) {
            return i32::try_from(r.value).expect("checked above");
        }
    }
    80
}

/// 整数の引数 (GNU の `integer_arg`。基数は C と同じく前置で決まり、`b` (512 倍)・`B`
/// (1024 倍) の接尾辞を受け付ける)。
fn integer_arg(s: &[u8], max: u64, utf8: bool) -> Result<u64, Fail> {
    let r = xstrtol::xstrtoumax_base(s, 0, Some("bB"));
    let errno = match r.status {
        Status::Ok if r.value <= max => return Ok(r.value),
        // gnulib の xnumtoumax と同じく、int の範囲の半分を目安に EOVERFLOW と ERANGE を分ける
        Status::Ok if r.value > (i32::MAX / 2) as u64 => Some(xstrtol::EOVERFLOW_MESSAGE),
        Status::Ok => Some(xstrtol::ERANGE_MESSAGE),
        Status::Overflow => Some(xstrtol::EOVERFLOW_MESSAGE),
        Status::Invalid | Status::InvalidSuffixChar | Status::InvalidSuffixCharWithOverflow => None,
    };
    Err(Fail::Fatal(xstrtol::error_message_with_errno(
        "invalid integer argument",
        s,
        errno,
        utf8,
    )))
}

/// C の `strtoul (s, &end, 16)` (`unsigned long` の幅で)。変換できない・あふれた場合は `None`、
/// そうでなければ値と解析を終えた位置。
fn strtoul_hex(s: &[u8]) -> Option<(u64, usize)> {
    let r = xstrtol::strtoumax(s, 16);
    if r.end == 0 || r.overflow {
        return None;
    }
    let negative = s.iter().find(|&&c| !fsh_common::ctype::is_space(c)) == Some(&b'-');
    let magnitude = if negative {
        r.value.wrapping_neg()
    } else {
        r.value
    };
    let max = ULONG_MAX;
    if magnitude > max {
        return None;
    }
    let value = if negative {
        magnitude.wrapping_neg() & max
    } else {
        magnitude
    };
    Some((value, r.end))
}

/// `-g` の形式を読み戻す (GNU の `recover_mode`)。不正なら偽。
fn recover_mode(arg: &[u8], mode: &mut Termios) -> bool {
    /// `s` の先頭の 16 進数を読み、直後が `delim` (`None` なら文字列の終わり) であることを確かめる。
    /// 値と、区切りの次の位置を返す。
    fn field(s: &[u8], delim: Option<u8>, max: u64) -> Option<(u64, usize)> {
        let (value, end) = strtoul_hex(s)?;
        if s.get(end).copied() != delim || value > max {
            return None;
        }
        Some((value, end + 1))
    }

    let mut s = arg;
    let mut flags: [Tcflag; 4] = [0; 4];
    for flag in &mut flags {
        let Some((value, next)) = field(s, Some(b':'), TCFLAG_MAX) else {
            return false;
        };
        #[allow(clippy::unnecessary_cast, reason = "macOS の tcflag_t は u64")]
        let value = value as Tcflag;
        *flag = value;
        s = &s[next..];
    }
    mode.c_iflag = flags[0];
    mode.c_oflag = flags[1];
    mode.c_cflag = flags[2];
    mode.c_lflag = flags[3];
    for (i, cc) in mode.c_cc.iter_mut().enumerate() {
        let delim = (i < NCCS - 1).then_some(b':');
        let Some((value, next)) = field(s, delim, cc_t::MAX.into()) else {
            return false;
        };
        *cc = cc_t::try_from(value).expect("checked by field");
        s = s.get(next..).unwrap_or_default();
    }
    true
}

/// 2 つの設定が同じか (GNU の `eq_mode`)。
fn eq_mode(a: &Termios, b: &Termios) -> bool {
    #[cfg(not(target_vendor = "apple"))]
    let line_eq = a.c_line == b.c_line;
    #[cfg(target_vendor = "apple")]
    let line_eq = true;
    a.c_iflag == b.c_iflag
        && a.c_oflag == b.c_oflag
        && a.c_cflag == b.c_cflag
        && a.c_lflag == b.c_lflag
        && line_eq
        && a.c_cc == b.c_cc
        && cfgetispeed(a) == cfgetispeed(b)
        && cfgetospeed(a) == cfgetospeed(b)
}

/// `---debug` のとき、要求した設定と実際の設定をバイトごとに表示する。
fn report_mode_difference(mode: &Termios, new_mode: &Termios) {
    fsh_common::report_error(PROG, "indx: mode: actual mode");
    let old = termios_bytes(mode);
    let new = termios_bytes(new_mode);
    for (i, (o, n)) in old.iter().zip(&new).enumerate() {
        fsh_common::report_error(
            PROG,
            format!(
                "0x{i:02x}, 0x{o:02x}: 0x{n:02x}{}",
                if o == n { "" } else { " *" }
            ),
        );
    }
}

/// `struct termios` のメモリ上の表現 (詰め物は 0)。
fn termios_bytes(t: &Termios) -> Vec<u8> {
    use std::mem::{offset_of, size_of};
    let mut b = vec![0u8; size_of::<Termios>()];
    macro_rules! put {
        ($field:ident) => {{
            let v = t.$field.to_ne_bytes();
            let o = offset_of!(Termios, $field);
            b[o..o + v.len()].copy_from_slice(&v);
        }};
    }
    put!(c_iflag);
    put!(c_oflag);
    put!(c_cflag);
    put!(c_lflag);
    #[cfg(not(target_vendor = "apple"))]
    put!(c_line);
    let o = offset_of!(Termios, c_cc);
    b[o..o + NCCS].copy_from_slice(&t.c_cc);
    put!(c_ispeed);
    put!(c_ospeed);
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_args() {
        assert_eq!(integer_arg(b"0x7f", 255, false), Ok(127));
        assert_eq!(integer_arg(b"0177", 255, false), Ok(127));
        assert_eq!(integer_arg(b"1b", 1000, false), Ok(512));
        assert_eq!(
            integer_arg(b"256", 255, false),
            Err(Fail::Fatal(
                "invalid integer argument: '256': Numerical result out of range".into()
            ))
        );
        assert_eq!(
            integer_arg(b"99999999999", i32::MAX as u64, false),
            Err(Fail::Fatal(
                "invalid integer argument: '99999999999': Value too large for defined data type"
                    .into()
            ))
        );
        assert_eq!(
            integer_arg(b"-1", 255, false),
            Err(Fail::Fatal("invalid integer argument: '-1'".into()))
        );
    }

    #[test]
    fn hex() {
        assert_eq!(strtoul_hex(b"1f:"), Some((0x1f, 2)));
        assert_eq!(strtoul_hex(b" 0x1F"), Some((0x1f, 5)));
        assert_eq!(strtoul_hex(b"0x"), Some((0, 1)));
        assert_eq!(strtoul_hex(b":"), None);
        assert_eq!(strtoul_hex(b"-1"), Some((ULONG_MAX, 2)));
        assert_eq!(strtoul_hex(b"10000000000000000"), None);
    }

    #[test]
    fn recover_round_trip() {
        let mut t = sys::zeroed();
        modes::sane_mode(&mut t);
        let mut s = Stty::new(false);
        s.display_recoverable(&t);
        let text = String::from_utf8(s.out).unwrap();
        let mut u = sys::zeroed();
        assert!(recover_mode(text.trim_end().as_bytes(), &mut u));
        assert!(eq_mode(&t, &u));
        assert!(!recover_mode(b"1:2:3:4", &mut u));
        let extra = format!("{}:0", text.trim_end());
        assert!(!recover_mode(extra.as_bytes(), &mut u));
    }

    #[test]
    fn wrapping() {
        let mut s = Stty::new(false);
        s.max_col = 10;
        s.wrapf("abcd");
        s.wrapf("efgh");
        s.wrapf("ij");
        assert_eq!(s.out, b"abcd efgh\nij");
    }

    #[test]
    fn control_chars() {
        let s = Stty::new(false);
        assert_eq!(s.control_char_value("intr", b"^C"), Ok(3));
        assert_eq!(s.control_char_value("intr", b"^c"), Ok(3));
        assert_eq!(s.control_char_value("intr", b"^?"), Ok(127));
        assert_eq!(s.control_char_value("intr", b"^-"), Ok(POSIX_VDISABLE));
        assert_eq!(s.control_char_value("intr", b"undef"), Ok(POSIX_VDISABLE));
        assert_eq!(s.control_char_value("intr", b"x"), Ok(b'x'));
        assert_eq!(s.control_char_value("intr", b""), Ok(0));
        assert_eq!(s.control_char_value("intr", b"0x41"), Ok(0x41));
        assert_eq!(s.control_char_value("min", b"5"), Ok(5));
        assert!(s.control_char_value("min", b"x").is_err());
    }
}
