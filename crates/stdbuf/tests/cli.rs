//! `stdbuf` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `stdbuf` の出力に合わせている。COMMAND のバッファリングが
//! 実際に変わることの確認は、`libstdbuf.so` を読み込める Linux だけで行う (macOS は SIP が
//! `/bin/sh` 等のシステムのプログラムから `DYLD_INSERT_LIBRARIES` を取り除くため確かめない)。
//! `libstdbuf.so` は `cargo build --workspace` (または `cargo build -p libstdbuf`) で
//! stdbuf と同じディレクトリに作られる (テストの中でもビルドする。`lib_path` を参照)。

#[cfg(unix)]
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
#[cfg(unix)]
use std::sync::OnceLock;

const BIN: &str = env!("CARGO_BIN_EXE_stdbuf");

fn command(args: &[&str], envs: &[(&str, &str)]) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .env("LC_ALL", "C")
        .env_remove("POSIXLY_CORRECT")
        .env_remove("LD_PRELOAD")
        .env_remove("_STDBUF_I")
        .env_remove("_STDBUF_O")
        .env_remove("_STDBUF_E");
    // PATH に読めないディレクトリ (root 以外で実行したときの /root/... 等) があると、見つからない
    // コマンドが EACCES (126) になるため、標準的なディレクトリだけにする
    #[cfg(unix)]
    cmd.env("PATH", "/usr/bin:/bin");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd
}

fn run_env(args: &[&str], envs: &[(&str, &str)]) -> Output {
    command(args, envs).output().unwrap()
}

