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
