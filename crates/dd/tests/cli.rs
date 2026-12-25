//! `dd` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `dd` の出力に合わせている (経過時間と速度は除く)。

use fsh_testutil::workdir;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_dd");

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
fn dd_in(dir: &Path, args: &[&str], stdin: &[u8]) -> Output {
    let mut child = command(dir, args).stdin(Stdio::piped()).spawn().unwrap();
    let mut child_stdin = child.stdin.take().unwrap();
    let stdin = stdin.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = child_stdin.write_all(&stdin);
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    out
}

/// 標準入力を空にして実行する。
fn dd(dir: &Path, args: &[&str]) -> Output {
    command(dir, args).stdin(Stdio::null()).output().unwrap()
}

/// 標準エラー。統計の経過時間と速度 (`copied, 1.2e-05 s, 1.0 MB/s`) は `copied, T` にする。
fn stderr_of(out: &Output) -> String {
    let s = String::from_utf8(out.stderr.clone()).unwrap();
    s.lines()
        .map(|line| match line.find(" copied, ") {
            Some(i) => format!("{} copied, T\n", &line[..i]),
            None => format!("{line}\n"),
        })
        .collect()
}

/// OS のエラーメッセージ。
fn os_message(code: i32) -> String {
    fsh_common::io_error_message(&std::io::Error::from_raw_os_error(code))
}

fn stats(r_full: u64, r_part: u64, w_full: u64, w_part: u64, bytes: &str) -> String {
    format!("{r_full}+{r_part} records in\n{w_full}+{w_part} records out\n{bytes} copied, T\n")
}

#[test]
fn copies_stdin_to_stdout() {
    let dir = workdir!("copy");
    let out = dd_in(&dir, &[], b"hello world\n");
    assert_eq!(out.stdout, b"hello world\n");
    assert_eq!(stderr_of(&out), stats(0, 1, 0, 1, "12 bytes"));
    assert_eq!(out.status.code(), Some(0));

    let out = dd_in(&dir, &[], b"");
    assert_eq!(stderr_of(&out), stats(0, 0, 0, 0, "0 bytes"));

    let out = dd_in(&dir, &["bs=1", "count=1"], b"xy");
    assert_eq!(out.stdout, b"x");
    assert_eq!(stderr_of(&out), stats(1, 0, 1, 0, "1 byte"));
}

#[test]
fn statistics_units() {
    let dir = workdir!("units");
    let data = vec![b'a'; 1_048_576];
    let out = dd_in(&dir, &["bs=1k"], &data);
    assert_eq!(out.stdout.len(), data.len());
    assert_eq!(
        stderr_of(&out),
        stats(1024, 0, 1024, 0, "1048576 bytes (1.0 MB, 1.0 MiB)")
    );
    let out = dd_in(&dir, &["status=noxfer", "ibs=100", "obs=7"], &data[..1000]);
    assert_eq!(stderr_of(&out), "10+0 records in\n142+1 records out\n");
    let out = dd_in(&dir, &["status=none"], &data[..1000]);
    assert_eq!(stderr_of(&out), "");
    let out = dd_in(&dir, &["iflag=fullblock", "bs=1000"], &data[..1023]);
    assert_eq!(stderr_of(&out), stats(1, 1, 1, 1, "1023 bytes (1.0 kB)"));
}

