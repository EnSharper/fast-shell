//! `tee` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `tee` の出力に合わせている。

use fsh_testutil::{stderr_of, workdir};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_tee");

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(dir)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", "C")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

/// 標準入力に `stdin` を与えて実行する。
fn tee_in(dir: &Path, args: &[&str], stdin: &[u8]) -> Output {
    let mut child = command(dir, args).stdin(Stdio::piped()).spawn().unwrap();
    // 出力が大きい場合に詰まらないよう、標準入力は別スレッドで書く
    let mut child_stdin = child.stdin.take().unwrap();
    let stdin = stdin.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = child_stdin.write_all(&stdin);
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    out
}

/// OS のエラーメッセージ (Windows では OS の文言になる)。
fn os_message(code: i32) -> String {
    fsh_common::io_error_message(&std::io::Error::from_raw_os_error(code))
}

/// 親ディレクトリが無いパスを開いたときのエラー
/// (Unix は ENOENT、Windows は ERROR_PATH_NOT_FOUND)。
fn path_not_found() -> String {
    os_message(if cfg!(windows) { 3 } else { 2 })
}

/// 読み手が終了したパイプへの書き込みのエラー (Unix は EPIPE、Windows は ERROR_NO_DATA)。
fn broken_pipe() -> String {
    os_message(if cfg!(windows) { 232 } else { 32 })
}

fn read(path: PathBuf) -> Vec<u8> {
    std::fs::read(path).unwrap()
}

#[test]
fn copies_stdin_to_stdout_and_files() {
    let dir = workdir!("copy");
    let data: Vec<u8> = (0..=255u8).cycle().take(1_000_000).collect();
    let out = tee_in(&dir, &["a", "b"], &data);
    assert_eq!(out.stdout, data);
    assert_eq!(stderr_of(&out), "");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(read(dir.join("a")), data);
    assert_eq!(read(dir.join("b")), data);

    // ファイル無し・空の入力
    let out = tee_in(&dir, &[], b"");
    assert_eq!(
        (out.stdout.as_slice(), out.status.code()),
        (&b""[..], Some(0))
    );
}

