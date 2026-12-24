//! `basenc` バイナリを実際に起動して出力を確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `basenc` の出力に合わせている。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_basenc");

/// テストごとの作業ディレクトリ (`target/tmp` 以下)。
fn workdir(name: &str) -> PathBuf {
    let dir = fsh_testutil::workdir!(name);
    std::fs::create_dir_all(dir.join("d")).unwrap();
    dir
}

/// 標準入力をパイプで与えて実行する。
fn run_in(dir: &Path, args: &[&str], stdin: &[u8]) -> Output {
    let mut child = Command::new(BIN)
        .args(args)
        .current_dir(dir)
        .env_remove("POSIXLY_CORRECT")
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut child_stdin = child.stdin.take().unwrap();
    let stdin = stdin.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = child_stdin.write_all(&stdin);
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    out
}

fn run(args: &[&str], stdin: &[u8]) -> Output {
    run_in(Path::new("."), args, stdin)
}

/// 正常終了を確かめて標準出力を返す。
fn ok(args: &[&str], stdin: &[u8]) -> Vec<u8> {
    let out = run(args, stdin);
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0));
    out.stdout
}

/// 終了コード 1 を確かめて (標準出力, 標準エラー) を返す。
fn fail(args: &[&str], stdin: &[u8]) -> (Vec<u8>, String) {
    let out = run(args, stdin);
    assert_eq!(out.status.code(), Some(1));
    (out.stdout, String::from_utf8(out.stderr).unwrap())
}

const SAMPLE: &[u8] = b"\xfb\xffhello";

#[test]
fn encodings() {
    let cases: [(&str, &[u8]); 7] = [
        ("--base64", b"+/9oZWxsbw==\n"),
        ("--base64url", b"-_9oZWxsbw==\n"),
        ("--base32", b"7P7WQZLMNRXQ====\n"),
        ("--base32hex", b"VFVMGPBCDHNG====\n"),
        ("--base16", b"FBFF68656C6C6F\n"),
        (
            "--base2msbf",
            b"11111011111111110110100001100101011011000110110001101111\n",
        ),
        (
            "--base2lsbf",
            b"11011111111111110001011010100110001101100011011011110110\n",
        ),
    ];
    for (opt, expected) in cases {
        assert_eq!(ok(&[opt], SAMPLE), expected, "{opt}");
        let decoded = ok(&[opt, "-d"], expected);
        assert_eq!(decoded, SAMPLE, "{opt}");
    }
    // 後に指定したものが優先される
    assert_eq!(ok(&["--z85", "--base16"], b"A"), b"41\n");
    assert_eq!(
        ok(&["--z85"], b"\x86\x4F\xD2\x6F\xB5\x59\xF7\x5B"),
        b"HelloWorld\n"
    );
    assert_eq!(
        ok(&["--z85", "-d"], b"Hello\nWorld\n"),
        b"\x86\x4F\xD2\x6F\xB5\x59\xF7\x5B"
    );
}

#[test]
fn wrap() {
    assert_eq!(ok(&["--base16", "-w", "4"], b"hello"), b"6865\n6C6C\n6F\n");
    assert_eq!(ok(&["--base16", "-w", "0"], b"hello"), b"68656C6C6F");
    assert_eq!(ok(&["--base16", "--wrap=5"], b"hello"), b"68656\nC6C6F\n");
    assert_eq!(ok(&["--base16"], b""), b"");
    // 既定は 76 桁
    let out = ok(&["--base16"], &[0u8; 50]);
    assert_eq!(out.len(), 100 + 2);
    assert_eq!(out[76], b'\n');
    // intmax_t を超える幅は折り返さない
    assert_eq!(
        ok(&["--base16", "-w", "99999999999999999999"], &[0u8; 50]).len(),
        100
    );
}

/// 何度かに分けて読む大きさの入力を、いろいろな幅と端数で符号化し、復号すると元に戻る。
/// 折り返した結果は、折り返さない結果を 1 行ずつ区切ったものと同じになる。
#[test]
fn large_inputs() {
    let data: Vec<u8> = (0..300_001u32)
        .map(|i| (i.wrapping_mul(0x9e37_79b1) >> 21) as u8)
        .collect();
    for encoding in ["--base64", "--base64url", "--base32", "--base32hex"] {
        for len in [245_760, 300_001] {
            let input = &data[..len];
            let whole = ok(&[encoding, "-w0"], input);
            assert_eq!(ok(&[encoding, "-d"], &whole), input, "{encoding} {len}");
            for width in ["1", "8", "76", "77", "1000", "99999999999999999999"] {
                let lines: Vec<u8> = match width.parse::<usize>() {
                    Ok(width) => whole
                        .chunks(width)
                        .flat_map(|line| line.iter().copied().chain(*b"\n"))
                        .collect(),
                    Err(_) => whole.clone(),
                };
                let out = ok(&[encoding, "-w", width], input);
                assert!(out == lines, "{encoding} {len} {width}");
            }
        }
    }
}