#[test]
fn conversions() {
    let dir = workdir!("conv");
    let run = |args: &[&str], input: &[u8]| dd_in(&dir, args, input).stdout;
    assert_eq!(
        run(&["conv=ucase", "status=none"], b"Hello, World\n"),
        b"HELLO, WORLD\n"
    );
    assert_eq!(
        run(&["conv=lcase", "status=none", "bs=3"], b"Hello, World\n"),
        b"hello, world\n"
    );
    assert_eq!(run(&["conv=swab", "status=none"], b"abcdefg"), b"badcfeg");
    assert_eq!(
        run(&["conv=swab", "ibs=3", "status=none"], b"abcdefg"),
        b"badcfeg"
    );
    assert_eq!(
        run(&["conv=block", "cbs=4", "status=none"], b"ab\nabcdef\n\nx"),
        b"ab  abcd    x   "
    );
    assert_eq!(
        run(&["conv=unblock", "cbs=4", "status=none"], b"ab  abcd    x "),
        b"ab\nabcd\n\nx\n"
    );
    assert_eq!(
        run(&["conv=ebcdic", "status=none"], b"AZ az09\n"),
        b"\xc1\xe9\x40\x81\xa9\xf0\xf9\x25"
    );
    assert_eq!(
        run(&["conv=ibm", "status=none"], b"[]^~"),
        b"\xad\xbd\x5f\xa1"
    );
    assert_eq!(
        run(&["conv=ascii", "status=none"], b"\xc1\xe9\x40\x81\xa9\x25"),
        b"AZ az\n"
    );
    assert_eq!(
        run(&["conv=sync", "ibs=4", "status=none"], b"abcdef"),
        b"abcdef\0\0"
    );
    assert_eq!(
        run(
            &["conv=sync,block", "cbs=3", "ibs=4", "status=none"],
            b"ab\ncdef"
        ),
        b"ab cde"
    );

    // block で切り詰めた行数
    let out = dd_in(&dir, &["conv=block", "cbs=2"], b"abc\nde\nfghi\n");
    assert_eq!(out.stdout, b"abdefg");
    assert_eq!(
        stderr_of(&out),
        format!(
            "0+1 records in\n0+1 records out\n2 truncated records\n{}",
            "6 bytes copied, T\n"
        )
    );
}

#[test]
fn skip_seek_count() {
    let dir = workdir!("skip");
    let run = |args: &[&str]| dd_in(&dir, args, b"0123456789").stdout;
    assert_eq!(run(&["skip=2", "bs=3", "status=none"]), b"6789");
    assert_eq!(run(&["skip=3B", "count=4B", "status=none"]), b"3456");
    assert_eq!(
        run(&[
            "iflag=skip_bytes,count_bytes",
            "skip=1",
            "count=5",
            "bs=2",
            "status=none"
        ]),
        b"12345"
    );
    assert_eq!(run(&["count=2", "bs=3", "status=none"]), b"012345");
    assert_eq!(run(&["count=0", "status=none"]), b"");
    assert_eq!(run(&["iseek=1", "bs=4", "status=none"]), b"456789");
    assert_eq!(run(&["count=2x2", "bs=1", "status=none"]), b"0123");

    let out = dd_in(&dir, &["skip=30", "bs=2"], b"0123456789");
    assert_eq!(
        stderr_of(&out),
        format!(
            "dd: 'standard input': cannot skip to specified offset\n{}",
            stats(0, 0, 0, 0, "0 bytes")
        )
    );

    // 出力の seek
    std::fs::write(dir.join("out"), b"abcdefghij").unwrap();
    let out = dd_in(&dir, &["of=out", "seek=2", "bs=3", "status=none"], b"XY");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(std::fs::read(dir.join("out")).unwrap(), b"abcdefXY");
    std::fs::write(dir.join("out"), b"abcdefghij").unwrap();
    dd_in(
        &dir,
        &["of=out", "oseek=2", "bs=3", "conv=notrunc", "status=none"],
        b"XY",
    );
    assert_eq!(std::fs::read(dir.join("out")).unwrap(), b"abcdefXYij");
    // 書き込みより後ろへの seek はファイルを伸ばす (間は 0)
    dd_in(&dir, &["of=new", "seek=3B", "status=none"], b"Z");
    assert_eq!(std::fs::read(dir.join("new")).unwrap(), b"\0\0\0Z");
    dd(
        &dir,
        &[
            "if=new",
            "of=empty",
            "seek=2",
            "bs=4",
            "count=0",
            "status=none",
        ],
    );
    assert_eq!(std::fs::read(dir.join("empty")).unwrap(), vec![0; 8]);
}

#[test]
fn input_position_is_left_after_count() {
    let dir = workdir!("position");
    std::fs::write(dir.join("in"), b"0123456789").unwrap();
    let file = std::fs::File::open(dir.join("in")).unwrap();
    let mut probe = file.try_clone().unwrap();
    let out = command(&dir, &["bs=3", "count=1", "skip=1", "status=none"])
        .stdin(Stdio::from(file))
        .output()
        .unwrap();
    assert_eq!(out.stdout, b"345");
    use std::io::Seek;
    assert_eq!(probe.stream_position().unwrap(), 6);
}

