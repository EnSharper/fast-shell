//! `shred` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `shred` の出力に合わせている。乱数源には決まった内容の
//! ファイル (`--random-source`) を使い、GNU と同じ模様の順序・同じ書き込み内容になることを
//! 確かめる。テストは `target/tmp` の下に作ったファイルだけを対象にする。

use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_shred");

/// テストごとの作業ディレクトリ (`target/tmp` 以下)。乱数源 `rs` を置く。
fn workdir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("shred-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("rs"), random_source()).unwrap();
    dir
}

/// 乱数源の内容 (GNU の期待値を作ったときと同じ)。
fn random_source() -> Vec<u8> {
    (0..20000usize)
        .map(|i| ((i * 37 + 11) * (i / 256 + 1)) as u8)
        .collect()
}

/// (標準出力, 標準エラー, 終了コード)
fn run_in(dir: &Path, args: &[&str], locale: &str) -> (String, String, i32) {
    let out = Command::new(BIN)
        .args(args)
        .current_dir(dir)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", locale)
        .output()
        .unwrap();
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn run(dir: &Path, args: &[&str]) -> (String, String, i32) {
    run_in(dir, args, "C")
}

/// 成功して標準エラーに出したメッセージ。
fn succeeds(dir: &Path, args: &[&str]) -> String {
    let (out, err, code) = run(dir, args);
    assert_eq!((out.as_str(), code), ("", 0), "{args:?}: {err}");
    err
}

/// 失敗して標準エラーに出したメッセージ。
fn fails(dir: &Path, args: &[&str]) -> String {
    let (out, err, code) = run(dir, args);
    assert_eq!((out.as_str(), code), ("", 1), "{args:?}");
    err
}

fn read(dir: &Path, name: &str) -> Vec<u8> {
    std::fs::read(dir.join(name)).unwrap()
}

#[test]
fn pattern_order_matches_gnu() {
    let dir = workdir("order");
    std::fs::write(dir.join("f"), b"0123456789").unwrap();
    let err = succeeds(&dir, &["-v", "-n", "30", "-x", "--random-source=rs", "f"]);
    let names = [
        "random", "b6db6d", "999999", "666666", "492492", "a49249", "444444", "888888", "6db6db",
        "eeeeee", "random", "36db6d", "777777", "924924", "aaaaaa", "222222", "800000", "db6db6",
        "cccccc", "249249", "random", "111111", "555555", "c92492", "ffffff", "bbbbbb", "000000",
        "333333", "dddddd", "random",
    ];
    let expected: String = names
        .iter()
        .enumerate()
        .map(|(i, n)| format!("shred: f: pass {}/30 ({n})...\n", i + 1))
        .collect();
    assert_eq!(err, expected);
    // 最後の乱数のパスの内容
    assert_eq!(
        read(&dir, "f"),
        [0x67, 0x8c, 0xb1, 0xd6, 0xfb, 0x20, 0x45, 0x6a, 0x8f, 0xb4]
    );
}

#[test]
fn zero_pass() {
    let dir = workdir("zero");
    std::fs::write(dir.join("f"), b"0123456789").unwrap();
    let err = succeeds(
        &dir,
        &["-v", "-n", "7", "-z", "-x", "--random-source=rs", "f"],
    );
    assert_eq!(
        err,
        "shred: f: pass 1/8 (random)...\n\
         shred: f: pass 2/8 (000000)...\n\
         shred: f: pass 3/8 (ffffff)...\n\
         shred: f: pass 4/8 (random)...\n\
         shred: f: pass 5/8 (555555)...\n\
         shred: f: pass 6/8 (aaaaaa)...\n\
         shred: f: pass 7/8 (random)...\n\
         shred: f: pass 8/8 (000000)...\n"
    );
    assert_eq!(read(&dir, "f"), [0; 10]);
}

#[test]
fn random_pass_uses_source_bytes() {
    let dir = workdir("random");
    std::fs::write(dir.join("g"), b"abcde").unwrap();
    succeeds(&dir, &["-x", "-n", "1", "--random-source=rs", "g"]);
    assert_eq!(read(&dir, "g"), &random_source()[..5]);
}

/// `-x` が無ければ、小さいファイルは元の大きさで一度上書きしてから、ブロックの大きさまで
/// 上書きする。
#[cfg(unix)]
#[test]
fn rounds_up_to_block_size() {
    use std::os::unix::fs::MetadataExt;
    let dir = workdir("round");
    std::fs::write(dir.join("f"), b"0123456789").unwrap();
    let blksize = std::fs::metadata(dir.join("f")).unwrap().blksize() as usize;
    succeeds(&dir, &["-n", "1", "--random-source=rs", "f"]);
    assert_eq!(read(&dir, "f"), &random_source()[10..10 + blksize]);
}

#[test]
fn size_option() {
    let dir = workdir("size");
    std::fs::write(dir.join("f"), b"0123456789").unwrap();
    succeeds(&dir, &["-n", "0", "-z", "-s", "4", "f"]);
    assert_eq!(read(&dir, "f"), b"\0\0\0\x00456789");
    std::fs::write(dir.join("g"), b"").unwrap();
    succeeds(&dir, &["-n", "0", "-z", "-s", "0x10", "g"]);
    assert_eq!(read(&dir, "g"), [0; 16]);
}

#[test]
fn remove_wipe() {
    let dir = workdir("wipe");
    std::fs::create_dir(dir.join("d")).unwrap();
    std::fs::write(dir.join("d/name"), b"abc").unwrap();
    let err = succeeds(
        &dir,
        &["-v", "-n1", "--remove=wipe", "--random-source=rs", "d/name"],
    );
    assert_eq!(
        err,
        "shred: d/name: pass 1/1 (random)...\n\
         shred: d/name: removing\n\
         shred: d/name: renamed to d/0000\n\
         shred: d/0000: renamed to d/000\n\
         shred: d/000: renamed to d/00\n\
         shred: d/00: renamed to d/0\n\
         shred: d/name: removed\n"
    );
    assert_eq!(std::fs::read_dir(dir.join("d")).unwrap().count(), 0);
}

#[test]
fn remove_wipe_skips_existing_names() {
    let dir = workdir("collide");
    for (name, data) in [("ab", "x"), ("00", "y"), ("01", "y"), ("0", "z")] {
        std::fs::write(dir.join(name), data).unwrap();
    }
    let err = succeeds(&dir, &["-v", "-n0", "-u", "ab"]);
    assert_eq!(
        err,
        "shred: ab: removing\n\
         shred: ab: renamed to 02\n\
         shred: 02: renamed to 1\n\
         shred: ab: removed\n"
    );
    for (name, data) in [("00", "y"), ("01", "y"), ("0", "z")] {
        assert_eq!(read(&dir, name), data.as_bytes());
    }
    assert!(!dir.join("1").exists());
}

#[test]
fn remove_unlink() {
    let dir = workdir("unlink");
    std::fs::write(dir.join("x"), b"abc").unwrap();
    let err = succeeds(
        &dir,
        &["-v", "-n1", "--remove=unlink", "--random-source=rs", "x"],
    );
    assert_eq!(
        err,
        "shred: x: pass 1/1 (random)...\nshred: x: removing\nshred: x: removed\n"
    );
    assert!(!dir.join("x").exists());
}

#[test]
fn random_source_errors() {
    let dir = workdir("rserr");
    std::fs::write(dir.join("x"), b"abc").unwrap();
    std::fs::write(dir.join("short"), &random_source()[..2]).unwrap();
    assert_eq!(
        fails(&dir, &["--random-source=rs", "--random-source=rs2", "x"]),
        "shred: multiple random sources specified\n"
    );
    let enoent = fsh_common::io_error_message(&std::fs::File::open(dir.join("nope")).unwrap_err());
    assert_eq!(
        fails(&dir, &["-n1", "--random-source=nope", "x"]),
        format!("shred: nope: {enoent}\n")
    );
    // 乱数源が尽きたら直ちに終了する (書き込む前なので内容は変わらない)
    assert_eq!(
        fails(&dir, &["-n1", "-x", "--random-source=short", "x", "y"]),
        "shred: 'short': end of file\n"
    );
    assert_eq!(read(&dir, "x"), b"abc");
    let (_, err, code) = run_in(&dir, &["-n5", "--random-source=short", "x"], "C.UTF-8");
    assert_eq!(
        (err.as_str(), code),
        ("shred: \u{2018}short\u{2019}: end of file\n", 1)
    );
}

#[test]
fn file_errors() {
    let dir = workdir("ferr");
    std::fs::create_dir(dir.join("d")).unwrap();
    std::fs::write(dir.join("f"), b"abc").unwrap();
    let err = fails(&dir, &["-n1", "--random-source=rs", "nofile", "f", "d"]);
    #[cfg(unix)]
    assert_eq!(
        err,
        "shred: nofile: failed to open for writing: No such file or directory\n\
         shred: d: failed to open for writing: Is a directory\n"
    );
    #[cfg(not(unix))]
    assert!(err.starts_with("shred: nofile: failed to open for writing: "));
}

#[test]
fn usage_errors() {
    let dir = workdir("usage");
    assert_eq!(
        fails(&dir, &[]),
        "shred: missing file operand\nTry 'shred --help' for more information.\n"
    );
    assert_eq!(
        fails(&dir, &["-n", "x", "f"]),
        "shred: invalid number of passes: 'x'\n"
    );
    assert_eq!(
        fails(&dir, &["-n", "99999999999999999999", "f"]),
        "shred: invalid number of passes: '99999999999999999999': Value too large for defined data type\n"
    );
    assert_eq!(
        fails(&dir, &["-s", "1x", "f"]),
        "shred: invalid file size: '1x'\n"
    );
    assert_eq!(
        fails(&dir, &["--remove=bogus", "f"]),
        "shred: invalid argument 'bogus' for '--remove'\n\
         Valid arguments are:\n  - 'unlink'\n  - 'wipe'\n  - 'wipesync'\n\
         Try 'shred --help' for more information.\n"
    );
    assert_eq!(
        fails(&dir, &["--remove=wip", "f"]),
        "shred: ambiguous argument 'wip' for '--remove'\n\
         Valid arguments are:\n  - 'unlink'\n  - 'wipe'\n  - 'wipesync'\n\
         Try 'shred --help' for more information.\n"
    );
    assert_eq!(
        fails(&dir, &["-k", "f"]),
        "shred: invalid option -- 'k'\nTry 'shred --help' for more information.\n"
    );
}

/// 大きなファイル (書き込みの単位を大きくする経路と、乱数を別のスレッドで作る経路)。
#[test]
fn big_file() {
    let dir = workdir("big");
    let len = 3 * 1024 * 1024 + 12345;
    let src: Vec<u8> = (0..3 * len)
        .map(|i: usize| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    std::fs::write(dir.join("src"), &src).unwrap();
    let orig: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();

    // --random-source の乱数のパスは FILE の先頭から順に使う
    std::fs::write(dir.join("f"), &orig).unwrap();
    succeeds(&dir, &["-x", "-n", "1", "--random-source=src", "f"]);
    assert_eq!(read(&dir, "f"), &src[..len]);

    // 模様を含むパスの後に 0 で上書きしても、大きさは保たれ全体が 0 になる
    std::fs::write(dir.join("f"), &orig).unwrap();
    succeeds(&dir, &["-x", "-n", "6", "-z", "--random-source=src", "f"]);
    let got = read(&dir, "f");
    assert_eq!(got.len(), len);
    assert!(got.iter().all(|&b| b == 0));

    // OS の乱数 (別のスレッドで作る)
    std::fs::write(dir.join("g"), &orig).unwrap();
    succeeds(&dir, &["-x", "-n", "2", "-z", "g"]);
    let got = read(&dir, "g");
    assert_eq!(got.len(), len);
    assert!(got.iter().all(|&b| b == 0));
    std::fs::write(dir.join("g"), &orig).unwrap();
    succeeds(&dir, &["-x", "-n", "1", "g"]);
    let got = read(&dir, "g");
    assert_eq!(got.len(), len);
    // 1 MiB ごとに見ても元の内容とは違う
    for (a, b) in got.chunks(1 << 20).zip(orig.chunks(1 << 20)) {
        assert_ne!(a, b);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn help_and_version() {
    let dir = workdir("help");
    let (out, err, code) = run(&dir, &["--help"]);
    assert!(out.starts_with("Usage: shred [OPTION]... FILE...\n"));
    assert!(out.contains("  -z, --zero     add a final overwrite with zeros to hide shredding\n"));
    assert_eq!((err.as_str(), code), ("", 0));
    let (out, _, code) = run(&dir, &["--version"]);
    assert!(out.starts_with("shred (fast-shell) "));
    assert_eq!(code, 0);
}
