//! `cksum` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `cksum` の出力に合わせている。

use fsh_testutil::{stderr_of, stdout_of, workdir};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_cksum");

const HELLO_SHA256: &str = "5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03";

fn cksum_in(dir: &Path, args: &[&str], stdin: &[u8]) -> Output {
    let mut child = Command::new(BIN)
        .args(args)
        .current_dir(dir)
        .env_remove("LC_CTYPE")
        .env_remove("LANG")
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // 標準入力を読まない場合に書き込みが EPIPE になっても無視する
    let _ = child.stdin.take().unwrap().write_all(stdin);
    child.wait_with_output().unwrap()
}

/// 標準入力から読み、(標準出力, 終了コード) を返す。
fn cksum_stdin(args: &[&str], stdin: &[u8]) -> (String, i32) {
    let out = cksum_in(Path::new("."), args, stdin);
    (
        String::from_utf8(out.stdout).unwrap(),
        out.status.code().unwrap(),
    )
}

#[test]
fn crc_default() {
    assert_eq!(cksum_stdin(&[], b"hello\n"), ("3015617425 6\n".into(), 0));
    assert_eq!(cksum_stdin(&[], b""), ("4294967295 0\n".into(), 0));
    // 畳み込みの経路 (128 バイト以上) と端数
    let data: Vec<u8> = (0..100_000u32).map(|i| (i * 7 + i / 13) as u8).collect();
    let (out, code) = cksum_stdin(&[], &data);
    assert_eq!(code, 0);
    let mut crc = 0u32;
    for &b in &data {
        crc ^= u32::from(b) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04C1_1DB7
            } else {
                crc << 1
            };
        }
    }
    let mut n = data.len() as u64;
    while n != 0 {
        crc ^= ((n & 0xff) as u32) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04C1_1DB7
            } else {
                crc << 1
            };
        }
        n >>= 8;
    }
    assert_eq!(out, format!("{} 100000\n", !crc));
}

#[test]
fn bsd_and_sysv() {
    assert_eq!(
        cksum_stdin(&["-a", "bsd"], b"hello\n"),
        ("36979     1\n".into(), 0)
    );
    assert_eq!(
        cksum_stdin(&["-a", "sysv"], b"hello\n"),
        ("542 1\n".into(), 0)
    );
}

#[test]
fn file_names_shown_for_operands() {
    let dir = workdir!("names");
    std::fs::write(dir.join("h"), b"hello\n").unwrap();
    let out = cksum_in(&dir, &["h", "-"], b"");
    assert_eq!(stdout_of(&out), "3015617425 6 h\n4294967295 0 -\n");
    let out = cksum_in(&dir, &["-a", "bsd", "h"], b"");
    assert_eq!(stdout_of(&out), "36979     1 h\n");
}

#[test]
fn digests() {
    assert_eq!(
        cksum_stdin(&["-a", "sha256"], b"hello\n"),
        (format!("SHA256 (-) = {HELLO_SHA256}\n"), 0)
    );
    assert_eq!(
        cksum_stdin(&["-a", "md5", "--untagged"], b"hello\n"),
        ("b1946ac92492d2347c6235b4d2611184  -\n".into(), 0)
    );
    assert_eq!(
        cksum_stdin(&["-a", "md5", "--untagged", "-b"], b"hello\n"),
        ("b1946ac92492d2347c6235b4d2611184 *-\n".into(), 0)
    );
    assert_eq!(
        cksum_stdin(&["-a", "blake2b", "-l", "64", "--base64"], b"hello\n"),
        ("BLAKE2b-64 (-) = StMNQHpkVhM=\n".into(), 0)
    );
    assert_eq!(
        cksum_stdin(&["-a", "sm3"], b"abc"),
        (
            "SM3 (-) = 66c7f0f462eeedd9d1f2d46bdc10e4e24167c4875cf2f7a2297da02b8f4ba8e0\n".into(),
            0
        )
    );
    assert_eq!(
        cksum_stdin(&["-a", "sha1", "-z"], b"hello\n"),
        (
            "SHA1 (-) = f572d396fae9206628714fb2ce00f72e94f2258f\0".into(),
            0
        )
    );
}