#[test]
fn output_file_modes() {
    let dir = workdir!("outfile");
    let path = dir.join("out");
    std::fs::write(&path, b"previous contents\n").unwrap();
    dd_in(&dir, &["of=out", "status=none"], b"new\n");
    assert_eq!(std::fs::read(&path).unwrap(), b"new\n");
    std::fs::write(&path, b"previous contents\n").unwrap();
    dd_in(&dir, &["of=out", "conv=notrunc", "status=none"], b"new\n");
    assert_eq!(std::fs::read(&path).unwrap(), b"new\nious contents\n");
    dd_in(
        &dir,
        &["of=out", "oflag=append", "conv=notrunc", "status=none"],
        b"+",
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"new\nious contents\n+");

    let out = dd_in(&dir, &["of=out", "conv=excl"], b"x");
    assert_eq!(
        stderr_of(&out),
        format!(
            "dd: failed to open 'out': {}\n",
            os_message(if cfg!(windows) { 80 } else { 17 })
        )
    );
    assert_eq!(out.status.code(), Some(1));
    let out = dd_in(&dir, &["of=missing", "conv=nocreat"], b"x");
    assert_eq!(out.status.code(), Some(1));
    assert!(!dir.join("missing").exists());
    let out = dd(&dir, &["if=missing"]);
    assert_eq!(
        stderr_of(&out),
        format!("dd: failed to open 'missing': {}\n", os_message(2))
    );
}

#[test]
fn sparse_output() {
    let dir = workdir!("sparse");
    let mut data = vec![0u8; 8192];
    data.extend_from_slice(b"x");
    data.extend_from_slice(&[0u8; 4096]);
    let out = dd_in(
        &dir,
        &["of=out", "bs=4096", "conv=sparse", "status=none"],
        &data,
    );
    assert_eq!(out.status.code(), Some(0));
    // 最後のブロックがシークでも、ファイルの大きさは合わせる
    assert_eq!(std::fs::read(dir.join("out")).unwrap(), data);
}

#[test]
fn operand_errors() {
    let dir = workdir!("errors");
    let check = |args: &[&str], expected: &str| {
        let out = dd(&dir, args);
        assert_eq!(stderr_of(&out), expected, "{args:?}");
        assert_eq!(out.status.code(), Some(1), "{args:?}");
    };
    let try_help = "Try 'dd --help' for more information.\n";
    check(
        &["foo"],
        &format!("dd: unrecognized operand 'foo'\n{try_help}"),
    );
    check(
        &["a=b"],
        &format!("dd: unrecognized operand 'a=b'\n{try_help}"),
    );
    check(
        &["conv=ucase,x"],
        &format!("dd: invalid conversion: 'x'\n{try_help}"),
    );
    check(
        &["conv="],
        &format!("dd: invalid conversion: ''\n{try_help}"),
    );
    check(
        &["iflag=foo"],
        &format!("dd: invalid input flag: 'foo'\n{try_help}"),
    );
    check(
        &["oflag=fullblock"],
        &format!("dd: invalid output flag: 'fullblock'\n{try_help}"),
    );
    check(
        &["status=x"],
        &format!("dd: invalid status level: 'x'\n{try_help}"),
    );
    check(&["-x"], &format!("dd: invalid option -- 'x'\n{try_help}"));
    check(
        &["--foo"],
        &format!("dd: unrecognized option '--foo'\n{try_help}"),
    );
    check(&["bs=0"], "dd: invalid number: '0'\n");
    check(&["count=1x"], "dd: invalid number: '1x'\n");
    check(&["count=1kBB"], "dd: invalid number: '1kBB'\n");
    check(
        &["skip=1Q"],
        "dd: invalid number: '1Q': Value too large for defined data type\n",
    );
    check(
        &["bs=1x0x3"],
        "dd: warning: '0x' is a zero multiplier; use '00x' if that is intended\n\
         dd: invalid number: '1x0x3'\n",
    );
    check(
        &["conv=ascii,ibm"],
        "dd: cannot combine any two of {ascii,ebcdic,ibm}\n",
    );
    check(
        &["conv=block,unblock", "cbs=1"],
        "dd: cannot combine block and unblock\n",
    );
    check(
        &["conv=lcase,ucase"],
        "dd: cannot combine lcase and ucase\n",
    );
    check(
        &["conv=excl,nocreat"],
        "dd: cannot combine excl and nocreat\n",
    );
    // direct (O_DIRECT) は Linux にしか無い。他の OS では GNU と同じく不正なフラグになる
    if cfg!(target_os = "linux") {
        check(
            &["iflag=nocache,fullblock", "oflag=nocache,direct"],
            "dd: cannot combine direct and nocache\n",
        );
    } else {
        check(
            &["iflag=nocache,fullblock", "oflag=nocache,direct"],
            &format!("dd: invalid output flag: 'direct'\n{try_help}"),
        );
    }
    // binary・text は Windows にしか無い
    if cfg!(windows) {
        let out = dd(&dir, &["iflag=binary,text", "count=0", "status=none"]);
        assert_eq!(out.status.code(), Some(0));
    } else {
        check(
            &["iflag=binary"],
            &format!("dd: invalid input flag: 'binary'\n{try_help}"),
        );
    }

    // UTF-8 ロケールでは引用符が変わる
    let out = command(&dir, &["conv=foo"])
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(
        stderr_of(&out),
        format!("dd: invalid conversion: \u{2018}foo\u{2019}\n{try_help}")
    );

    // 0x の警告だけなら続ける
    let out = dd_in(&dir, &["count=0x5"], b"abc");
    assert_eq!(
        stderr_of(&out),
        format!(
            "dd: warning: '0x' is a zero multiplier; use '00x' if that is intended\n{}",
            stats(0, 0, 0, 0, "0 bytes")
        )
    );
    assert_eq!(out.status.code(), Some(0));
}