#[test]
fn z85_length() {
    let (out, err) = fail(&["--z85"], b"abc");
    assert!(out.is_empty());
    assert_eq!(
        err,
        "basenc: invalid input (length must be multiple of 4 characters)\n"
    );
    // GNU は 30720 バイトのブロックごとに符号化するため、エラーの前に最初のブロックだけを出力する
    let input = vec![0u8; 30720 + 6];
    let (out, _) = fail(&["--z85", "-w", "0"], &input);
    assert_eq!(out, vec![b'0'; 38400]);
    let (out, err) = fail(&["--z85", "-d"], b"Hell");
    assert!(out.is_empty());
    assert_eq!(err, "basenc: invalid input\n");
    // 2^32 以上になる組は不正
    fail(&["--z85", "-d"], b"%nSc1");
}

#[test]
fn decode_errors() {
    // 不正な文字の前までは出力する
    let (out, err) = fail(&["--base16", "-d"], b"68656X");
    assert_eq!(out, b"he");
    assert_eq!(err, "basenc: invalid input\n");
    // GNU 9.4 の base16 は小文字を受け付けない
    let (out, _) = fail(&["--base16", "-d"], b"6a");
    assert!(out.is_empty());
    let (out, _) = fail(&["--base2msbf", "-d"], b"0110100");
    assert!(out.is_empty());
    // -i ではアルファベット以外を除く ('=' は残るので base16 では不正になる)
    assert_eq!(ok(&["--base16", "-di"], b"68 65\r\n6x5"), b"hee");
    fail(&["--base16", "-di"], b"68=65");
    // base64url は '+' と '/' を受け付けない
    let (out, _) = fail(&["--base64url", "-d"], b"+/9oZWxsbw==");
    assert!(out.is_empty());
    assert_eq!(ok(&["--base64url", "-di"], b"+/aGk="), b"hi");
    // base32hex は W-Z を base32 の値として受け付ける (-i では除く)
    assert_eq!(ok(&["--base32hex", "-d"], b"MZXW6==="), b"\xb6\x6f\x63");
    let (out, _) = fail(&["--base32hex", "-di"], b"WXYZ2345");
    assert!(out.is_empty());
}

#[test]
fn base64url_rejects_whole_block() {
    // '+' を含む 5600 バイトのブロックは、その前の部分も出力しない
    let data = vec![0u8; 6000];
    let encoded = ok(&["--base64url", "-w", "0"], &data);
    let mut bad = encoded.clone();
    bad[5700] = b'+';
    let (out, _) = fail(&["--base64url", "-d"], &bad);
    assert_eq!(out.len(), 4200);
    let mut bad = encoded;
    bad[100] = b'/';
    let (out, _) = fail(&["--base64url", "-d"], &bad);
    assert!(out.is_empty());
}

#[test]
fn usage_errors() {
    let (_, err) = fail(&[], b"");
    assert_eq!(
        err,
        "basenc: missing encoding type\nTry 'basenc --help' for more information.\n"
    );
    let (_, err) = fail(&["--base64", "a", "b"], b"");
    assert_eq!(
        err,
        "basenc: extra operand 'b'\nTry 'basenc --help' for more information.\n"
    );
    let (_, err) = fail(&["--base64", "-w", "-1"], b"");
    assert_eq!(err, "basenc: invalid wrap size: '-1'\n");
    let (_, err) = fail(&["--base"], b"");
    assert_eq!(
        err,
        "basenc: option '--base' is ambiguous; possibilities: '--base64' '--base64url' \
         '--base32' '--base32hex' '--base16' '--base2msbf' '--base2lsbf'\n\
         Try 'basenc --help' for more information.\n"
    );
}

#[test]
fn files() {
    let dir = workdir("files");
    std::fs::write(dir.join("in"), b"hi").unwrap();
    let out = run_in(&dir, &["--base16", "in"], b"");
    assert_eq!(out.stdout, b"6869\n");
    let out = run_in(&dir, &["--base16", "missing"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).starts_with("basenc: missing: "));
    let out = run_in(&dir, &["--base16", "d"], b"");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stderr, b"basenc: read error: Is a directory\n");
    let out = run_in(&dir, &["--base16", "-d", "-"], b"6869");
    assert_eq!(out.stdout, b"hi");
}

#[test]
fn help_and_version() {
    let help = fsh_testutil::assert_help(BIN, &["--help"], "Usage: basenc [OPTION]... [FILE]\n");
    assert!(
        help.contains("      --z85             ascii85-like encoding"),
        "{help}"
    );
    fsh_testutil::assert_version(BIN, &["--version"], "basenc");
}

/// 大きな入力が続いたら、既定の容量のパイプを広げる (`fsh_common::pipegrow`)。小さい入力では変えない。
#[cfg(target_os = "linux")]
#[test]
fn large_input_grows_the_pipe() {
    let input = b"0123456789abcdef\n".repeat(300_000);
    for args in [["--base64", "-w0"], ["--base64", "-di"]] {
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