#[test]
fn raw_output() {
    let out = cksum_in(Path::new("."), &["--raw"], b"hello\n");
    assert_eq!(out.stdout, [0xb3, 0xbe, 0xab, 0x91]);
    let out = cksum_in(Path::new("."), &["--raw", "-a", "bsd"], b"hello\n");
    assert_eq!(out.stdout, 36979u16.to_be_bytes());
}

#[cfg(unix)] // Windows では `\` がパスの区切りになる
#[test]
fn escaped_file_names() {
    let dir = workdir!("escape");
    std::fs::write(dir.join("b\\s"), b"z").unwrap();
    let out = cksum_in(&dir, &["-a", "md5", "b\\s"], b"");
    assert_eq!(
        stdout_of(&out),
        "\\MD5 (b\\\\s) = fbade9e36a3f36d3d676c1b808451dd7\n"
    );
    // -z ではエスケープしない
    let out = cksum_in(&dir, &["-a", "md5", "-z", "b\\s"], b"");
    assert_eq!(
        stdout_of(&out),
        "MD5 (b\\s) = fbade9e36a3f36d3d676c1b808451dd7\0"
    );
}

#[test]
fn missing_file_and_directory() {
    let dir = workdir!("missing");
    std::fs::write(dir.join("h"), b"hello\n").unwrap();
    std::fs::create_dir(dir.join("d")).unwrap();
    let out = cksum_in(&dir, &["missing", "h"], b"");
    assert_eq!(stdout_of(&out), "3015617425 6 h\n");
    assert!(stderr_of(&out).starts_with("cksum: missing: "));
    assert_eq!(out.status.code(), Some(1));
    #[cfg(unix)]
    {
        let out = cksum_in(&dir, &["d"], b"");
        assert_eq!(stderr_of(&out), "cksum: d: Is a directory\n");
        assert_eq!(out.status.code(), Some(1));
    }
}

