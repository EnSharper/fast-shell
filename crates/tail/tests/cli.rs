//! `tail` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `tail` の出力に合わせている。
//! 追従 (`-f`) のテストは、`--pid` で指定したプロセスを終了させて止める。
//! 待ち時間に頼らないよう、出力が期待どおりになるまで (上限付きで) 待ってから次の操作をする。

use fsh_testutil::{stderr_of, workdir};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_tail");

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(dir)
        .env_remove("POSIXLY_CORRECT")
        .env_remove("_POSIX2_VERSION")
        .env("LC_ALL", "C");
    cmd
}

fn tail_in(dir: &Path, args: &[&str], stdin: &[u8]) -> Output {
    let mut child = command(dir, args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // 出力が大きい場合に詰まらないよう、標準入力は別スレッドで書く。
    // 標準入力を読まない場合に書き込みが EPIPE になっても無視する
    let mut child_stdin = child.stdin.take().unwrap();
    let stdin = stdin.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = child_stdin.write_all(&stdin);
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    out
}

/// 標準入力 (パイプ) から読み、(標準出力, 終了コード) を返す。標準エラーは空であること。
fn tail_stdin(args: &[&str], stdin: &[u8]) -> (Vec<u8>, i32) {
    let out = tail_in(Path::new("."), args, stdin);
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    (out.stdout, out.status.code().unwrap())
}

fn stdout_of(args: &[&str], stdin: &[u8]) -> Vec<u8> {
    let (out, code) = tail_stdin(args, stdin);
    assert_eq!(code, 0, "{args:?}");
    out
}

fn numbered(range: std::ops::RangeInclusive<u32>) -> Vec<u8> {
    range
        .map(|i| format!("{i}\n"))
        .collect::<String>()
        .into_bytes()
}

#[test]
fn default_ten_lines() {
    assert_eq!(stdout_of(&[], &numbered(1..=20)), numbered(11..=20));
    assert_eq!(stdout_of(&[], &numbered(1..=3)), numbered(1..=3));
    assert_eq!(stdout_of(&[], b""), b"");
    assert_eq!(stdout_of(&["-"], b"a\nb"), b"a\nb");
}

#[test]
fn lines_option() {
    let input = numbered(1..=20);
    assert_eq!(stdout_of(&["-n", "3"], &input), numbered(18..=20));
    assert_eq!(stdout_of(&["-n3"], &input), numbered(18..=20));
    assert_eq!(stdout_of(&["--lines=-2"], &input), numbered(19..=20));
    assert_eq!(stdout_of(&["-n", "+18"], &input), numbered(18..=20));
    // +0 は +1 と同じ
    assert_eq!(stdout_of(&["-n", "+0"], &input), input);
    assert_eq!(stdout_of(&["-n", "0"], &input), b"");
    // 改行で終わらない最後の行も 1 行と数える
    assert_eq!(stdout_of(&["-n", "2"], b"a\nb\nc"), b"b\nc");
    assert_eq!(stdout_of(&["-n", "1"], b"a\n\n"), b"\n");
    // 接尾辞
    let many = numbered(1..=3000);
    assert_eq!(stdout_of(&["-n", "1k"], &many), numbered(1977..=3000));
    assert_eq!(stdout_of(&["-n", "+2b"], &many), numbered(1024..=3000));
}

#[test]
fn bytes_option() {
    assert_eq!(stdout_of(&["-c", "3"], b"abcdef"), b"def");
    assert_eq!(stdout_of(&["-c", "+3"], b"abcdef"), b"cdef");
    assert_eq!(stdout_of(&["-c", "100"], b"abc"), b"abc");
    assert_eq!(stdout_of(&["--bytes", "0"], b"abc"), b"");
    assert_eq!(stdout_of(&["-c", "+100"], b"abc"), b"");
}

#[test]
fn zero_terminated() {
    assert_eq!(stdout_of(&["-z", "-n", "2"], b"a\0b\nc\0d"), b"b\nc\0d");
    assert_eq!(stdout_of(&["-zn+2"], b"a\0b\0"), b"b\0");
}

#[test]
fn obsolete_forms() {
    let input = numbered(1..=20);
    assert_eq!(stdout_of(&["-3"], &input), numbered(18..=20));
    assert_eq!(stdout_of(&["+19"], &input), numbered(19..=20));
    assert_eq!(stdout_of(&["-3c"], b"abcdef"), b"def");
    assert_eq!(stdout_of(&["+3c"], b"abcdef"), b"cdef");
    assert_eq!(stdout_of(&["-1b"], &vec![b'x'; 600]), vec![b'x'; 512]);
    assert_eq!(stdout_of(&["-l"], &input), numbered(11..=20));

    let out = tail_in(Path::new("."), &["-3", "a", "b"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr_of(&out),
        "tail: option used in invalid context -- 3\n"
    );
    let out = tail_in(Path::new("."), &["-99999999999999999999"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr_of(&out),
        "tail: invalid number: '-99999999999999999999': Numerical result out of range\n"
    );
}

#[test]
fn obsolete_forms_and_posix_version() {
    let dir = workdir!("posixver");
    fs::write(dir.join("+2"), b"file named plus two\n").unwrap();
    let out = command(&dir, &["+2"])
        .env("_POSIX2_VERSION", "200112")
        .output()
        .unwrap();
    assert_eq!(out.stdout, b"file named plus two\n");
    let out = command(&dir, &["+2"])
        .stdin(File::open(dir.join("+2")).unwrap())
        .output()
        .unwrap();
    assert_eq!(out.stdout, b"");
}

#[test]
fn multiple_files_with_headers() {
    let dir = workdir!("multi");
    fs::write(dir.join("a"), b"A1\nA2\n").unwrap();
    fs::write(dir.join("b"), b"B\n").unwrap();
    let out = tail_in(&dir, &["-n", "1", "a", "-", "b"], b"in\n");
    assert_eq!(
        out.stdout,
        b"==> a <==\nA2\n\n==> standard input <==\nin\n\n==> b <==\nB\n"
    );
    assert_eq!(out.status.code(), Some(0));
    let out = tail_in(&dir, &["-q", "a", "b"], b"");
    assert_eq!(out.stdout, b"A1\nA2\nB\n");
    let out = tail_in(&dir, &["-v", "-c2", "b"], b"");
    assert_eq!(out.stdout, b"==> b <==\nB\n");
}

#[test]
fn missing_file_and_directory() {
    let dir = workdir!("errors");
    fs::write(dir.join("a"), b"A\n").unwrap();
    fs::create_dir(dir.join("sub")).unwrap();
    let out = tail_in(&dir, &["missing", "a", "sub", "a b"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stdout.clone()).unwrap(),
        "==> a <==\nA\n\n==> sub <==\n"
    );
    let err = stderr_of(&out);
    let lines: Vec<&str> = err.lines().collect();
    assert_eq!(lines.len(), 3, "{err}");
    assert!(
        lines[0].starts_with("tail: cannot open 'missing' for reading: "),
        "{err}"
    );
    assert_eq!(lines[1], "tail: error reading 'sub': Is a directory");
    assert!(
        lines[2].starts_with("tail: cannot open 'a b' for reading: "),
        "{err}"
    );
    // 何も出力しない場合はファイルを開かない
    let out = tail_in(&dir, &["-n", "0", "missing"], b"");
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty());
}

#[test]
fn usage_errors() {
    let out = tail_in(Path::new("."), &["-x"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        stderr_of(&out),
        "tail: invalid option -- 'x'\nTry 'tail --help' for more information.\n"
    );
    let out = tail_in(Path::new("."), &["-n", "1x"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stderr_of(&out), "tail: invalid number of lines: '1x'\n");
    let out = tail_in(Path::new("."), &["--follow=bogus"], b"");
    assert_eq!(
        stderr_of(&out),
        "tail: invalid argument 'bogus' for '--follow'\nValid arguments are:\n  - 'descriptor'\n  - 'name'\nTry 'tail --help' for more information.\n"
    );
    let out = tail_in(Path::new("."), &["-F", "-"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stderr_of(&out), "tail: cannot follow '-' by name\n");
    let out = tail_in(Path::new("."), &["--retry", "-n", "1"], b"x\n");
    assert_eq!(out.stdout, b"x\n");
    assert_eq!(
        stderr_of(&out),
        "tail: warning: --retry ignored; --retry is useful only when following\n"
    );
}

/// `-s` の値 (期待値は GNU tail 9.4 の結果)。
#[test]
fn sleep_interval_values() {
    for ok in [
        "1",
        "0.5",
        "1e-1",
        "0x1p-2",
        "inf",
        " 1",
        "-0",
        "1e-400",
        "0x1p-1074",
    ] {
        for args in [vec!["-s", ok], vec!["--sleep-interval", ok]] {
            assert_eq!(stdout_of(&args, b"x\n"), b"x\n", "{args:?}");
        }
    }
    // 不正な値・あふれ・0 以外の値 (非正規化数) へのアンダーフロー
    for bad in [
        "1e-310",
        "0x1.8p-1074",
        "2.2250738585072012e-308",
        "1e309",
        "nan",
        "-1",
        "1 ",
        "1x",
        "",
    ] {
        let out = tail_in(Path::new("."), &["-s", bad], b"x\n");
        assert_eq!(out.status.code(), Some(1), "{bad:?}");
        assert!(out.stdout.is_empty(), "{bad:?}");
        assert_eq!(
            stderr_of(&out),
            format!("tail: invalid number of seconds: '{bad}'\n")
        );
    }
}

#[test]
fn help_and_version() {
    fsh_testutil::assert_help(BIN, &["--help"], "Usage: tail [OPTION]... [FILE]...\n");
    fsh_testutil::assert_version(BIN, &["--version"], "tail");
}

/// 素朴な実装による期待値。
fn naive(data: &[u8], count_lines: bool, from_start: bool, n: usize, delim: u8) -> Vec<u8> {
    if !count_lines {
        return if from_start {
            data[(n.max(1) - 1).min(data.len())..].to_vec()
        } else {
            data[data.len().saturating_sub(n)..].to_vec()
        };
    }
    let mut lines: Vec<&[u8]> = data.split_inclusive(|&b| b == delim).collect();
    if from_start {
        lines.drain(..(n.max(1) - 1).min(lines.len()));
    } else {
        lines.drain(..lines.len().saturating_sub(n));
    }
    lines.concat()
}

/// 大きな入力をファイル・パイプ・パイプ扱いのファイルで読み、素朴な実装と比べる。
#[test]
fn large_inputs_match_naive_implementation() {
    let dir = workdir!("large");
    let mut seed = 0x1234_5678u32;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    let mut data = Vec::new();
    while data.len() < 3_000_000 {
        let len = (next() % 200) as usize;
        data.extend((0..len).map(|i| b'a' + (i % 26) as u8));
        data.push(if next() % 50 == 0 { 0 } else { b'\n' });
    }
    data.extend_from_slice(b"no newline at the end");
    fs::write(dir.join("big"), &data).unwrap();

    for (count_lines, opt) in [(true, "-n"), (false, "-c")] {
        for n in [1usize, 10, 1000, 30_000, 2_000_000, 5_000_000] {
            for from_start in [false, true] {
                let arg = format!("{}{n}", if from_start { "+" } else { "" });
                let expected = naive(&data, count_lines, from_start, n, b'\n');
                for extra in [&[][..], &["---presume-input-pipe"][..]] {
                    let mut args = vec![opt, &arg, "big"];
                    args.extend_from_slice(extra);
                    let out = tail_in(&dir, &args, b"");
                    assert!(out.stdout == expected, "{args:?}");
                }
                let out = tail_in(&dir, &[opt, &arg], &data);
                assert!(out.stdout == expected, "stdin {opt} {arg}");
            }
        }
    }
    let expected = naive(&data, true, false, 100, 0);
    let out = tail_in(&dir, &["-z", "-n", "100", "big"], b"");
    assert!(out.stdout == expected);
}

/// 標準入力が通常ファイルで、位置が途中にある場合はそこから後ろだけが対象になる。
#[test]
fn stdin_regular_file_with_offset() {
    use std::io::{Seek, SeekFrom};
    let dir = workdir!("offset");
    let data = numbered(1..=5000);
    fs::write(dir.join("f"), &data).unwrap();
    let second_line = 100 + data[100..].iter().position(|&b| b == b'\n').unwrap() + 1;
    for (args, expected) in [
        (&["-n", "100000"][..], &data[100..]),
        (&["-n", "+2"][..], &data[second_line..]),
        (&["-c", "100000"][..], &data[100..]),
        (&["-c", "10"][..], &data[data.len() - 10..]),
    ] {
        let mut f = File::open(dir.join("f")).unwrap();
        f.seek(SeekFrom::Start(100)).unwrap();
        let out = command(&dir, args).stdin(f).output().unwrap();
        assert!(out.stdout == expected, "{args:?}");
    }
}

#[cfg(unix)]
#[test]
fn broken_pipe_exits_quietly() {
    let dir = workdir!("epipe");
    fs::write(dir.join("big"), vec![b'z'; 5_000_000]).unwrap();
    for args in [&["-c", "+1", "big"][..], &["-n", "+1", "big"][..]] {
        let mut child = command(&dir, args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut first = [0u8; 1];
        child.stdout.take().unwrap().read_exact(&mut first).unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        assert!(out.stderr.is_empty(), "{}", stderr_of(&out));
    }
}

/// 複数のファイルの短い出力をまとめて書き出しても、エラーとの順序が変わらない。
#[cfg(unix)]
#[test]
fn errors_stay_in_order_with_small_outputs() {
    let dir = workdir!("order");
    let mut args = vec!["-n1".to_owned(), "-q".to_owned()];
    let mut expected = Vec::new();
    for i in 0..300 {
        fs::write(dir.join(format!("f{i}")), format!("line {i}\n")).unwrap();
        args.push(format!("f{i}"));
        expected.extend(format!("line {i}\n").bytes());
        if i % 100 == 50 {
            args.push(format!("missing{i}"));
            expected.extend(format!("tail: cannot open 'missing{i}' for reading: ").bytes());
            expected.extend(NOT_FOUND.bytes());
        }
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let log = File::create(dir.join("log")).unwrap();
    let status = command(&dir, &args)
        .stdin(Stdio::null())
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(1));
    let got = fs::read(dir.join("log")).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&got),
        String::from_utf8_lossy(&expected)
    );
}

/// sysfs のファイルは、実際のデータより大きい大きさ (4096) を報告する。
#[cfg(target_os = "linux")]
#[test]
fn sysfs_file_shorter_than_reported() {
    let path = "/sys/class/net/lo/mtu";
    // sysfs が無い環境では飛ばす
    let Ok(data) = fs::read(path) else { return };
    assert_ne!(data, b"");
    for args in [
        &[path][..],
        &["-n1", path],
        &["-n+1", path],
        &["-c100", path],
        &["-c+1", path],
    ] {
        assert_eq!(stdout_of(args, b""), data, "{args:?}");
    }
    let mut two = format!("==> {path} <==\n").into_bytes();
    two.extend(&data);
    let two = [&two[..], b"\n", &two].concat();
    assert_eq!(stdout_of(&["-n1", path, path], b""), two);
}

/// 存在しないファイルのエラー。
#[cfg(unix)]
const NOT_FOUND: &str = "No such file or directory\n";

/// 標準入力のパイプを待つ前に、それまでの出力を書き出す。
#[test]
fn small_outputs_are_written_before_waiting_for_stdin() {
    let dir = workdir!("wait");
    fs::write(dir.join("a"), b"a\n").unwrap();
    fs::write(dir.join("b"), b"b\n").unwrap();
    let mut child = command(&dir, &["-n1", "a", "b", "-", "a"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let before = b"==> a <==\na\n\n==> b <==\nb\n\n==> standard input <==\n";
    let mut got = vec![0; before.len()];
    // 標準入力はまだ開いていて、何も書いていない
    stdout.read_exact(&mut got).unwrap();
    assert_eq!(got, before);
    child.stdin.take().unwrap().write_all(b"in\n").unwrap();
    got.clear();
    stdout.read_to_end(&mut got).unwrap();
    assert_eq!(got, b"in\n\n==> a <==\na\n");
    assert_eq!(child.wait().unwrap().code(), Some(0));
}

#[cfg(unix)]
mod terminal {
    use super::*;
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::sync::mpsc;

    /// 擬似端末の (主側, 従側)。
    fn openpty() -> (File, OwnedFd) {
        let (mut master, mut slave) = (0, 0);
        // SAFETY: 出力先の 2 つの int を渡し、名前・端末設定・大きさは渡さない (NULL)。
        let r = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(r, 0);
        // SAFETY: openpty が開いた fd で、他の誰も所有していない。
        unsafe { (File::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) }
    }

    /// `child` が待っている間に `from` へ出力された、`expected` と同じ長さのデータを確かめる。
    /// 10 秒待っても出なければ `child` を終了させて失敗する。
    fn expect_while_waiting(
        child: &mut Child,
        mut from: impl Read + Send + 'static,
        expected: &str,
    ) {
        let (tx, rx) = mpsc::channel();
        let mut buf = vec![0; expected.len()];
        std::thread::spawn(move || {
            let ok = from.read_exact(&mut buf).is_ok();
            // 結果を受け取るまで `from` を閉じない
            let _ = tx.send((ok, buf, from));
        });
        let got = rx.recv_timeout(Duration::from_secs(10));
        let running = child.try_wait().unwrap().is_none();
        let _ = child.kill();
        child.wait().unwrap();
        let (ok, buf, _from) = got.expect("出力が溜められたままになっている");
        assert!(ok);
        assert_eq!(String::from_utf8(buf).unwrap(), expected);
        assert!(running);
    }

    /// 端末への出力は、書き手のいない FIFO を開いて待つ間も溜めない。
    #[test]
    fn terminal_output_is_not_held_while_opening_fifo() {
        let dir = workdir!("tty-fifo");
        fs::write(dir.join("a"), b"1\n2\n3").unwrap();
        let fifo = std::ffi::CString::new(dir.join("ff").to_str().unwrap()).unwrap();
        // SAFETY: NUL で終わる文字列を渡している。
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let (master, slave) = openpty();
        let mut child = command(&dir, &["-n2", "a", "ff"])
            .stdin(Stdio::null())
            .stdout(slave)
            .spawn()
            .unwrap();
        expect_while_waiting(&mut child, master, "==> a <==\r\n2\r\n3");
    }

    /// 端末・ソケット・パイプからコピーする場合、次の入力を待つ間も、書いたデータを読み手が読める。
    #[cfg(target_os = "linux")]
    #[test]
    fn data_arrives_while_waiting_for_input() {
        let dir = workdir!("wait-copy");
        fsh_testutil::assert_data_arrives_while_waiting(|| command(&dir, &["-c+1", "-"]));
    }

    /// 入力の終わりまでコピーする間も、読んだ分をすぐに書き出す (パイプ・端末から、
    /// パイプ・端末へ)。
    #[test]
    fn copied_data_is_not_held_while_waiting() {
        let dir = workdir!("tty-copy");
        for (tty_in, tty_out) in [(true, true), (false, true), (true, false), (false, false)] {
            let mut cmd = command(&dir, &["-n+1", "-"]);
            let in_pty = tty_in.then(openpty);
            cmd.stdin(match &in_pty {
                Some((_, slave)) => slave.try_clone().unwrap().into(),
                None => Stdio::piped(),
            });
            let out_pty = tty_out.then(openpty);
            cmd.stdout(match &out_pty {
                Some((_, slave)) => slave.try_clone().unwrap().into(),
                None => Stdio::piped(),
            });
            let mut child = cmd.spawn().unwrap();
            let mut pipe = child.stdin.take();
            match (&in_pty, &mut pipe) {
                (Some((master, _)), _) => (&*master).write_all(b"one\n").unwrap(),
                (None, pipe) => pipe.as_mut().unwrap().write_all(b"one\n").unwrap(),
            }
            match out_pty {
                Some((master, _slave)) => expect_while_waiting(&mut child, master, "one\r\n"),
                None => {
                    let stdout = child.stdout.take().unwrap();
                    expect_while_waiting(&mut child, stdout, "one\n");
                }
            }
        }
    }

    /// カーネル内コピーを使えない、追記で開いたファイルへの出力も溜めない。
    #[test]
    fn copied_data_is_not_held_with_append() {
        let dir = workdir!("append-copy");
        let log = File::options()
            .create(true)
            .append(true)
            .open(dir.join("log"))
            .unwrap();
        let mut child = command(&dir, &["-n+1", "-"])
            .stdin(Stdio::piped())
            .stdout(log)
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(b"one\n").unwrap();
        let start = Instant::now();
        while fs::read(dir.join("log")).unwrap() != b"one\n" {
            if start.elapsed() > Duration::from_secs(10) {
                let _ = child.kill();
                panic!("出力が溜められたままになっている");
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(stdin);
        assert_eq!(child.wait().unwrap().code(), Some(0));
    }
}

/// 溜めた出力の書き出しで読み手の終了に気付いたら、エラーを表示せずに静かに終了する。
#[cfg(unix)]
#[test]
fn broken_pipe_found_when_reporting_an_error() {
    let dir = workdir!("epipe-held");
    fs::write(dir.join("a"), b"a\n").unwrap();
    for last in ["missing", "a"] {
        let mut child = command(&dir, &["-q", "-n1", "-", "a", last])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // 標準入力の終わりを待っている間に、読み手を閉じる
        drop(child.stdout.take());
        drop(child.stdin.take());
        let out = child.wait_with_output().unwrap();
        assert_eq!(stderr_of(&out), "", "{last}");
        assert_eq!(out.status.code(), Some(0), "{last}");
    }
}

/// 出力先が入力の 1 つでも、GNU と同じくそれまでの短い出力はまだ読めない。
#[cfg(target_os = "linux")]
#[test]
fn output_is_one_of_the_inputs() {
    let dir = workdir!("self");
    fs::write(dir.join("a"), b"a\n").unwrap();
    fs::write(dir.join("out"), b"").unwrap();
    let out = fs::OpenOptions::new()
        .append(true)
        .open(dir.join("out"))
        .unwrap();
    let status = command(&dir, &["-n1", "a", "out", "a"])
        .stdout(out)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(0));
    assert_eq!(
        fs::read(dir.join("out")).unwrap(),
        b"==> a <==\na\n\n==> out <==\n\n==> a <==\na\n"
    );
}

/// 複数のファイルでも、書き込みの失敗を GNU と同じ時点・同じ文面で報告する。
#[cfg(target_os = "linux")]
#[test]
fn write_errors_with_multiple_files() {
    let dir = workdir!("full-multi");
    fs::write(dir.join("a"), b"a\n").unwrap();
    fs::write(dir.join("big"), vec![b'b'; 5000]).unwrap();
    let missing = "tail: cannot open 'missing' for reading: No such file or directory\n";
    for (args, expected) in [
        // バッファに収まれば終了時に報告する
        (
            &["-c9", "a", "a"][..],
            "tail: write error: No space left on device\n".to_owned(),
        ),
        // エラーの表示の前に書き出して失敗したら、終了時に原因を付けずに報告する
        (
            &["-c9", "a", "missing", "missing"][..],
            format!("{missing}{missing}tail: write error\n"),
        ),
        // その後にも出力があれば、原因を付ける
        (
            &["-c9", "a", "missing", "a"][..],
            format!("{missing}tail: write error: No space left on device\n"),
        ),
        // あふれたら、その場で終了する
        (
            &["-c4500", "a", "big", "missing"][..],
            "tail: error writing 'standard output': No space left on device\n".to_owned(),
        ),
    ] {
        let out = command(&dir, args)
            .stdout(fsh_testutil::dev_full())
            .output()
            .unwrap();
        assert_eq!(stderr_of(&out), expected, "{args:?}");
        assert_eq!(out.status.code(), Some(1), "{args:?}");
    }
}

/// 小さいファイルの `+NUM`・`-c` (まとめて書き出す)。
#[test]
fn many_small_files() {
    let dir = workdir!("many");
    let names: Vec<String> = (0..200).map(|i| format!("f{i}")).collect();
    let (mut from_second, mut last_bytes) = (Vec::new(), Vec::new());
    for (i, name) in names.iter().enumerate() {
        let data = numbered(1..=(i as u32 * 7) % 900);
        fs::write(dir.join(name), &data).unwrap();
        from_second.extend(naive(&data, true, true, 2, b'\n'));
        last_bytes.extend(naive(&data, false, false, 9, b'\n'));
    }
    for (opt, expected) in [("-n+2", from_second), ("-c9", last_bytes)] {
        let mut args = vec!["-q", opt];
        args.extend(names.iter().map(String::as_str));
        let out = tail_in(&dir, &args, b"");
        assert_eq!(out.status.code(), Some(0));
        assert!(out.stdout == expected, "{opt}");
    }
}

// ---- 追従 ----

/// 上限付きで待つ時間。
const TIMEOUT: Duration = Duration::from_secs(30);

/// 標準入力が閉じられるまで終了しないプロセス (`--pid` に渡す書き手の代わり)。
struct Writer(Child);

impl Writer {
    fn spawn() -> Self {
        // tail 自身を引数無しで起動すると、標準入力の終わりまで待つ
        Writer(
            Command::new(BIN)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
                .unwrap(),
        )
    }

    fn pid(&self) -> String {
        self.0.id().to_string()
    }

    fn finish(mut self) {
        drop(self.0.stdin.take());
        self.0.wait().unwrap();
    }
}

/// 起動中の `tail -f` と、その出力を集めるスレッド。
struct Follower {
    child: Child,
    stdout: Arc<Mutex<Vec<u8>>>,
    stderr: Arc<Mutex<Vec<u8>>>,
    /// 出力を集めるスレッド (パイプの終わりまで読むと終了する)。
    readers: Vec<JoinHandle<()>>,
}

impl Follower {
    fn spawn(dir: &Path, args: &[&str]) -> Self {
        let mut child = command(dir, args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let collect = |mut r: Box<dyn Read + Send>| {
            let buf = Arc::new(Mutex::new(Vec::new()));
            let b = Arc::clone(&buf);
            let handle = std::thread::spawn(move || {
                let mut chunk = [0u8; 4096];
                while let Ok(n) = r.read(&mut chunk) {
                    if n == 0 {
                        break;
                    }
                    b.lock().unwrap().extend_from_slice(&chunk[..n]);
                }
            });
            (buf, handle)
        };
        let (stdout, out_reader) = collect(Box::new(child.stdout.take().unwrap()));
        let (stderr, err_reader) = collect(Box::new(child.stderr.take().unwrap()));
        Follower {
            child,
            stdout,
            stderr,
            readers: vec![out_reader, err_reader],
        }
    }

    /// 標準出力 (と標準エラー) が条件を満たすまで待つ。
    fn wait_for(&self, what: &str, pred: impl Fn(&[u8], &str) -> bool) {
        let start = Instant::now();
        loop {
            let out = self.stdout.lock().unwrap().clone();
            let err = String::from_utf8_lossy(&self.stderr.lock().unwrap()).into_owned();
            if pred(&out, &err) {
                return;
            }
            assert!(
                start.elapsed() < TIMEOUT,
                "timed out waiting for {what}: stdout={:?} stderr={err:?}",
                String::from_utf8_lossy(&out)
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn wait_stdout(&self, expected: &[u8]) {
        self.wait_for(&String::from_utf8_lossy(expected), |out, _| out == expected);
    }

    /// 終了を待ち、(標準出力, 標準エラー, 終了コード) を返す。
    fn finish(mut self) -> (Vec<u8>, String, Option<i32>) {
        let start = Instant::now();
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            if start.elapsed() > TIMEOUT {
                let _ = self.child.kill();
                panic!("tail did not exit");
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        // 出力を集めるスレッドがパイプの終わりまで読み終えるのを待つ
        for reader in self.readers.drain(..) {
            reader.join().unwrap();
        }
        let out = self.stdout.lock().unwrap().clone();
        let err = String::from_utf8_lossy(&self.stderr.lock().unwrap()).into_owned();
        (out, err, status.code())
    }
}

fn append(path: &Path, data: &[u8]) {
    let mut f = fs::OpenOptions::new().append(true).open(path).unwrap();
    f.write_all(data).unwrap();
}

#[test]
fn follow_exits_when_pid_is_dead() {
    let dir = workdir!("follow-dead");
    fs::write(dir.join("f"), b"a\nb\n").unwrap();
    let w = Writer::spawn();
    let pid = w.pid();
    w.finish();
    let f = Follower::spawn(&dir, &["-f", "-s", "0.1", "--pid", &pid, "f"]);
    let (out, err, code) = f.finish();
    assert_eq!(out, b"a\nb\n");
    assert_eq!(err, "");
    assert_eq!(code, Some(0));
}

/// inotify (Linux) とポーリングの両方で試す。`---disable-inotify` は GNU の試験用のオプション。
const MODES: [&[&str]; 2] = [&[], &["---disable-inotify"]];

#[test]
fn follow_appended_data() {
    for (i, mode) in MODES.iter().enumerate() {
        let dir = workdir!(&format!("follow-append-{i}"));
        let path = dir.join("f");
        fs::write(&path, b"1\n2\n").unwrap();
        let w = Writer::spawn();
        let pid = w.pid();
        let mut args = vec!["-f", "-n", "1", "-s", "0.1", "--pid", &pid, "f"];
        args.extend_from_slice(mode);
        let f = Follower::spawn(&dir, &args);
        f.wait_stdout(b"2\n");
        append(&path, b"3\n");
        f.wait_stdout(b"2\n3\n");
        append(&path, b"4");
        f.wait_stdout(b"2\n3\n4");
        w.finish();
        let (out, err, code) = f.finish();
        assert_eq!(out, b"2\n3\n4", "{mode:?}");
        assert_eq!(err, "", "{mode:?}");
        assert_eq!(code, Some(0), "{mode:?}");
    }
}

#[test]
fn follow_detects_truncation() {
    for (i, mode) in MODES.iter().enumerate() {
        let dir = workdir!(&format!("follow-truncate-{i}"));
        let path = dir.join("f");
        fs::write(&path, b"first line\nsecond line\n").unwrap();
        let w = Writer::spawn();
        let pid = w.pid();
        let mut args = vec!["-f", "-s", "0.1", "--pid", &pid, "f"];
        args.extend_from_slice(mode);
        let f = Follower::spawn(&dir, &args);
        f.wait_stdout(b"first line\nsecond line\n");
        fs::write(&path, b"new\n").unwrap();
        f.wait_for("truncation", |out, err| {
            out.ends_with(b"new\n") && err.contains("file truncated")
        });
        w.finish();
        let (out, err, code) = f.finish();
        assert_eq!(out, b"first line\nsecond line\nnew\n", "{mode:?}");
        assert_eq!(err, "tail: f: file truncated\n", "{mode:?}");
        assert_eq!(code, Some(0), "{mode:?}");
    }
}

#[test]
fn follow_multiple_files_prints_headers() {
    let dir = workdir!("follow-multi");
    fs::write(dir.join("a"), b"a1\n").unwrap();
    fs::write(dir.join("b"), b"b1\n").unwrap();
    let w = Writer::spawn();
    let f = Follower::spawn(&dir, &["-f", "-s", "0.1", "--pid", &w.pid(), "a", "b"]);
    let initial = b"==> a <==\na1\n\n==> b <==\nb1\n";
    f.wait_stdout(initial);
    append(&dir.join("a"), b"a2\n");
    let mut expected = initial.to_vec();
    expected.extend_from_slice(b"\n==> a <==\na2\n");
    f.wait_stdout(&expected);
    w.finish();
    let (out, _, code) = f.finish();
    assert_eq!(out, expected);
    assert_eq!(code, Some(0));
}

#[test]
fn follow_ignores_stdin_pipe() {
    // パイプの標準入力は追従しない (POSIX)。読み終えたら終了する
    let out = tail_in(Path::new("."), &["-f", "-n", "1"], b"x\ny\n");
    assert_eq!(out.stdout, b"y\n");
    assert_eq!(out.status.code(), Some(0));
}

#[test]
fn follow_missing_file_gives_up() {
    let dir = workdir!("follow-missing");
    let out = tail_in(&dir, &["-f", "missing"], b"");
    assert_eq!(out.status.code(), Some(1));
    let err = stderr_of(&out);
    assert!(
        err.starts_with("tail: cannot open 'missing' for reading: "),
        "{err}"
    );
    assert!(err.ends_with("tail: no files remaining\n"), "{err}");
}

/// `-F` (名前で追従・開き直し) でファイルが作り直された場合。
/// Windows では開いているファイルの削除の扱いが異なるため Unix のみ。
#[cfg(unix)]
#[test]
fn follow_name_with_retry_recreated_file() {
    for (i, mode) in MODES.iter().enumerate() {
        let dir = workdir!(&format!("follow-recreate-{i}"));
        let path = dir.join("log");
        fs::write(&path, b"old\n").unwrap();
        let w = Writer::spawn();
        let pid = w.pid();
        let mut args = vec![
            "-F",
            "-s",
            "0.1",
            "--max-unchanged-stats=1",
            "--pid",
            &pid,
            "log",
        ];
        args.extend_from_slice(mode);
        let f = Follower::spawn(&dir, &args);
        f.wait_stdout(b"old\n");
        fs::remove_file(&path).unwrap();
        f.wait_for("removal", |_, err| err.contains("has become inaccessible"));
        fs::write(&path, b"new\n").unwrap();
        f.wait_stdout(b"old\nnew\n");
        w.finish();
        let (out, err, code) = f.finish();
        assert_eq!(out, b"old\nnew\n", "{mode:?}");
        assert_eq!(
            err,
            "tail: 'log' has become inaccessible: No such file or directory\n\
             tail: 'log' has appeared;  following new file\n",
            "{mode:?}"
        );
        assert_eq!(code, Some(0), "{mode:?}");
    }
}

/// 入力の既定の容量のパイプを広げる (`fsh_common::pipegrow`)。
#[cfg(target_os = "linux")]
#[test]
fn input_pipe_grows() {
    let input = b"0123456789abcde\n".repeat(100_000);
    for (arg, skipped) in [
        ("-n10", input.len() - 160),
        ("-c100", input.len() - 100),
        ("-n+3", 32),
        ("-c+3", 2),
    ] {
        let mut cmd = Command::new(BIN);
        cmd.arg(arg);
        let Some((stdin, _, out)) = fsh_testutil::pipe_capacities(cmd, &input) else {
            return;
        };
        assert_eq!(stdin, 256 << 10, "{arg}");
        assert!(out == input[skipped..], "{arg}");
    }
}

/// ソケットの入力の終わりとエラーを、GNU と同じく read の結果で判断する。
#[cfg(target_os = "linux")]
#[test]
fn socket_inputs() {
    fsh_testutil::assert_socket_inputs(
        || {
            let mut cmd = Command::new(BIN);
            cmd.arg("-c+1");
            cmd
        },
        |e| match e {
            // GNU は EAGAIN を入力の終わりとして扱う
            "Resource temporarily unavailable" => (String::new(), 0),
            _ => (format!("tail: error reading 'standard input': {e}\n"), 1),
        },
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
    cmd.args(["-c", "+1"]);
    // 1 つ目は、上限が 4 KiB と 8 KiB の間になる大きさ
    for send_buffer in [3000, 30_000] {
        cmd.stdin(std::fs::File::open(&path).expect("open"));
        fsh_testutil::assert_long_messages(&mut cmd, send_buffer, &data, 4096);
    }
}

/// 標準入出力の通常ファイルの位置を他のプロセスと共有していても、データが欠けたり重なったりしない。
#[cfg(target_os = "linux")]
#[test]
fn shared_file_offsets() {
    let cmd = || {
        let mut cmd = Command::new(BIN);
        cmd.args(["-c", "+1"]);
        cmd
    };
    fsh_testutil::assert_shared_output_keeps_data(cmd);
    fsh_testutil::assert_concurrent_writers_keep_data(cmd);
    fsh_testutil::assert_shared_input_is_read_once(cmd);
}
