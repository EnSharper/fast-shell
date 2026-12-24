//! `sum` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `sum` の出力に合わせている。

use fsh_testutil::{stderr_of, stdout_of, workdir};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_sum");

fn sum_in(dir: &Path, args: &[&str], stdin: &[u8]) -> Output {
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

#[test]
fn bsd_from_stdin() {
    let out = sum_in(Path::new("."), &[], b"hello\n");
    assert_eq!(stdout_of(&out), "36979     1\n");
    let out = sum_in(Path::new("."), &["-r"], b"");
    assert_eq!(stdout_of(&out), "00000     0\n");
    // 1 KiB 単位で切り上げる
    let out = sum_in(Path::new("."), &[], &[b'x'; 1025]);
    assert_eq!(stdout_of(&out), "00056     2\n");
}

#[test]
fn sysv_from_stdin() {
    let out = sum_in(Path::new("."), &["-s"], b"hello\n");
    assert_eq!(stdout_of(&out), "542 1\n");
    let out = sum_in(Path::new("."), &["--sysv"], &[b'x'; 100_000]);
    assert_eq!(stdout_of(&out), "7095 196\n");
}

#[test]
fn file_names_and_errors() {
    let dir = workdir!("files");
    std::fs::write(dir.join("h"), b"hello\n").unwrap();
    let out = sum_in(&dir, &["h", "missing", "-"], b"abc");
    assert_eq!(stdout_of(&out), "36979     1 h\n16556     1 -\n");
    assert!(stderr_of(&out).starts_with("sum: missing: "));
    assert_eq!(out.status.code(), Some(1));
    // ファイルを 1 つだけ指定しても名前を表示する
    let out = sum_in(&dir, &["-s", "h"], b"");
    assert_eq!(stdout_of(&out), "542 1 h\n");
}

#[test]
fn option_errors() {
    let out = sum_in(Path::new("."), &["-x"], b"");
    assert_eq!(
        stderr_of(&out),
        "sum: invalid option -- 'x'\nTry 'sum --help' for more information.\n"
    );
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn help_and_version() {
    fsh_testutil::assert_help(BIN, &["--help"], "Usage: sum [OPTION]... [FILE]...\n");
    fsh_testutil::assert_version(BIN, &["--version"], "sum");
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
        for args in [&["-r"][..], &["-s"]] {
            let mut file = std::fs::File::open(&path).unwrap();
            file.seek(SeekFrom::Start(start as u64)).unwrap();
            let got = Command::new(BIN)
                .args(args)
                .env("LC_ALL", "C")
                .stdin(file.try_clone().unwrap())
                .output()
                .unwrap();
            let want = sum_in(&dir, args, &data[start..]);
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
    for args in [&["-r"], &["-s"]] {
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