#[test]
fn option_errors() {
    let out = cksum_in(Path::new("."), &["-l", "16"], b"");
    assert_eq!(
        stderr_of(&out),
        "cksum: --length is only supported with --algorithm=blake2b\n"
    );
    assert_eq!(out.status.code(), Some(1));
    let out = cksum_in(Path::new("."), &["-a", "blake2b", "-l", "12"], b"");
    assert_eq!(
        stderr_of(&out),
        "cksum: invalid length: '12'\ncksum: length is not a multiple of 8\n"
    );
    let out = cksum_in(Path::new("."), &["-t"], b"");
    assert_eq!(
        stderr_of(&out),
        "cksum: --text mode is only supported with --untagged\n\
         Try 'cksum --help' for more information.\n"
    );
    let out = cksum_in(Path::new("."), &["-a", "foo"], b"");
    assert!(stderr_of(&out).starts_with(
        "cksum: invalid argument 'foo' for '--algorithm'\nValid arguments are:\n  - 'bsd'\n"
    ));
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn check_ok_and_failed() {
    let dir = workdir!("check");
    std::fs::write(dir.join("h"), b"hello\n").unwrap();
    std::fs::write(dir.join("e"), b"").unwrap();
    std::fs::write(
        dir.join("sums"),
        format!(
            "SHA256 (h) = {HELLO_SHA256}\n\
             # comment\n\
             MD5 (e) = 00000000000000000000000000000000\n\
             garbage\n\
             SHA1 (missing) = da39a3ee5e6b4b0d3255bfef95601890afd80709\n"
        ),
    )
    .unwrap();
    let out = cksum_in(&dir, &["-c", "-w", "sums"], b"");
    assert_eq!(
        stdout_of(&out),
        "h: OK\ne: FAILED\nmissing: FAILED open or read\n"
    );
    let err = stderr_of(&out);
    assert!(
        err.starts_with("cksum: sums: 4: improperly formatted MD5 checksum line\ncksum: missing: ")
    );
    assert!(err.ends_with(
        "cksum: WARNING: 1 line is improperly formatted\n\
         cksum: WARNING: 1 listed file could not be read\n\
         cksum: WARNING: 1 computed checksum did NOT match\n"
    ));
    assert_eq!(out.status.code(), Some(1));

    let out = cksum_in(&dir, &["-c", "--ignore-missing", "--quiet", "sums"], b"");
    assert_eq!(stdout_of(&out), "e: FAILED\n");
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn check_untagged_and_base64() {
    let dir = workdir!("check2");
    std::fs::write(dir.join("h"), b"hello\n").unwrap();
    std::fs::write(
        dir.join("sums"),
        "b1946ac92492d2347c6235b4d2611184  h\nB1946AC92492D2347C6235B4D2611184 *h\n",
    )
    .unwrap();
    // -a 無しでは BSD 形式 (タグ付き) の行だけを受け付ける
    let out = cksum_in(&dir, &["-c", "sums"], b"");
    assert_eq!(
        stderr_of(&out),
        "cksum: sums: no properly formatted checksum lines found\n"
    );
    assert_eq!(out.status.code(), Some(1));
    let out = cksum_in(&dir, &["-a", "md5", "-c", "sums"], b"");
    assert_eq!(stdout_of(&out), "h: OK\nh: OK\n");
    assert_eq!(out.status.code(), Some(0));

    let line = "SHA256 (h) = WJG1tSLV3whtD/CxEPvZ0hu0/HFjrzTQgoai6Eb2vgM=\n";
    let out = cksum_in(&dir, &["-c"], line.as_bytes());
    assert_eq!(stdout_of(&out), "h: OK\n");
    assert_eq!(out.status.code(), Some(0));
    let out = cksum_in(&dir, &["-c", "--status"], b"x\n");
    assert_eq!(
        stderr_of(&out),
        "cksum: 'standard input': no properly formatted checksum lines found\n"
    );
}

#[test]
fn check_rejects_crc() {
    let out = cksum_in(Path::new("."), &["-c", "-a", "crc"], b"");
    assert_eq!(
        stderr_of(&out),
        "cksum: --check is not supported with --algorithm={bsd,sysv,crc}\n"
    );
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn help_and_version() {
    fsh_testutil::assert_help(BIN, &["--help"], "Usage: cksum [OPTION]... [FILE]...\n");
    fsh_testutil::assert_version(BIN, &["--version"], "cksum");
}

/// 大きいファイルを写像で読んだ結果が、パイプから `read` で読んだ結果と同じになる。
#[test]
fn large_file_matches_pipe() {
    use std::io::{Seek, SeekFrom};
    let dir = workdir!("large");
    let path = dir.join("f");
    let data: Vec<u8> = (0..(3u32 << 20) + 12_345)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();
    std::fs::write(&path, &data).unwrap();
    for start in [0, 5, 4099] {
        for args in [&["-a", "crc"][..], &["-a", "sysv"], &["-a", "sha256"]] {
            let mut file = std::fs::File::open(&path).unwrap();
            file.seek(SeekFrom::Start(start as u64)).unwrap();
            let got = Command::new(BIN)
                .args(args)
                .env("LC_ALL", "C")
                .stdin(file.try_clone().unwrap())
                .output()
                .unwrap();
            let want = cksum_in(&dir, args, &data[start..]);
            assert_eq!(stdout_of(&got), stdout_of(&want), "start={start} {args:?}");
            // 標準入力の位置は終わりまで進む
            if cfg!(unix) {
                assert_eq!(file.stream_position().unwrap(), data.len() as u64);
            }
        }
    }
}

/// いろいろな引数。`-` で区切られるどの部分も、複数のスレッドに分ける大きさ (合計 8 MiB 以上) にする。
fn mixed_operands(dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    for i in 0..60usize {
        let name = format!("f{i}");
        let len = if i % 3 == 0 { 1_600_000 } else { i * 100 };
        std::fs::write(dir.join(&name), vec![i as u8; len]).unwrap();
        names.push(name);
        match i {
            10 => names.push("missing".into()),
            20 | 21 | 40 => names.push("-".into()),
            30 => names.push(".".into()),
            _ => {}
        }
    }
    names.push("f3".into());
    names
}

/// `OMP_NUM_THREADS` をいろいろに変えて `args` を実行し、出力がどれも同じであることを確かめて返す。
fn same_for_any_threads(dir: &Path, args: &[&str], stdin: &[u8]) -> Output {
    let run = |threads: Option<&str>| {
        // 標準出力と標準エラーの書き込みの順序も比べるため、同じファイルに書く
        let path = dir.join("merged.out");
        let file = std::fs::File::create(&path).unwrap();
        let mut cmd = Command::new(BIN);
        cmd.args(args)
            .current_dir(dir)
            .env("LC_ALL", "C")
            .env_remove("OMP_THREAD_LIMIT")
            .env_remove("OMP_NUM_THREADS")
            .stdin(Stdio::piped())
            .stdout(file.try_clone().unwrap())
            .stderr(file);
        if let Some(n) = threads {
            cmd.env("OMP_NUM_THREADS", n);
        }
        let mut child = cmd.spawn().unwrap();
        let _ = child.stdin.take().unwrap().write_all(stdin);
        let mut out = child.wait_with_output().unwrap();
        out.stdout = std::fs::read(&path).unwrap();
        out
    };
    let serial = run(Some("1"));
    for threads in [None, Some("2"), Some("7"), Some("999999")] {
        let out = run(threads);
        assert!(
            out.stdout == serial.stdout,
            "{threads:?} {args:?}\n{}\n{}",
            stdout_of(&serial),
            stdout_of(&out)
        );
        assert_eq!(out.status.code(), serial.status.code(), "{threads:?}");
    }
    serial
}

/// スレッドの数によらず、出力の内容・標準エラーとの順序・終了コードが同じになる。
#[test]
fn threads_do_not_change_output() {
    let dir = workdir!("threads");
    let names = mixed_operands(&dir);
    let mut args = vec!["-a", "sha256"];
    args.extend(names.iter().map(String::as_str));
    let out = same_for_any_threads(&dir, &args, b"hello\n");
    let text = stdout_of(&out);
    assert_eq!(out.status.code(), Some(1));
    // エラーも含めて引数の順に出る (標準入力は最初の指定で読み終わる)
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), names.len());
    for (line, name) in lines.iter().zip(&names) {
        let shown = match name.as_str() {
            "missing" => "cksum: missing: ".to_string(),
            "." => "cksum: .: ".to_string(),
            _ => format!("SHA256 ({name}) = "),
        };
        assert!(line.starts_with(&shown), "{name}: {line}");
    }
    let stdin: Vec<&&str> = lines.iter().filter(|l| l.contains("(-)")).collect();
    assert!(stdin[0].ends_with(HELLO_SHA256));
    assert!(stdin[1].ends_with("b855") && stdin[1] == stdin[2]);
}

/// `--check` でも、スレッドの数によらず同じ出力になる。
#[test]
fn threads_do_not_change_check() {
    let dir = workdir!("threads-check");
    let names = mixed_operands(&dir);
    let mut args = vec!["-a", "sha256", "--untagged"];
    args.extend(names.iter().map(String::as_str).filter(|n| *n != "-"));
    let out = cksum_in(&dir, &args, b"");
    let mut list = String::new();
    for (i, line) in stdout_of(&out).lines().enumerate() {
        match i {
            5 => list.push_str("garbage\n# comment\n\n"),
            // 存在しないファイル
            15 => list.push_str(&format!("{:064}  missing\n", 0)),
            // 合わないダイジェスト
            25 => list.push_str(&format!("{:064}  f3\n", 0)),
            _ => {}
        }
        list.push_str(line);
        list.push('\n');
    }
    std::fs::write(dir.join("sums"), &list).unwrap();
    for flags in [
        &["-w"][..],
        &["--ignore-missing", "--quiet"],
        &["--status"],
        &["--strict", "-w"],
    ] {
        let mut args = vec!["-a", "sha256", "-c"];
        args.extend(flags);
        args.push("sums");
        let out = same_for_any_threads(&dir, &args, b"");
        assert_eq!(out.status.code(), Some(1), "{flags:?}");
        // 一覧を標準入力から読む
        if flags == ["-w"] {
            *args.last_mut().unwrap() = "-";
            same_for_any_threads(&dir, &args, list.as_bytes());
        }
    }
}

/// `sha256sum * > SUMS` のように出力先が引数に含まれるとき、GNU と同じく、それまでに書いた行を含む
/// 内容の結果になる。
#[test]
fn output_file_among_operands() {
    let dir = workdir!("self");
    let names = mixed_operands(&dir);
    let mut args = vec!["-a", "sha256"];
    args.extend(names[..12].iter().map(String::as_str));
    args.push("merged.out");
    args.extend(names[20..].iter().map(String::as_str));
    let out = same_for_any_threads(&dir, &args, b"");
    let text = stdout_of(&out);
    let at = text.find("SHA256 (merged.out)").unwrap();
    let (expected, _) = cksum_stdin(&["-a", "sha256", "--untagged"], &text.as_bytes()[..at]);
    let line = text[at..].lines().next().unwrap();
    assert!(line.ends_with(expected.split(' ').next().unwrap()));
}

/// ファイル記述子が足りなければ、1 つずつ処理した場合と同じ結果になる。
#[cfg(target_os = "linux")]
#[test]
fn few_file_descriptors() {
    let dir = workdir!("fds");
    let names = mixed_operands(&dir);
    let run = |limit: &str, threads: &str| {
        Command::new("/bin/sh")
            .args([
                "-c",
                "ulimit -n $0; exec \"$@\"",
                limit,
                BIN,
                "-a",
                "sha256",
            ])
            .args(&names)
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .env("OMP_NUM_THREADS", threads)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let expected = run("100", "1");
    for limit in ["5", "6", "8", "20"] {
        for _ in 0..2 {
            let out = run(limit, "16");
            assert_eq!(stderr_of(&out), stderr_of(&expected), "{limit}");
            assert!(out.stdout == expected.stdout, "{limit}");
        }
    }
}

/// 使えるメモリーが少なくても、1 つずつなら処理できるときは、複数のスレッドでも異常終了しない。
#[cfg(target_os = "linux")]
#[test]
fn little_memory() {
    let dir = workdir!("memory");
    std::fs::write(dir.join("big"), vec![1; 5_000_000]).unwrap();
    std::fs::write(dir.join("small"), [2; 100]).unwrap();
    // 先頭の計算が終わるまで、後ろの結果が溜まる
    let mut names = vec!["big"; 4];
    names.resize(12_000, "small");
    let run = |limit: &str, threads: &str| {
        Command::new("/bin/sh")
            .arg("-c")
            .arg(format!("ulimit {limit}; exec \"$0\" \"$@\""))
            .args([BIN, "-a", "md5"])
            .args(&names)
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .env("OMP_NUM_THREADS", threads)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let expected = run("-v unlimited", "1");
    assert_eq!(stderr_of(&expected), "");
    // アドレス空間 (`-v`) と、書き込めるメモリー (`-d`) の上限
    for limit in ["-v 8000", "-v 12000", "-v 24000", "-d 6000", "-d 8000"] {
        // 起動できる下限は、ビルドの種類やシステムによって異なる
        if !run(limit, "1").status.success() {
            assert_ne!(limit, "-v 24000", "起動できるはずの上限");
            continue;
        }
        for threads in ["4", "16"] {
            let out = run(limit, threads);
            assert_eq!(stderr_of(&out), "", "{limit} {threads}");
            assert!(out.stdout == expected.stdout, "{limit} {threads}");
        }
    }
}

/// 書き込みに失敗しても、残りの処理とエラーの表示を続ける。
#[cfg(target_os = "linux")]
#[test]
fn write_error_with_threads() {
    let dir = workdir!("full");
    let names = mixed_operands(&dir);
    for threads in ["1", "8"] {
        let out = Command::new(BIN)
            .args(["-a", "sha256"])
            .args(&names)
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .env("OMP_NUM_THREADS", threads)
            .stdin(Stdio::null())
            .stdout(fsh_testutil::dev_full())
            .output()
            .unwrap();
        assert_eq!(
            stderr_of(&out),
            "cksum: missing: No such file or directory\n\
             cksum: .: Is a directory\n\
             cksum: write error\n",
            "{threads}"
        );
        assert_eq!(out.status.code(), Some(1));
    }
}

/// FIFO を先に開いて待つことなく、前のファイルの結果を先に出力する。
#[cfg(target_os = "linux")]
#[test]
fn fifo_is_opened_in_turn() {
    use std::io::{BufRead, BufReader};
    let dir = workdir!("fifo");
    let names = mixed_operands(&dir);
    let fifo = dir.join("fifo");
    assert!(Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap()
        .success());
    let rest: Vec<&String> = names[13..].iter().filter(|n| n.starts_with('f')).collect();
    let mut child = Command::new(BIN)
        .args(["-a", "sha256", "--untagged"])
        .args(&names[..10])
        .arg("fifo")
        .args(&rest)
        .current_dir(&dir)
        .env("OMP_NUM_THREADS", "4")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    for name in &names[..10] {
        let line = lines.next().unwrap().unwrap();
        assert!(line.ends_with(&format!(" {name}")), "{line}");
    }
    // ここまでの行は、FIFO に書く前に届く
    std::fs::write(&fifo, b"hello\n").unwrap();
    assert_eq!(
        lines.next().unwrap().unwrap(),
        format!("{HELLO_SHA256}  fifo")
    );
    assert_eq!(lines.count(), rest.len());
    assert!(child.wait().unwrap().success());
}

/// 合計が並列にする大きさを超えるファイルを作り、名前を返す。
#[cfg(target_os = "linux")]
fn big_files(dir: &Path) -> Vec<String> {
    (0..6)
        .map(|i| {
            let name = format!("big{i}");
            std::fs::write(dir.join(&name), vec![i; 2_000_000]).unwrap();
            name
        })
        .collect()
}

/// 待たされる入力より後ろのファイルは、それを読み終えてから読む。書く側は、読み手が開いた後・閉じる前に
/// 後ろのファイル `out` を書き換える。
#[cfg(target_os = "linux")]
#[test]
fn files_after_a_waiting_input_are_read_later() {
    use std::io::{BufRead, BufReader, Read};
    let dir = workdir!("barrier");
    let big = big_files(&dir);
    let fifo = dir.join("fifo");
    assert!(Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap()
        .success());
    std::os::unix::fs::symlink("fifo", dir.join("link")).unwrap();
    std::fs::write(dir.join("out"), b"new contents\n").unwrap();
    let mut args = vec!["-a", "sha256", "--tag"];
    args.extend(big.iter().map(String::as_str));
    args.push("out");
    let sums = stdout_of(&cksum_in(&dir, &args, b""));
    let sum = |name: &str| {
        let line = sums.lines().find(|l| l.contains(&format!("({name})")));
        line.unwrap().to_owned()
    };
    let all = ["-", "/dev/stdin", "/dev/fd/0", "fifo", "link"];
    // (前にあるファイルの数, 待たされる入力)
    for (before, inputs) in [(1, &all[..]), (0, &["-"]), (5, &["fifo"])] {
        for &waiting in inputs {
            for check in [false, true] {
                std::fs::write(dir.join("out"), b"old").unwrap();
                let names: Vec<&str> = big[..before]
                    .iter()
                    .map(String::as_str)
                    .chain([waiting, "out"])
                    .chain(big[before..].iter().map(String::as_str))
                    .collect();
                let mut expected: Vec<String> = names
                    .iter()
                    .map(|n| match *n {
                        n if n == waiting => format!("SHA256 ({n}) = {HELLO_SHA256}"),
                        n => sum(n),
                    })
                    .collect();
                let mut cmd = Command::new(BIN);
                cmd.args(["-a", "sha256"]);
                if check {
                    std::fs::write(dir.join("list"), expected.join("\n") + "\n").unwrap();
                    cmd.args(["-c", "list"]);
                    expected = names.iter().map(|n| format!("{n}: OK")).collect();
                } else {
                    cmd.args(&names);
                }
                let mut child = cmd
                    .current_dir(&dir)
                    .env("LC_ALL", "C")
                    .env("OMP_NUM_THREADS", "4")
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap();
                let mut stdout = BufReader::new(child.stdout.take().unwrap());
                let mut got = String::new();
                for _ in 0..before {
                    stdout.read_line(&mut got).unwrap();
                }
                let mut input: Box<dyn Write> = if waiting.contains("fifo") || waiting == "link" {
                    // 読み手が開くまで待つ
                    Box::new(std::fs::File::options().write(true).open(&fifo).unwrap())
                } else {
                    Box::new(child.stdin.take().unwrap())
                };
                input.write_all(b"hello\n").unwrap();
                std::fs::write(dir.join("out"), b"new contents\n").unwrap();
                drop(input);
                stdout.read_to_string(&mut got).unwrap();
                let got: Vec<&str> = got.lines().collect();
                assert_eq!(got, expected, "{before} {waiting} {check}");
                assert!(child.wait().unwrap().success());
            }
        }
    }
}

/// 記述子の番号を指す名前が、他のスレッドの開いたファイルにならない。
#[cfg(target_os = "linux")]
#[test]
fn closed_descriptors_with_threads() {
    let dir = workdir!("closed_fds");
    let big = big_files(&dir);
    std::os::unix::fs::symlink("/dev/fd/4", dir.join("link")).unwrap();
    let mut names = Vec::new();
    for (i, big) in big.iter().cycle().take(18).enumerate() {
        names.push(big.clone());
        names.push(match i % 4 {
            0 => format!("/dev/fd/{}", 3 + i % 5),
            1 => format!("/proc/self/fd/{}", 3 + i % 5),
            2 => format!("/proc/thread-self/fd/{}", 3 + i % 5),
            _ => "link".to_owned(),
        });
    }
    let run = |threads: &str| {
        let close = "exec 3<&- 4<&- 5<&- 6<&- 7<&- 8<&- 9<&-; exec \"$0\" \"$@\"";
        Command::new("/bin/sh")
            .args(["-c", close, BIN, "-a", "sha256"])
            .args(&names)
            .env("LC_ALL", "C")
            .env("OMP_NUM_THREADS", threads)
            .current_dir(&dir)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let expected = run("1");
    assert_eq!(
        stderr_of(&expected)
            .matches("No such file or directory")
            .count(),
        18
    );
    for _ in 0..2 {
        let out = run("8");
        assert_eq!(stderr_of(&out), stderr_of(&expected));
        assert_eq!(stdout_of(&out), stdout_of(&expected));
    }
}

/// 大きな入力が続いたら、既定の容量のパイプを広げる (`fsh_common::pipegrow`)。小さい入力では変えない。
#[cfg(target_os = "linux")]
#[test]
fn large_input_grows_the_pipe() {
    let input = b"0123456789abcdef\n".repeat(300_000);
    for args in [&["-a", "crc"], &["-a", "sha256"]] {
        for (input, expected) in [(&input[..], 256 << 10), (&input[..17_000], 64 << 10)] {
            let mut cmd = Command::new(BIN);
            cmd.args(args).env("LC_ALL", "C");
            let Some((stdin, _, _)) = fsh_testutil::pipe_capacities(cmd, input) else {
                return;
            };
            assert_eq!(stdin, expected, "{args:?} {}", input.len());
        }
    }
}

/// 一覧を標準入力から読んでも記述子を増やさないので、一覧にある `/dev/fd/3` は開けない。
#[cfg(target_os = "linux")]
#[test]
fn list_from_stdin_is_not_on_another_descriptor() {
    let dir = fsh_testutil::fresh_dir(Path::new(env!("CARGO_TARGET_TMPDIR")).join("list_fd"));
    let list = format!("{HELLO_SHA256}  a\n{HELLO_SHA256}  /dev/fd/3\n");
    std::fs::write(dir.join("a"), "hello\n").unwrap();
    std::fs::write(dir.join("list"), list).unwrap();
    let out = Command::new("sh")
        .args(["-c", "exec \"$0\" -a sha256 -c - < list 3<&-", BIN])
        .current_dir(&dir)
        .env("LC_ALL", "C")
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "a: OK\n/dev/fd/3: FAILED open or read\n"
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.starts_with("cksum: /dev/fd/3: No such file or directory\n"),
        "{err}"
    );
}
