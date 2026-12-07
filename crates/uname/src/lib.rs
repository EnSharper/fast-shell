//! `uname` / `arch`: システムの情報を出力する (GNU coreutils 互換)。
//!
//! GNU と同じく 2 つの実行ファイル (`uname` と `arch`) の本体を共有する
//! (GNU の `uname_mode`)。`arch` は `uname -m` と同じ出力で、オプションは
//! `--help`・`--version` だけ。

mod args;
mod sys;

use std::io::Write;

use args::{
    Command, ALL, HARDWARE_PLATFORM, KERNEL_NAME, KERNEL_RELEASE, KERNEL_VERSION, MACHINE,
    NODENAME, OPERATING_SYSTEM, PROCESSOR,
};
use fsh_common::{io_error_message, is_broken_pipe, locale};

/// どちらの実行ファイルとして動くか (GNU の `uname_mode`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Uname,
    Arch,
}

impl Mode {
    /// エラーメッセージ・`--version` に使うプログラム名。
    fn prog(self) -> &'static str {
        match self {
            Mode::Uname => "uname",
            Mode::Arch => "arch",
        }
    }

    fn help(self) -> &'static str {
        match self {
            Mode::Uname => UNAME_HELP,
            Mode::Arch => ARCH_HELP,
        }
    }
}

const UNAME_HELP: &str = "\
Usage: uname [OPTION]...
Print certain system information.  With no OPTION, same as -s.

  -a, --all                print all information, in the following order,
                             except omit -p and -i if unknown:
  -s, --kernel-name        print the kernel name
  -n, --nodename           print the network node hostname
  -r, --kernel-release     print the kernel release
  -v, --kernel-version     print the kernel version
  -m, --machine            print the machine hardware name
  -p, --processor          print the processor type (non-portable)
  -i, --hardware-platform  print the hardware platform (non-portable)
  -o, --operating-system   print the operating system
      --help        display this help and exit
      --version     output version information and exit

fast-shell: <https://github.com/EnSharper/fast-shell>
";

const ARCH_HELP: &str = "\
Usage: arch [OPTION]...
Print machine architecture.

      --help        display this help and exit
      --version     output version information and exit

fast-shell: <https://github.com/EnSharper/fast-shell>
";

/// コマンド本体。プロセスの引数を解釈して終了コードを返す。
pub fn run(mode: Mode) -> i32 {
    // 他のコマンドと同じく SIGPIPE を無視し、読み手が終了したら EPIPE で静かに終了する
    fsh_common::signal::ignore_sigpipe();
    let prog = mode.prog();
    let posixly_correct = std::env::var_os("POSIXLY_CORRECT").is_some();
    // ロケールはエラーメッセージ (extra operand) の引用符にだけ使う
    let parsed = args::parse(
        mode,
        std::env::args_os().skip(1),
        posixly_correct,
        locale::ctype_is_utf8(),
    );
    let out = match parsed {
        Ok(Command::Help) => mode.help().as_bytes().to_vec(),
        Ok(Command::Version) => {
            format!("{prog} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")).into_bytes()
        }
        Ok(Command::Run(toprint)) => match format_info(toprint) {
            Ok(out) => out,
            Err(e) => {
                fsh_common::report_error(
                    prog,
                    format!("cannot get system name: {}", io_error_message(&e)),
                );
                return 1;
            }
        },
        Err(e) => {
            fsh_common::getopt::report_usage_error(prog, &e);
            return 1;
        }
    };
    // GNU の close_stdout と同じく、書き込みに失敗したら終了コード 1
    match fsh_common::stdout_file().and_then(|mut f| f.write_all(&out)) {
        Ok(()) => 0,
        // 読み手が先に終了した場合は静かに終了する (SIGPIPE が無視されている場合だけ起きる)
        Err(e) if is_broken_pipe(&e) => 0,
        Err(e) => {
            fsh_common::report_error(prog, format!("write error: {}", io_error_message(&e)));
            1
        }
    }
}

/// `toprint` (指定が無ければ 0) の要素を GNU と同じ順に空白で区切って並べ、改行を付ける。
fn format_info(toprint: u32) -> std::io::Result<Vec<u8>> {
    let toprint = if toprint == 0 { KERNEL_NAME } else { toprint };
    let mut out = Vec::with_capacity(256);
    let mut push = |element: &[u8]| {
        if !out.is_empty() {
            out.push(b' ');
        }
        out.extend_from_slice(element);
    };
    // GNU と同じく、最初の 5 つのどれかを表示するときだけ uname を呼ぶ
    let name =
        if toprint & (KERNEL_NAME | NODENAME | KERNEL_RELEASE | KERNEL_VERSION | MACHINE) != 0 {
            Some(sys::uname()?)
        } else {
            None
        };
    if let Some(name) = &name {
        let fields = [
            (KERNEL_NAME, &name.sysname, "UNAME_SYSNAME"),
            (NODENAME, &name.nodename, "UNAME_NODENAME"),
            (KERNEL_RELEASE, &name.release, "UNAME_RELEASE"),
            (KERNEL_VERSION, &name.version, "UNAME_VERSION"),
            (MACHINE, &name.machine, "UNAME_MACHINE"),
        ];
        for (bit, value, env) in fields {
            if toprint & bit != 0 {
                match sys::env_override(env) {
                    Some(v) => push(&v),
                    None => push(value),
                }
            }
        }
    }
    // 不明 (None) なら "unknown"。-a のときは省く
    let unknowns = [
        (
            PROCESSOR,
            sys::processor as fn(Option<&sys::Utsname>) -> Option<Vec<u8>>,
        ),
        (HARDWARE_PLATFORM, sys::hardware_platform),
    ];
    for (bit, value) in unknowns {
        if toprint & bit != 0 {
            match value(name.as_ref()) {
                Some(v) => push(&v),
                None if toprint != ALL => push(b"unknown"),
                None => {}
            }
        }
    }
    if toprint & OPERATING_SYSTEM != 0 {
        push(sys::OPERATING_SYSTEM.as_bytes());
    }
    out.push(b'\n');
    Ok(out)
}