#[test]
fn help_and_version() {
    let help = fsh_testutil::assert_help(
        BIN,
        &["--help"],
        "Usage: dd [OPERAND]...\n  or:  dd OPTION\n",
    );
    assert!(help.contains("  fullblock  accumulate full blocks of input (iflag only)\n"));
    assert!(help.ends_with("      --version     output version information and exit\n\nfast-shell: <https://github.com/EnSharper/fast-shell>\n"));
    // 最初のオプションだけを扱う (オペランドは解釈しない)
    fsh_testutil::assert_help(BIN, &["if=missing", "--he", "--foo"], "Usage: dd");
    fsh_testutil::assert_version(BIN, &["--version"], "dd");
    // -- の後ろはオペランド
    let dir = workdir!("help");
    let out = dd(&dir, &["--", "--help"]);
    assert_eq!(
        stderr_of(&out),
        "dd: unrecognized operand '--help'\nTry 'dd --help' for more information.\n"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn write_errors() {
    let dir = workdir!("full");
    let out = dd_in(&dir, &["of=/dev/full", "bs=1", "count=3"], b"hello");
    assert_eq!(
        stderr_of(&out),
        format!(
            "dd: error writing '/dev/full': No space left on device\n{}",
            stats(1, 0, 0, 0, "0 bytes")
        )
    );
    assert_eq!(out.status.code(), Some(1));
    let out = dd_in(&dir, &["of=/dev/full"], b"hello");
    assert_eq!(
        stderr_of(&out),
        format!(
            "dd: error writing '/dev/full': No space left on device\n{}",
            stats(0, 1, 0, 0, "0 bytes")
        )
    );
    // シークできない出力への seek=
    let out = dd_in(&dir, &["seek=1", "bs=1"], b"x");
    assert_eq!(
        stderr_of(&out),
        format!(
            "dd: 'standard output': cannot seek: Illegal seek\n{}",
            stats(0, 0, 0, 0, "0 bytes")
        )
    );
    assert_eq!(out.status.code(), Some(1));
}

#[cfg(unix)]
#[test]
fn directory_input() {
    let dir = workdir!("dir");
    std::fs::create_dir(dir.join("sub")).unwrap();
    let out = dd(&dir, &["if=sub"]);
    assert_eq!(
        stderr_of(&out),
        format!(
            "dd: error reading 'sub': Is a directory\n{}",
            stats(0, 0, 0, 0, "0 bytes")
        )
    );
    assert_eq!(out.status.code(), Some(1));
    // noerror,sync では読めなかったブロックを 0 で埋めて続ける
    let out = dd(
        &dir,
        &[
            "if=sub",
            "conv=noerror,sync",
            "bs=4",
            "count=2",
            "status=noxfer",
        ],
    );
    assert_eq!(out.stdout, vec![0; 8]);
    assert_eq!(
        stderr_of(&out),
        "dd: error reading 'sub': Is a directory\n0+0 records in\n0+0 records out\n\
         dd: error reading 'sub': Is a directory\n0+1 records in\n1+0 records out\n\
         0+2 records in\n2+0 records out\n"
    );
    assert_eq!(out.status.code(), Some(0));
}

#[test]
fn large_copy_matches_input() {
    let dir = workdir!("large");
    let data: Vec<u8> = (0..3_000_000u32).map(|i| (i * 7 % 251) as u8).collect();
    std::fs::write(dir.join("in"), &data).unwrap();
    for args in [
        &["if=in", "of=out", "bs=1M"][..],
        &["if=in", "of=out", "bs=4k", "count=100", "skip=3"],
        &["if=in", "of=out", "ibs=1000", "obs=777"],
        &["if=in", "of=out"],
    ] {
        let out = dd(&dir, args);
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        let got = std::fs::read(dir.join("out")).unwrap();
        let expected = if args.contains(&"skip=3") {
            &data[3 * 4096..103 * 4096]
        } else {
            &data[..]
        };
        assert!(got == expected, "{args:?}");
    }
    let out = dd(&dir, &["if=in", "of=out", "bs=1M"]);
    assert_eq!(
        stderr_of(&out),
        stats(2, 1, 2, 1, "3000000 bytes (3.0 MB, 2.9 MiB)")
    );
    let out = dd(&dir, &["if=in", "of=out", "ibs=1000", "obs=777"]);
    assert_eq!(
        stderr_of(&out),
        stats(3000, 0, 3861, 1, "3000000 bytes (3.0 MB, 2.9 MiB)")
    );
    // 標準出力 (パイプ) へのコピー
    let out = dd(&dir, &["if=in", "bs=64k", "count=10", "status=none"]);
    assert!(out.stdout == data[..655360]);
}

/// procfs のファイル (st_size が 0 で、読み込みが短くなる) では、カーネル内コピーを使わず
/// GNU と同じく読み込みごとに部分的なレコードとして数える。
#[cfg(target_os = "linux")]
#[test]
fn procfs_short_reads() {
    let dir = workdir!("procfs");
    for args in [
        &["if=/proc/self/maps", "bs=4096"][..],
        &["if=/proc/self/maps", "bs=4096", "of=/dev/null"],
        &["if=/proc/self/maps", "bs=4096", "count=1"],
    ] {
        let out = dd(&dir, args);
        let err = stderr_of(&out);
        assert!(err.starts_with("0+"), "{args:?}: {err}");
        let lines: Vec<&str> = err.lines().collect();
        let records_in = lines[0].strip_suffix(" records in").unwrap();
        assert_eq!(lines[1], format!("{records_in} records out"), "{args:?}");
        let bytes: usize = lines[2].split(' ').next().unwrap().parse().unwrap();
        if !args.contains(&"of=/dev/null") {
            assert_eq!(out.stdout.len(), bytes, "{args:?}");
            // seq_file はページを超えない行単位で返すので、1 回の読み込みは 4096 バイト未満
            assert!(bytes < 4096 || !args.contains(&"count=1"), "{args:?}");
        }
    }
}

/// 読み手が止まったパイプへカーネル内コピーしている間も、SIGUSR1 ですぐに統計を表示し、
/// SIGINT では統計を表示して SIGINT で終了する (GNU と同じ数)。
#[cfg(target_os = "linux")]
#[test]
fn signals_while_output_pipe_is_blocked() {
    use std::io::Read;
    use std::os::unix::process::ExitStatusExt;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    let dir = workdir!("fifo");
    std::fs::write(dir.join("in"), vec![0u8; 8 << 20]).unwrap();
    let fifo = dir.join("fifo");
    let cpath = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    // SAFETY: NUL 終端されたパスを渡す。
    assert_eq!(unsafe { libc::mkfifo(cpath.as_ptr(), 0o600) }, 0);

    let mut cmd = command(&dir, &["if=in", "of=fifo", "bs=4M"]);
    cmd.stdin(Stdio::null());
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: fork 後の子では async-signal-safe な signal・sigprocmask だけを呼ぶ。
        // テストを起動した環境 (nohup 等) で SIGINT が無視・ブロックされていても捕まえられるようにする
        unsafe {
            cmd.pre_exec(|| {
                libc::signal(libc::SIGINT, libc::SIG_DFL);
                libc::signal(libc::SIGUSR1, libc::SIG_DFL);
                let mut set: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut set);
                libc::sigaddset(&mut set, libc::SIGINT);
                libc::sigaddset(&mut set, libc::SIGUSR1);
                libc::sigprocmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
                Ok(())
            });
        }
    }
    let mut child = cmd.spawn().unwrap();
    // 読み手を開いて少しだけ読み、その後は読まない
    let mut reader = std::fs::File::open(&fifo).unwrap();
    let mut buf = [0u8; 1000];
    reader.read_exact(&mut buf).unwrap();

    // 標準エラーは別のスレッドで読み、届いた分を送る
    let mut stderr = child.stderr.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut chunk = [0u8; 4096];
        while let Ok(n) = stderr.read(&mut chunk) {
            if n == 0 || tx.send(chunk[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let wait_for = |rx: &mpsc::Receiver<Vec<u8>>, acc: &mut Vec<u8>, lines: usize| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while acc.iter().filter(|&&c| c == b'\n').count() < lines {
            let left = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok(data) => acc.extend_from_slice(&data),
                Err(_) => break,
            }
        }
    };

    std::thread::sleep(Duration::from_millis(500));
    let pid = child.id() as libc::pid_t;
    // SAFETY: 起動した子プロセスにシグナルを送るだけ。
    unsafe { libc::kill(pid, libc::SIGUSR1) };
    let mut acc = Vec::new();
    wait_for(&rx, &mut acc, 3);
    let first = String::from_utf8(acc.clone()).unwrap();
    assert!(
        first.starts_with("1+0 records in\n0+0 records out\n0 bytes copied, "),
        "{first}"
    );

    // SAFETY: 同上。
    unsafe { libc::kill(pid, libc::SIGINT) };
    // 読み手を閉じる。SIGINT が splice に入る直前に届いてブロックが続く場合 (避けられない窓) も、
    // EPIPE の後で保留中の SIGINT を処理するので、どちらでも同じ結果になる
    drop(reader);
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("dd did not exit after SIGINT");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    wait_for(&rx, &mut acc, 6);
    assert_eq!(status.signal(), Some(libc::SIGINT));
    let all = String::from_utf8(acc).unwrap();
    let second = &all[first.len()..];
    assert!(
        second.starts_with("1+0 records in\n0+0 records out\n0 bytes copied, "),
        "{second}"
    );
}

/// 大きい単位で書くときだけ、既定の容量の出力のパイプを広げる。
#[cfg(target_os = "linux")]
#[test]
fn output_pipe_capacity() {
    use std::fs::File;
    use std::io::Read;
    use std::os::fd::{AsRawFd, FromRawFd};

    /// 容量を `set` (0 なら既定のまま)・追加のフラグを `flags` にしたパイプに dd で書かせ、
    /// 書き終えた後の容量と読めた量を返す。
    fn run(dir: &Path, args: &[&str], set: i32, flags: i32) -> (i32, i32, usize) {
        let mut fds = [0; 2];
        // SAFETY: 要素が 2 つの配列を渡す。成功すれば新しい記述子なので、所有してよい。
        let (mut reader, writer) = unsafe {
            assert_eq!(libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC), 0);
            (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1]))
        };
        // SAFETY: 有効な記述子に対する、ポインタを伴わない fcntl。
        let before = unsafe {
            if set != 0 {
                assert!(libc::fcntl(writer.as_raw_fd(), libc::F_SETPIPE_SZ, set) >= 0);
            }
            if flags != 0 {
                assert_eq!(libc::fcntl(writer.as_raw_fd(), libc::F_SETFL, flags), 0);
            }
            libc::fcntl(reader.as_raw_fd(), libc::F_GETPIPE_SZ)
        };
        // 書き込み側を持つ Command は、この文の終わりで捨てられる (残ると終端にならない)
        let mut child = command(dir, args)
            .stdin(Stdio::null())
            .stdout(writer)
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut data = Vec::new();
        reader.read_to_end(&mut data).unwrap();
        assert!(child.wait().unwrap().success());
        // SAFETY: 同上。
        let after = unsafe { libc::fcntl(reader.as_raw_fd(), libc::F_GETPIPE_SZ) };
        (before, after, data.len())
    }

    const DEFAULT: i32 = 64 * 1024;
    const GROWN: i32 = 128 * 1024;
    if !fsh_testutil::pipes_can_grow(256 << 10) {
        return;
    }
    let dir = workdir!("pipe-capacity");
    let zero = "if=/dev/zero";

    let (before, after, len) = run(&dir, &[zero, "bs=64k", "count=16"], 0, 0);
    assert_eq!(len, 1 << 20);
    assert_eq!(before, DEFAULT);
    assert_eq!(after, GROWN);
    // 128 KiB を書いた後の書き込みで広げる
    assert_eq!(run(&dir, &[zero, "bs=64k", "count=2"], 0, 0).1, DEFAULT);
    assert_eq!(run(&dir, &[zero, "bs=64k", "count=3"], 0, 0).1, GROWN);
    assert_eq!(run(&dir, &[zero, "obs=1M", "count=8k"], 0, 0).1, GROWN);
    // 単位が小さい
    assert_eq!(run(&dir, &[zero, "bs=32k", "count=32"], 0, 0).1, DEFAULT);
    assert_eq!(run(&dir, &[zero, "count=2048"], 0, 0).1, DEFAULT);
    assert_eq!(
        run(&dir, &[zero, "ibs=1M", "obs=512", "count=1"], 0, 0).1,
        DEFAULT
    );
    // 既定と違う容量は変えない
    for set in [4096, GROWN * 2] {
        assert_eq!(run(&dir, &[zero, "bs=64k", "count=16"], set, 0).1, set);
    }
    // O_DIRECT のパイプ (小さい read は書き込みの残りを捨てるので、読めた量は確かめない)
    let direct = run(&dir, &[zero, "bs=64k", "count=16"], 0, libc::O_DIRECT);
    assert_eq!(direct.1, DEFAULT);
}