/// (標準出力, 標準エラー, 終了コード)
fn result_env(args: &[&str], envs: &[(&str, &str)]) -> (String, String, i32) {
    let out = run_env(args, envs);
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn result(args: &[&str]) -> (String, String, i32) {
    result_env(args, &[])
}

const TRY: &str = "Try 'stdbuf --help' for more information.\n";

fn usage(msg: &str) -> (String, String, i32) {
    (String::new(), format!("stdbuf: {msg}\n{TRY}"), 125)
}

fn fatal(msg: &str) -> (String, String, i32) {
    (String::new(), format!("stdbuf: {msg}\n"), 125)
}

#[test]
fn help_and_version() {
    let (out, err, code) = result(&["--help", "-oX"]);
    assert_eq!((err.as_str(), code), ("", 0));
    assert!(out.starts_with(
        "Usage: stdbuf OPTION... COMMAND\n\
         Run COMMAND, with modified buffering operations for its standard streams.\n"
    ));
    assert!(out.contains("  -o, --output=MODE  adjust standard output stream buffering\n"));
    assert!(out.contains("  125  if the stdbuf command itself fails\n"));
    let (out, err, code) = result(&["--vers", "--foo"]);
    assert_eq!((err.as_str(), code), ("", 0));
    assert!(out.starts_with("stdbuf (fast-shell) "), "{out}");
}

#[test]
fn usage_errors() {
    assert_eq!(result(&[]), usage("missing operand"));
    assert_eq!(result(&["-oL"]), usage("missing operand"));
    assert_eq!(result(&["-oL", "--"]), usage("missing operand"));
    assert_eq!(
        result(&["true"]),
        usage("you must specify a buffering mode option")
    );
    // 最初のオペランド以降はすべて COMMAND
    assert_eq!(
        result(&["true", "-oL"]),
        usage("you must specify a buffering mode option")
    );
    assert_eq!(result(&["-o"]), usage("option requires an argument -- 'o'"));
    assert_eq!(
        result(&["--input"]),
        usage("option '--input' requires an argument")
    );
    assert_eq!(result(&["-x", "true"]), usage("invalid option -- 'x'"));
    assert_eq!(
        result(&["--foo", "-oX"]),
        usage("unrecognized option '--foo'")
    );
    assert_eq!(
        result(&["--help=x"]),
        usage("option '--help' doesn't allow an argument")
    );
    assert_eq!(
        result(&["-iL", "true"]),
        usage("line buffering stdin is meaningless")
    );
    assert_eq!(
        result(&["--input", " Lx", "true"]),
        usage("line buffering stdin is meaningless")
    );
}

#[test]
fn invalid_modes() {
    assert_eq!(result(&["-oX", "--help"]), fatal("invalid mode 'X'"));
    assert_eq!(result(&["-o", "", "true"]), fatal("invalid mode ''"));
    assert_eq!(result(&["-e", " -1", "true"]), fatal("invalid mode '-1'"));
    assert_eq!(result(&["-oLx", "true"]), fatal("invalid mode 'Lx'"));
    assert_eq!(result(&["-o1b", "true"]), fatal("invalid mode '1b'"));
    assert_eq!(result(&["-o0x10", "true"]), fatal("invalid mode '0x10'"));
    assert_eq!(
        result(&["-o16E", "true"]),
        fatal("invalid mode '16E': Value too large for defined data type")
    );
    assert_eq!(
        result(&["-o18446744073709551616", "true"]),
        fatal("invalid mode '18446744073709551616': Value too large for defined data type")
    );
    assert_eq!(
        result(&["-o99999999999999999999X", "true"]),
        fatal("invalid mode '99999999999999999999X': Numerical result out of range")
    );
    // 引用符はロケールに従う
    assert_eq!(
        result_env(&["-o", "a'b", "true"], &[("LC_ALL", "C.UTF-8")]),
        fatal("invalid mode \u{2018}a'b\u{2019}")
    );
    assert_eq!(
        result_env(&["-o", "a'b", "true"], &[]),
        fatal("invalid mode 'a\\'b'")
    );
}

#[cfg(windows)]
#[test]
fn unsupported_on_windows() {
    assert_eq!(
        result(&["-oL", "cmd"]),
        fatal("changing the buffering of standard streams is not supported on this platform")
    );
}

/// 共有ライブラリのファイル名。
#[cfg(all(unix, not(target_vendor = "apple")))]
const LIB_FILE: &str = "libstdbuf.so";
#[cfg(target_vendor = "apple")]
const LIB_FILE: &str = "libstdbuf.dylib";

/// 共有ライブラリを読み込ませる環境変数。
#[cfg(all(unix, not(target_vendor = "apple")))]
const PRELOAD_ENV: &str = "LD_PRELOAD";
#[cfg(target_vendor = "apple")]
const PRELOAD_ENV: &str = "DYLD_INSERT_LIBRARIES";

/// stdbuf と同じディレクトリの `libstdbuf.so` (macOS は `libstdbuf.dylib`)。
///
/// `cargo test -p stdbuf` は依存しない cdylib をビルドしないうえ、古いものが残っていることも
/// あるので、テストを実行している cargo で `cargo build -p libstdbuf` を 1 回だけ実行する。
/// target ディレクトリの構成は推測せず、BIN の場所から試して確かめる。
/// 1. 親の名前が `rustc --print target-list` にあれば
///    `--profile <BIN のディレクトリ名> --target <親の名前> --target-dir <祖父>`
///    (BIN が `target/<triple>/<profile>/` にある場合)。
/// 2. 1 で BIN の隣にできなければ `--profile <BIN のディレクトリ名> --target-dir <親>`
///    (BIN が `target/<profile>/` にある場合)。
///
/// 逆の順にすると、`target/<triple>/<profile>/` のときに 2 がホスト向けのライブラリを BIN の隣に
/// 作ってしまい (target ディレクトリを `target/<triple>` とみなすため)、確かめられない。
#[cfg(unix)]
fn lib_path() -> PathBuf {
    static BUILD: OnceLock<()> = OnceLock::new();
    let bin_dir = Path::new(BIN).parent().unwrap();
    let lib = bin_dir.join(LIB_FILE);
    BUILD.get_or_init(|| {
        let profile = match bin_dir.file_name().and_then(|n| n.to_str()) {
            Some("debug") => "dev",
            Some(name) => name,
            None => return,
        };
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let build = || {
            let mut cmd = Command::new(&cargo);
            cmd.args(["build", "-p", "libstdbuf", "--profile", profile]);
            cmd
        };
        let Some(parent) = bin_dir.parent() else {
            return;
        };
        // ターゲットでない名前で cargo を試すと、失敗しても `--target-dir` にファイルを作るので、
        // 先に rustc に尋ねる
        let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
        let is_target = |name: &std::ffi::OsStr| {
            Command::new(&rustc)
                .args(["--print", "target-list"])
                .output()
                .is_ok_and(|out| {
                    out.stdout
                        .split(|&b| b == b'\n')
                        .any(|t| t == name.as_encoded_bytes())
                })
        };
        if let (Some(triple), Some(grandparent)) = (parent.file_name(), parent.parent()) {
            if is_target(triple) {
                let status = build()
                    .arg("--target")
                    .arg(triple)
                    .arg("--target-dir")
                    .arg(grandparent)
                    .status()
                    .unwrap();
                assert!(status.success(), "cargo build -p libstdbuf に失敗した");
                if lib.exists() {
                    return;
                }
            }
        }
        let status = build().arg("--target-dir").arg(parent).status().unwrap();
        assert!(status.success(), "cargo build -p libstdbuf に失敗した");
    });
    assert!(
        lib.exists(),
        "{} が無い (`cargo build -p libstdbuf` でビルドしてからテストする)",
        lib.display()
    );
    lib
}

/// テスト用のディレクトリ (`CARGO_TARGET_TMPDIR` の下。BIN と同じファイルシステム) を空で作る。
#[cfg(unix)]
fn test_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    match std::fs::remove_dir_all(&dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => panic!("{}: {e}", dir.display()),
        _ => {}
    }
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `src` を `dst` に置く。コピーは書き込み用の fd を開くので、その間に他のスレッドのテストが
/// fork すると fd が子に引き継がれ、置いた実行ファイルの exec が ETXTBSY になり得る。
/// そのためハードリンクにし、できない場合だけコピーする (実行は `output_retrying` でやり直す)。
#[cfg(unix)]
fn place(src: &Path, dst: &Path) {
    if std::fs::hard_link(src, dst).is_err() {
        std::fs::copy(src, dst).unwrap();
    }
}

/// `cmd` を実行する。コピーした実行ファイルが ETXTBSY (上の `place` を参照) の間はやり直す。
#[cfg(unix)]
fn output_retrying(cmd: &mut Command) -> Output {
    for _ in 0..500 {
        match cmd.output() {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            r => return r.unwrap(),
        }
    }
    panic!("ETXTBSY が続いた");
}

/// libstdbuf の初期化関数が動くこと (読み込むのはテストのプロファイルの版で、CI の debug では
/// std にリンクした版。配布する no_std 版の読み込みは、release ワークフローの smoke テストで確かめる)。
/// テスト対象の stdbuf 自身に読み込ませるので、ターゲットと同じアーキテクチャになり
/// (i686 でも確かめられる)、macOS でも SIP の対象にならない。
#[cfg(unix)]
#[test]
fn library_initializer_runs() {
    let lib = lib_path();
    let out = command(&["--version"], &[("_STDBUF_O", "bad")])
        .env(PRELOAD_ENV, &lib)
        .output()
        .unwrap();
    assert_eq!(
        (String::from_utf8(out.stderr).unwrap(), out.status.code()),
        ("invalid buffering mode bad for stdout\n".into(), Some(0))
    );
}

/// stdbuf と libstdbuf を `dir` に置く。
#[cfg(unix)]
fn place_with_lib(dir: &Path) {
    place(Path::new(BIN), &dir.join("stdbuf"));
    place(&lib_path(), &dir.join(LIB_FILE));
}

/// ライブラリのパスに区切り文字があれば、読み込ませずにエラーにする。
#[cfg(unix)]
#[test]
fn library_path_with_separator() {
    #[cfg(not(target_vendor = "apple"))]
    let (names, reason): (&[&str], _) = (&["a b", "a:b"], "the path contains a space or ':'");
    #[cfg(target_vendor = "apple")]
    let (names, reason): (&[&str], _) = (&["a:b"], "the path contains ':'");
    let base = test_dir("stdbuf-sep");
    for name in names {
        let dir = base.join(name);
        std::fs::create_dir(&dir).unwrap();
        place_with_lib(&dir);
        let out = output_retrying(
            Command::new(dir.join("stdbuf"))
                .args(["-oL", "true"])
                .env("LC_ALL", "C"),
        );
        let lib = dir.join(LIB_FILE);
        assert_eq!(
            (String::from_utf8(out.stderr).unwrap(), out.status.code()),
            (
                format!("stdbuf: cannot preload '{}': {reason}\n", lib.display()),
                Some(125)
            )
        );
    }
    std::fs::remove_dir_all(&base).unwrap();
}

/// 相対パスで見つけたライブラリは、絶対パスにして渡す (macOS は SIP が `/usr/bin/env` から
/// `DYLD_*` を取り除くので確かめない)。
#[cfg(all(unix, not(target_vendor = "apple")))]
#[test]
fn library_path_is_absolute() {
    let dir = test_dir("stdbuf-rel");
    place_with_lib(&dir);
    let dir = dir.canonicalize().unwrap();
    let out = output_retrying(
        Command::new("./stdbuf")
            .current_dir(&dir)
            .args(["-oL", "/usr/bin/env"])
            .env("LC_ALL", "C")
            .env_remove(PRELOAD_ENV)
            .env_remove("_STDBUF_O"),
    );
    std::fs::remove_dir_all(&dir).unwrap();
    let out = String::from_utf8_lossy(&out.stdout).into_owned();
    let expected = format!("{PRELOAD_ENV}={}", dir.join(LIB_FILE).display());
    assert!(
        out.lines().any(|l| l == expected),
        "{expected} が無い: {out}"
    );
}

#[cfg(target_os = "linux")]
mod linux {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    /// `libstdbuf.so` をシステムの `sh` に読み込めるか。64 ビットの OS で 32 ビットのターゲット
    /// (i686) をテストする場合は、ELF のクラスが違うので読み込めない (GNU も同じ。ld.so が
    /// `wrong ELF class` を表示して無視する)。その場合はバッファリングの確認を省く。
    #[expect(clippy::disallowed_macros, reason = "テストで省いた確認を表示する")]
    fn preload_works() -> bool {
        let out = run_env(&["-oL", "sh", "-c", ":"], &[]);
        let err = String::from_utf8_lossy(&out.stderr);
        if err.contains("wrong ELF class") {
            eprintln!("libstdbuf.so を sh に読み込めない (ELF のクラスが違う) ので確認を省く");
            return false;
        }
        assert_eq!((err.as_ref(), out.status.code()), ("", Some(0)));
        true
    }

    const SHOW_ENV: &str = "env | grep -E '^(_STDBUF_|LD_PRELOAD=)' | sort";

    #[test]
    fn sets_environment() {
        let lib = lib_path();
        let lib = lib.to_str().unwrap();
        let loadable = preload_works();
        let (out, err, code) = result(&["-oL", "--error", " 0", "--in=4KB", "sh", "-c", SHOW_ENV]);
        assert_eq!(code, 0);
        if loadable {
            assert_eq!(err, "");
        }
        assert_eq!(
            out,
            format!("LD_PRELOAD={lib}\n_STDBUF_E=0\n_STDBUF_I=4000\n_STDBUF_O=L\n")
        );
        // 後の指定が優先される
        let (out, _, _) = result(&["-o1K", "-o", "1MiB", "-e0K", "sh", "-c", SHOW_ENV]);
        assert_eq!(
            out,
            format!("LD_PRELOAD={lib}\n_STDBUF_E=0\n_STDBUF_O=1048576\n")
        );
        // 既に LD_PRELOAD があれば後ろに加える (空でも `:` で区切る)
        let (out, _, _) = result_env(&["-o0", "sh", "-c", SHOW_ENV], &[("LD_PRELOAD", "")]);
        assert_eq!(out, format!("LD_PRELOAD=:{lib}\n_STDBUF_O=0\n"));
        let (out, _, _) = result_env(
            &["-o0", "sh", "-c", SHOW_ENV],
            &[("LD_PRELOAD", "libc.so.6")],
        );
        assert_eq!(out, format!("LD_PRELOAD=libc.so.6:{lib}\n_STDBUF_O=0\n"));
    }

    #[test]
    fn command_errors() {
        lib_path();
        assert_eq!(
            result(&["-oL", "nonexistent-command-xyz"]),
            (
                String::new(),
                "stdbuf: failed to run command 'nonexistent-command-xyz': No such file or directory\n"
                    .into(),
                127
            )
        );
        assert_eq!(
            result(&["-oL", "/"]),
            (
                String::new(),
                "stdbuf: failed to run command '/': Permission denied\n".into(),
                126
            )
        );
        assert_eq!(result(&["-oL", "sh", "-c", "exit 7"]).2, 7);
    }

    #[test]
    fn library_not_found() {
        // libstdbuf.so の無いディレクトリに stdbuf だけを置く
        let dir = test_dir("stdbuf-nolib");
        let bin = dir.join("stdbuf");
        place(Path::new(BIN), &bin);
        let out = output_retrying(Command::new(&bin).args(["-oL", "true"]).env("LC_ALL", "C"));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            (String::from_utf8(out.stderr).unwrap(), out.status.code()),
            ("stdbuf: failed to find 'libstdbuf.so'\n".into(), Some(125))
        );
    }

    /// 標準出力がパイプでも、1 行書くごとに COMMAND (sed) が書き出すことを確かめる。
    fn flushes_each_line(args: &[&str]) -> bool {
        let mut child = command(args, &[])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            let mut line = String::new();
            BufReader::new(stdout).read_line(&mut line).unwrap();
            tx.send(line).ok();
        });
        stdin.write_all(b"abc\n").unwrap();
        stdin.flush().unwrap();
        // バッファリングされていれば、入力を閉じるまで何も出てこない
        let got = rx.recv_timeout(Duration::from_secs(10)).ok();
        drop(stdin);
        child.wait().unwrap();
        reader.join().unwrap();
        if let Some(line) = &got {
            assert_eq!(line, "Abc\n");
        }
        got.is_some()
    }

    #[test]
    fn changes_output_buffering() {
        lib_path();
        if !preload_works() {
            return;
        }
        assert!(flushes_each_line(&["-oL", "sed", "s/a/A/"]));
        assert!(flushes_each_line(&["-o0", "sed", "s/a/A/"]));
    }

    #[test]
    fn changes_input_buffering() {
        lib_path();
        if !preload_works() {
            return;
        }
        // バッファリングしなければ、sed は 1 行目だけを読んで終わり、残りを cat が読む
        let mut child = command(&["-i0", "sh", "-c", "sed 1q; cat"], &[])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"a\nb\n").unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(String::from_utf8(out.stdout).unwrap(), "a\nb\n");
    }
}