#[test]
fn truncates_or_appends() {
    let dir = workdir!("append");
    std::fs::write(dir.join("f"), b"old\n").unwrap();
    let out = tee_in(&dir, &["f"], b"new\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(read(dir.join("f")), b"new\n");

    let out = tee_in(&dir, &["-a", "f", "--append"], b"more");
    assert_eq!(out.stdout, b"more");
    assert_eq!(read(dir.join("f")), b"new\nmore");

    // 同じファイルを 2 回指定すると、追記ではそれぞれが書き込む
    let out = tee_in(&dir, &["-a", "f", "f"], b"x");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(read(dir.join("f")), b"new\nmorexx");
    // 切り詰める場合は同じ位置に書くので 1 回分になる
    let out = tee_in(&dir, &["f", "f"], b"y");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(read(dir.join("f")), b"y");
}

#[test]
fn dash_is_a_file() {
    let dir = workdir!("dash");
    let out = tee_in(&dir, &["-"], b"data");
    assert_eq!(out.stdout, b"data");
    assert_eq!(read(dir.join("-")), b"data");
}

#[test]
fn open_failure_continues_with_other_outputs() {
    let dir = workdir!("open-fail");
    let out = tee_in(&dir, &["a", "nodir/x", "b"], b"data");
    assert_eq!(out.stdout, b"data");
    assert_eq!(
        stderr_of(&out),
        format!("tee: nodir/x: {}\n", path_not_found())
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(read(dir.join("a")), b"data");
    assert_eq!(read(dir.join("b")), b"data");
}

#[test]
fn open_failure_exits_in_exit_mode() {
    let dir = workdir!("open-exit");
    for mode in ["--output-error=exit", "--output-error=exit-nopipe"] {
        let out = tee_in(&dir, &[mode, "a", "nodir/x", "b"], b"data");
        assert_eq!(out.stdout, b"");
        assert_eq!(
            stderr_of(&out),
            format!("tee: nodir/x: {}\n", path_not_found())
        );
        assert_eq!(out.status.code(), Some(1));
        // それより前のファイルは作成済み、後のファイルは開かない
        assert_eq!(read(dir.join("a")), b"");
        assert!(!dir.join("b").exists());
    }
}

#[test]
fn directory_output() {
    let dir = workdir!("dir-out");
    std::fs::create_dir(dir.join("d")).unwrap();
    let out = tee_in(&dir, &["d"], b"data");
    assert_eq!(out.stdout, b"data");
    assert_eq!(stderr_of(&out), "tee: d: Is a directory\n");
    assert_eq!(out.status.code(), Some(1));
}

#[cfg(unix)]
#[test]
fn read_error() {
    let dir = workdir!("read-error");
    let out = command(&dir, &["f"])
        .stdin(std::fs::File::open(&dir).unwrap())
        .output()
        .unwrap();
    assert_eq!(stderr_of(&out), "tee: read error: Is a directory\n");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(read(dir.join("f")), b"");
}

#[cfg(target_os = "linux")]
#[test]
fn write_error_continues() {
    let dir = workdir!("write-error");
    for (args, rc) in [
        (&["/dev/full", "f"][..], 1),
        (&["-p", "/dev/full", "f"][..], 1),
        (&["--output-error=warn", "/dev/full", "f"][..], 1),
    ] {
        let out = tee_in(&dir, args, b"data\n");
        assert_eq!(out.stdout, b"data\n");
        assert_eq!(stderr_of(&out), "tee: /dev/full: No space left on device\n");
        assert_eq!(out.status.code(), Some(rc));
        assert_eq!(read(dir.join("f")), b"data\n");
    }
    // exit モードでは直ちに終了する (標準出力は先に書き込まれる)
    let out = tee_in(&dir, &["--output-error=exit", "/dev/full", "g"], b"data\n");
    assert_eq!(out.stdout, b"data\n");
    assert_eq!(stderr_of(&out), "tee: /dev/full: No space left on device\n");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(read(dir.join("g")), b"");
}

/// 標準出力の読み手が先に終了した場合の動作を、モードごとに確認する。
#[test]
fn broken_stdout_pipe() {
    let dir = workdir!("broken-pipe");
    let data: Vec<u8> = (0..=255u8).cycle().take(4_000_000).collect();
    let epipe = format!("tee: 'standard output': {}\n", broken_pipe());
    // (引数, 終了コード, 標準エラー, ファイルに全部書くか)
    let cases: [(&str, i32, &str, bool); 6] = [
        // GNU は SIGPIPE で終了する。本実装は静かに終了コード 0 で終了する
        ("", 0, "", false),
        ("-p", 0, "", true),
        ("--output-error=warn-nopipe", 0, "", true),
        ("--output-error=exit-nopipe", 0, "", true),
        ("--output-error=warn", 1, &epipe, true),
        ("--output-error=exit", 1, &epipe, false),
    ];
    for (opt, rc, err, all) in cases {
        let file = dir.join("f");
        let _ = std::fs::remove_file(&file);
        let mut args = vec!["f"];
        if !opt.is_empty() {
            args.insert(0, opt);
        }
        let mut child = command(&dir, &args).stdin(Stdio::piped()).spawn().unwrap();
        drop(child.stdout.take());
        let mut child_stdin = child.stdin.take().unwrap();
        let input = data.clone();
        let writer = std::thread::spawn(move || {
            let _ = child_stdin.write_all(&input);
        });
        let out = child.wait_with_output().unwrap();
        writer.join().unwrap();
        assert_eq!(stderr_of(&out), err, "{opt}");
        assert_eq!(out.status.code(), Some(rc), "{opt}");
        let written = read(file).len();
        if all {
            assert_eq!(written, data.len(), "{opt}");
        } else {
            assert!(written < data.len(), "{opt}");
        }
    }
}

#[test]
fn usage_errors() {
    let dir = workdir!("usage");
    let out = tee_in(&dir, &["-x"], b"");
    assert_eq!(
        stderr_of(&out),
        "tee: invalid option -- 'x'\nTry 'tee --help' for more information.\n"
    );
    assert_eq!(out.status.code(), Some(1));

    let out = tee_in(&dir, &["--output-error=e"], b"");
    assert_eq!(
        stderr_of(&out),
        "tee: ambiguous argument 'e' for '--output-error'\n\
         Valid arguments are:\n  - 'warn'\n  - 'warn-nopipe'\n  - 'exit'\n  - 'exit-nopipe'\n\
         Try 'tee --help' for more information.\n"
    );
    assert_eq!(out.status.code(), Some(1));

    let out = tee_in(&dir, &["-pwarn"], b"");
    assert_eq!(
        stderr_of(&out),
        "tee: invalid option -- 'w'\nTry 'tee --help' for more information.\n"
    );
}

#[test]
fn help_and_version() {
    fsh_testutil::assert_help(
        BIN,
        &["--help", "--output-error=x"],
        "Usage: tee [OPTION]... [FILE]...\n",
    );
    fsh_testutil::assert_version(BIN, &["--version"], "tee");
}

#[test]
fn options_after_operands() {
    let dir = workdir!("permute");
    std::fs::write(dir.join("f"), b"old\n").unwrap();
    let out = tee_in(&dir, &["f", "-a"], b"new\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(read(dir.join("f")), b"old\nnew\n");

    // POSIXLY_CORRECT では最初のオペランド以降はすべてファイル名
    let out = command(&dir, &["f", "-a"])
        .env("POSIXLY_CORRECT", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(read(dir.join("f")), b"");
    assert_eq!(read(dir.join("-a")), b"");
}

#[cfg(unix)]
#[test]
fn quotes_file_names() {
    let dir = workdir!("quote");
    let out = tee_in(&dir, &["nodir/a b"], b"");
    assert_eq!(
        stderr_of(&out),
        format!("tee: 'nodir/a b': {}\n", path_not_found())
    );
    let out = command(&dir, &["nodir/\u{e9}"])
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(
        stderr_of(&out),
        format!("tee: nodir/\u{e9}: {}\n", path_not_found())
    );
}

/// 標準入力が通常ファイルの場合 (Linux ではファイルが無ければカーネル内コピーを使う)。
#[test]
fn regular_file_input() {
    let dir = workdir!("file-input");
    let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(dir.join("in"), &data).unwrap();
    for args in [&[][..], &["a"][..], &["a", "b"][..]] {
        let out = command(&dir, args)
            .stdin(std::fs::File::open(dir.join("in")).unwrap())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0));
        assert_eq!(out.stdout, data);
        for name in args {
            assert_eq!(read(dir.join(name)), data);
        }
    }
}

/// `-p` では、入力が来ないまま標準出力の読み手が終了したことを poll で検出し、
/// 出力先がすべて無くなるので終了する (ファイルを指定すると、GNU と同じく入力の終わりまで
/// ファイルに書き続ける)。
#[cfg(unix)]
#[test]
fn nopipe_detects_broken_output_while_waiting() {
    let dir = workdir!("poll");
    let mut child = command(&dir, &["-p"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    // 標準入力は開いたまま何も書かず、標準出力の読み手だけを閉じる
    let child_stdin = child.stdin.take().unwrap();
    drop(child.stdout.take());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            panic!("tee -p did not exit after the output pipe was closed");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    drop(child_stdin);
    assert_eq!(status.code(), Some(0));
}

/// パイプからの入力を 1 つのファイルへ書く場合 (Linux では splice。`-a` では splice が
/// 失敗して read/write に切り替える) も内容が一致する。
#[test]
fn pipe_input_single_file() {
    let dir = workdir!("single-file");
    let data: Vec<u8> = (0..5_000_000u32).map(|i| (i % 253) as u8).collect();
    let out = tee_in(&dir, &["f"], &data);
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stdout == data);
    assert!(read(dir.join("f")) == data);

    std::fs::write(dir.join("g"), b"head").unwrap();
    let out = tee_in(&dir, &["-a", "g"], &data);
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stdout == data);
    let mut expected = b"head".to_vec();
    expected.extend_from_slice(&data);
    assert!(read(dir.join("g")) == expected);

    // 書き込み先がファイル 1 つだけ (標準出力は /dev/null 等の非パイプ)
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let mut child = command(&dir, &["h"])
        .stdin(Stdio::piped())
        .stdout(std::fs::OpenOptions::new().write(true).open(null).unwrap())
        .spawn()
        .unwrap();
    let mut child_stdin = child.stdin.take().unwrap();
    let input = data.clone();
    let writer = std::thread::spawn(move || {
        let _ = child_stdin.write_all(&input);
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(read(dir.join("h")) == data);
}

/// 書き込みは成功し、終了時の標準出力の `close` で初めて失敗が分かった場合も、GNU と同じく失敗として報告する。
#[test]
fn stdout_close_errors_are_reported() {
    let dir = fsh_testutil::workdir!("stdout_close_errors");
    std::fs::write(dir.join("in"), "a\n").unwrap();
    let args = &["o"];
    let Some(out) = fsh_testutil::run_with_close_failure(BIN, args, &dir, "so", Some("so")) else {
        return;
    };
    assert_eq!(out.stderr, "tee: write error: Input/output error\n");
    assert_eq!(out.code, Some(1));
}

/// `splice` で大きくコピーするとき、既定の容量のパイプを広げる (`fsh_common::pipegrow`)。
#[cfg(target_os = "linux")]
#[test]
fn splice_grows_the_pipes() {
    let dir = workdir!("pipe-capacity");
    let input = b"0123456789abcdef".repeat(100_000);
    // 出力先が標準出力だけ (splice)・ファイルが 1 つ (tee と splice)・2 つ (tee と read/write)
    for args in [&[][..], &["f"], &["f", "g"]] {
        let mut cmd = Command::new(BIN);
        cmd.args(args).current_dir(&dir);
        let Some((stdin, stdout, out)) = fsh_testutil::pipe_capacities(cmd, &input) else {
            return;
        };
        assert_eq!((stdin, stdout), (256 << 10, 256 << 10), "{args:?}");
        assert!(out == input, "{args:?}");
        for f in args {
            assert!(read(dir.join(f)) == input, "{args:?} {f}");
        }
    }
}

/// read/write で書く場合も、大きな書き込みが続いたら出力のパイプを広げる。
#[cfg(target_os = "linux")]
#[test]
fn large_writes_grow_the_output_pipe() {
    let dir = workdir!("write-capacity");
    let input = b"0123456789abcdef".repeat(100_000);
    std::fs::write(dir.join("large"), &input).unwrap();
    std::fs::write(dir.join("small"), &input[..10_000]).unwrap();
    for args in ["/dev/null", "f g", "-p f", "--output-error=exit f"] {
        for (name, expected) in [("large", 256 << 10), ("small", 64 << 10)] {
            // 標準入力が通常ファイルなら `tee(2)` は使えない
            let mut cmd = Command::new("sh");
            cmd.args(["-c", &format!("exec \"$0\" {args} < {name}"), BIN])
                .current_dir(&dir);
            let Some((_, stdout, out)) = fsh_testutil::pipe_capacities(cmd, b"") else {
                return;
            };
            assert_eq!(stdout, expected, "{args} {name}");
            let data = read(dir.join(name));
            assert!(out == data, "{args} {name}");
            if args.contains('f') {
                assert!(read(dir.join("f")) == data, "{args} {name}");
            }
        }
    }
}

/// 端末・ソケット・パイプから読む場合、次の入力を待つ間も、書いたデータを読み手が読める。
#[cfg(target_os = "linux")]
#[test]
fn data_arrives_while_waiting_for_input() {
    fsh_testutil::assert_data_arrives_while_waiting(|| Command::new(BIN));
    fsh_testutil::assert_data_arrives_while_waiting(|| {
        let mut cmd = Command::new(BIN);
        cmd.args(["/dev/null"]);
        cmd
    });
    fsh_testutil::assert_data_arrives_while_waiting(|| {
        let mut cmd = Command::new(BIN);
        cmd.args(["-p"]);
        cmd
    });
}

/// ソケットの入力の終わりとエラーを、GNU と同じく read の結果で判断する。
#[cfg(target_os = "linux")]
#[test]
fn socket_inputs() {
    fsh_testutil::assert_socket_inputs(
        || Command::new(BIN),
        |e| (format!("tee: read error: {e}\n"), 1),
    );
}

/// 1 つのメッセージで送れない大きさの出力は、GNU と同じ単位に分けてソケットへ送る。
#[cfg(target_os = "linux")]
#[test]
fn long_messages() {
    let dir = fsh_testutil::fresh_dir(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("long_messages"),
    );
    let path = dir.join("f");
    let data = b"0123456\n".repeat(50_000);
    std::fs::write(&path, &data).expect("write");
    let mut cmd = Command::new(BIN);
    cmd.args([] as [&str; 0])
        .stdin(std::fs::File::open(&path).expect("open"));
    fsh_testutil::assert_long_messages(&mut cmd, 30000, &data, 8192);
}

/// 標準入出力の通常ファイルの位置を他のプロセスと共有していても、データが欠けたり重なったりしない。
#[cfg(target_os = "linux")]
#[test]
fn shared_file_offsets() {
    let cmd = || Command::new(BIN);
    fsh_testutil::assert_shared_output_keeps_data(cmd);
    fsh_testutil::assert_concurrent_writers_keep_data(cmd);
    fsh_testutil::assert_shared_input_is_read_once(cmd);
}

/// 標準出力のパイプに他の書き手がいても、入力を最後まで処理する。
///
/// `tee(2)` は、パイプの空きを待った後に他の書き手が先に埋めると 0 を返す。それを入力の終わりと
/// 誤ると、残りを失う。
#[cfg(target_os = "linux")]
#[test]
fn shared_output_pipe() {
    use std::io::Read;
    let dir = workdir!("shared-output-pipe");
    let data = fsh_testutil::numbered(8 << 20);
    for _ in 0..4 {
        let (mut out_r, out_w) = fsh_testutil::new_pipe();
        let mut child = Command::new(BIN)
            .arg("f")
            .current_dir(&dir)
            .stdin(Stdio::piped())
            .stdout(out_w.try_clone().unwrap())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut total = 0;
        std::thread::scope(|s| {
            s.spawn(|| stdin.write_all(&data).map(|()| drop(stdin)));
            s.spawn(|| {
                let mut out_w = out_w;
                out_w.write_all(&data).unwrap();
            });
            let mut buf = vec![0; 64 << 10];
            loop {
                match out_r.read(&mut buf).unwrap() {
                    0 => break,
                    n => total += n,
                }
            }
        });
        assert_eq!(child.wait().unwrap().code(), Some(0));
        assert_eq!(total, 2 * data.len());
        assert!(read(dir.join("f")) == data);
    }
}

/// 入力のパイプを他の読み手と共有していても、標準出力とファイルの内容は同じになる。
#[cfg(target_os = "linux")]
#[test]
fn shared_input_pipe() {
    use std::fs::File;
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;

    fn unread(pipe: &File) -> u64 {
        let mut n: libc::c_int = 0;
        // SAFETY: 有効な記述子と、書き込める c_int を渡す。
        assert_eq!(
            unsafe { libc::ioctl(pipe.as_raw_fd(), libc::FIONREAD as _, &raw mut n) },
            0
        );
        u64::try_from(n).unwrap()
    }

    let dir = workdir!("shared-input-pipe");
    // 読み手が読まない FIFO をファイルの代わりにして、標準出力への複製とファイルへの書き込みの間で止める
    let fifo = dir.join("fifo");
    assert!(Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap()
        .success());
    let mut fifo_r = File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(&fifo)
        .unwrap();
    // SAFETY: 有効な記述子に対する、ポインタを伴わない fcntl。
    assert_eq!(
        unsafe { libc::fcntl(fifo_r.as_raw_fd(), libc::F_SETFL, 0) },
        0
    );

    let data = fsh_testutil::numbered(200 << 10);
    let (mut in_r, mut in_w) = fsh_testutil::new_pipe();
    let mut child = Command::new(BIN)
        .arg("fifo")
        .current_dir(&dir)
        .stdin(in_r.try_clone().unwrap())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // tee が 1 度に多く移すよう、続けて書く
    in_w.write_all(&data).unwrap();
    fsh_testutil::wait_until_stable(u64::MAX, || unread(&in_r));
    drop(in_w);
    let mut other = Vec::new();
    in_r.read_to_end(&mut other).unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let (mut out, mut file) = (Vec::new(), Vec::new());
    std::thread::scope(|s| {
        s.spawn(|| stdout.read_to_end(&mut out).unwrap());
        fifo_r.read_to_end(&mut file).unwrap();
    });
    assert_eq!(child.wait().unwrap().code(), Some(0));
    assert_eq!(out.len(), file.len());
    assert!(out == file);
    fsh_testutil::assert_numbered_once(&[&out, &other], data.len());
}

/// 相手が止まっている間は、眠って CPU 時間を使わない。
#[cfg(target_os = "linux")]
#[test]
fn sleeps_while_peer_stalls() {
    for args in [&[][..], &["/dev/null"], &["/dev/null", "/dev/null"]] {
        let command = || {
            let mut cmd = Command::new(BIN);
            cmd.args(args);
            cmd
        };
        fsh_testutil::assert_sleeps_while_peer_stalls(command(), Some(command()));
    }
}