/// 読み手が最初から止まっていれば、パイプを広げる前に止まるので、途中の統計は GNU と同じになる。
#[cfg(target_os = "linux")]
#[test]
fn statistics_while_reader_is_stopped_from_start() {
    use std::io::{BufRead, BufReader, Read};
    use std::os::fd::AsRawFd;

    let dir = workdir!("stalled-reader");
    let mut cmd = command(&dir, &["if=/dev/zero", "bs=64k", "count=16"]);
    let mut child = cmd.stdin(Stdio::null()).spawn().unwrap();
    let stdout = child.stdout.as_ref().unwrap().as_raw_fd();
    // SAFETY: 有効な記述子に対する、ポインタを伴わない fcntl。
    let capacity = unsafe { libc::fcntl(stdout, libc::F_GETPIPE_SZ) };
    if capacity != 64 * 1024 {
        // ページが 4 KiB でない・ユーザーごとの上限に達している環境では、止まる位置が変わる
        assert!(child.wait_with_output().unwrap().status.success());
        return;
    }
    std::thread::sleep(std::time::Duration::from_millis(500));
    // SAFETY: 起動した子プロセスにシグナルを送るだけ。
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGUSR1) };
    let mut err = BufReader::new(child.stderr.take().unwrap()).lines();
    assert_eq!(err.next().unwrap().unwrap(), "2+0 records in");
    assert_eq!(err.next().unwrap().unwrap(), "1+0 records out");
    let mut data = Vec::new();
    child.stdout.take().unwrap().read_to_end(&mut data).unwrap();
    assert_eq!(data.len(), 1 << 20);
    // 途中の統計の残りの 1 行と、最後の統計の 3 行
    assert_eq!(err.count(), 4);
    assert!(child.wait().unwrap().success());
}

