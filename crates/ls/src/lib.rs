//! `ls`・`dir`・`vdir`: ディレクトリの内容を一覧表示する (GNU coreutils 9.4 互換)。
//!
//! 3 つのコマンドは同じ実装 (GNU の `ls.c`) で、既定の表示形式と引用の方式だけが異なる
//! (`ls-ls.c`・`ls-dir.c`・`ls-vdir.c`)。各コマンドのバイナリは [`main`] に [`Mode`] を渡して呼ぶ。

mod args;
mod colors;
mod glob;
mod ls;
#[cfg(unix)]
#[path = "sys_unix.rs"]
mod sys;
#[cfg(windows)]
#[path = "sys_windows.rs"]
mod sys;
mod timefmt;

use fsh_common::environ::getenv;

/// どのコマンドとして動くか (GNU の `ls_mode`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// `ls`: 端末なら複数列 (`-C`) と `shell-escape` の引用、そうでなければ 1 列で引用しない。
    Ls,
    /// `dir`: 常に `-C -b` (複数列と `escape` の引用)。
    Dir,
    /// `vdir`: 常に `-l -b` (詳細表示と `escape` の引用)。
    Vdir,
}

impl Mode {
    /// プログラム名。
    pub fn prog(self) -> &'static str {
        match self {
            Mode::Ls => "ls",
            Mode::Dir => "dir",
            Mode::Vdir => "vdir",
        }
    }
}

/// 表示・並べ替えに使う時刻の種類 (`enum time_type`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeType {
    Mtime,
    Ctime,
    Atime,
    Btime,
}

/// 秒とナノ秒。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ts {
    pub sec: i64,
    pub nsec: i32,
}

/// ファイルの情報 (`struct stat` のうち ls が使うもの)。
#[derive(Clone, Copy, Debug, Default)]
pub struct Stat {
    pub dev: u64,
    pub ino: u64,
    pub mode: u32,
    pub nlink: u64,
    pub uid: u32,
    pub gid: u32,
    pub rdev: u64,
    pub size: i64,
    /// 512 バイト単位のブロック数。
    pub blocks: u64,
    /// 表示・並べ替えに使う時刻 (`--time` の種類。生成時刻を取れなければ `None`)。
    pub when: Option<Ts>,
}

/// ファイルの種類 (`enum filetype`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FileKind {
    #[default]
    Unknown,
    Fifo,
    CharDev,
    Directory,
    BlockDev,
    Normal,
    SymbolicLink,
    Sock,
    Whiteout,
    ArgDirectory,
}

const HELP: &str = include_str!("help.txt");

/// `--help`・`--version` を標準出力に書く。
fn write_out(prog: &str, data: &[u8]) -> i32 {
    if fsh_common::write_info(prog, data) {
        0
    } else {
        2
    }
}

/// `mode` のコマンドとして動き、終了コードを返す。
pub fn main(mode: Mode) -> i32 {
    // 標準の起動処理が行っていた SIGPIPE の無視を自分で行う (読み手が終了したら EPIPE で静かに終了する)
    fsh_common::signal::ignore_sigpipe();
    // GNU の initialize_exit_failure: 標準エラーへの書き込みに失敗したときの終了コード
    fsh_common::closeout::set_exit_failure(i32::from(ls::LS_FAILURE));
    let prog = mode.prog();
    let locale = sys::init_locale();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    let env = args::Env {
        mode,
        posixly_correct,
        utf8: locale.utf8,
        time_hard: locale.time_hard,
        getenv: &getenv,
        isatty: &sys::stdout_isatty,
        terminal_width: &sys::terminal_width,
    };
    let parsed = args::parse(std::env::args_os().skip(1), &env);
    for w in &parsed.warnings {
        fsh_common::report_error_bytes(prog, w);
    }
    let config = match parsed.command {
        args::Command::Run(c) => c,
        args::Command::Help => return write_out(prog, HELP.replace("{prog}", prog).as_bytes()),
        args::Command::Version => {
            return write_out(prog, fsh_common::version_text(prog).as_bytes())
        }
        args::Command::Usage { message, code } => {
            fsh_common::report_error_bytes(prog, &message);
            fsh_common::report_try_help(prog);
            return i32::from(code);
        }
        args::Command::Fatal(message) => {
            fsh_common::report_error_bytes(prog, &message);
            return 2;
        }
    };
    i32::from(ls::run(prog, &config, &locale, &getenv))
}