/// 書き込みは成功し、終了時の標準出力の `close` で初めて失敗が分かった場合も、GNU と同じく失敗として報告する。
#[test]
fn stdout_close_errors_are_reported() {
    let dir = fsh_testutil::workdir!("stdout_close_errors");
    std::fs::write(dir.join("in"), "a\n").unwrap();
    let args = &["if=in", "status=none"];
    let Some(out) = fsh_testutil::run_with_close_failure(BIN, args, &dir, "so", Some("so")) else {
        return;
    };
    assert_eq!(
        out.stderr,
        "dd: closing output file 'standard output': Input/output error\n"
    );
    assert_eq!(out.code, Some(1));
}

/// `splice` で大きくコピーするとき、既定の容量のパイプを広げる (`fsh_common::pipegrow`)。
#[cfg(target_os = "linux")]
#[test]
fn splice_grows_the_pipes() {
    let dir = workdir!("splice-capacity");
    let input = b"0123456789abcdef".repeat(100_000);
    std::fs::write(dir.join("f"), &input).unwrap();
    // 通常ファイルからのカーネル内コピーでは 256 KiB、通常の読み書きでは 128 KiB
    for (args, expected) in [
        (&["if=f", "bs=1M"][..], 256 << 10),
        (&["if=f"], 256 << 10),
        (&["if=f", "bs=1M", "conv=lcase"], 128 << 10),
    ] {
        let Some((_, stdout, out)) = fsh_testutil::pipe_capacities(command(&dir, args), b"") else {
            return;
        };
        assert_eq!(stdout, expected, "{args:?}");
        assert!(out == input, "{args:?}");
    }
}

/// 端末・ソケット・パイプから読む場合、次の入力を待つ間も、書いたデータを読み手が読める。
#[cfg(target_os = "linux")]
#[test]
fn data_arrives_while_waiting_for_input() {
    fsh_testutil::assert_data_arrives_while_waiting(|| {
        let mut cmd = Command::new(BIN);
        cmd.args(["bs=1M", "status=none"]);
        cmd
    });
}

/// 標準エラーを閉じるときのエラーを終了コードに反映する。
#[test]
fn stderr_close_error() {
    let dir = fsh_testutil::fresh_dir(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("stderr_close_error"),
    );
    std::fs::write(dir.join("f"), "").unwrap();
    let Some(mut cmd) = fsh_testutil::close_failure_command(BIN, &[], &dir, "f") else {
        return;
    };
    let f = std::fs::File::options()
        .write(true)
        .open(dir.join("f"))
        .unwrap();
    let out = cmd.stderr(f).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
}

/// 標準入出力の通常ファイルの位置を他のプロセスと共有していても、データが欠けたり重なったりしない。
#[cfg(target_os = "linux")]
#[test]
fn shared_file_offsets() {
    let cmd = || {
        let mut cmd = Command::new(BIN);
        cmd.args(["bs=64k", "status=none"]);
        cmd
    };
    fsh_testutil::assert_shared_output_keeps_data(cmd);
    fsh_testutil::assert_concurrent_writers_keep_data(cmd);
    fsh_testutil::assert_shared_input_is_read_once(cmd);
}

/// 他の読み手と入力の位置を共有したまま、出力の空きを待つ間に統計の表示を求められても、位置を壊さない。
#[cfg(target_os = "linux")]
#[test]
fn shared_input_with_signals() {
    let cmd = || {
        let mut cmd = Command::new(BIN);
        cmd.arg("bs=64k").stderr(Stdio::null());
        cmd
    };
    fsh_testutil::assert_shared_input_is_read_once_with(cmd, |child| {
        for _ in 0..3 {
            // SAFETY: まだ wait していない子プロセスにシグナルを送る。
            let r = unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGUSR1) };
            assert_eq!(r, 0);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    });
}

/// 入力の位置を共有する 2 つの dd が、別のファイルシステム (`copy_file_range` が `EXDEV` になる) へ
/// 書いても、どのデータもちょうど 1 度だけ読まれる。
#[cfg(target_os = "linux")]
#[test]
fn shared_input_to_another_file_system() {
    use std::os::unix::fs::MetadataExt;
    let dir = workdir!("shared-input-xdev");
    let input = dir.join("in");
    let data = fsh_testutil::numbered(512 << 10);
    std::fs::write(&input, &data).unwrap();
    let shm = std::path::Path::new("/dev/shm");
    let xdev = std::fs::metadata(shm)
        .is_ok_and(|m| m.is_dir() && m.dev() != std::fs::metadata(&input).unwrap().dev());
    if !xdev {
        return;
    }
    let outputs = ["a", "b"].map(|name| shm.join(format!("fsh-dd-{}-{name}", std::process::id())));
    // 起動が重なったときだけ起きるので繰り返す
    for _ in 0..100 {
        let stdin = std::fs::File::open(&input).unwrap();
        let children = outputs.each_ref().map(|output| {
            Command::new(BIN)
                .args(["bs=64k", "status=none"])
                .arg(format!("of={}", output.display()))
                .stdin(stdin.try_clone().unwrap())
                .spawn()
                .unwrap()
        });
        for mut child in children {
            assert!(child.wait().unwrap().success());
        }
        let got = outputs.each_ref().map(|output| {
            let data = std::fs::read(output).unwrap();
            std::fs::remove_file(output).unwrap();
            data
        });
        fsh_testutil::assert_numbered_once(&[&got[0], &got[1]], data.len());
    }
}
