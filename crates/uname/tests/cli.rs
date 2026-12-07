//! `uname`・`arch` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の出力に合わせている (Linux の `-p`・`-i` は Ubuntu のパッチ版ではなく上流の `unknown`)。
//! 値そのものは環境によって変わるため、要素どうしの関係 (並び・区切り・省略) を確かめる。

use std::process::{Command, Output};

const UNAME: &str = env!("CARGO_BIN_EXE_uname");
const ARCH: &str = env!("CARGO_BIN_EXE_arch");

fn run_env(bin: &str, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .env("LC_ALL", "C")
        .env_remove("POSIXLY_CORRECT");
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.output().unwrap()
}

/// (標準出力, 標準エラー, 終了コード)
fn result_env(bin: &str, args: &[&str], env: &[(&str, &str)]) -> (String, String, i32) {
    let out = run_env(bin, args, env);
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn result(bin: &str, args: &[&str]) -> (String, String, i32) {
    result_env(bin, args, &[])
}

/// 成功したときの標準出力 (末尾の改行を除く)。
fn stdout(bin: &str, args: &[&str]) -> String {
    let (out, err, code) = result(bin, args);
    assert_eq!((err.as_str(), code), ("", 0), "{args:?}");
    out.strip_suffix('\n').expect("改行で終わる").to_owned()
}

#[test]
fn default_is_kernel_name() {
    let s = stdout(UNAME, &["-s"]);
    assert_eq!(stdout(UNAME, &[]), s);
    assert_eq!(stdout(UNAME, &["--kernel-name"]), s);
    assert_eq!(stdout(UNAME, &["--sysname"]), s);
    #[cfg(target_os = "linux")]
    assert_eq!(s, "Linux");
    #[cfg(target_vendor = "apple")]
    assert_eq!(s, "Darwin");
    #[cfg(windows)]
    assert_eq!(s, "Windows_NT");
}

#[test]
fn long_options() {
    for (short, longs) in [
        ("-n", &["--nodename", "--node"][..]),
        ("-r", &["--kernel-release", "--release", "--rel"]),
        ("-v", &["--kernel-version", "--kernel-v"]),
        ("-m", &["--machine"]),
        ("-p", &["--processor"]),
        ("-i", &["--hardware-platform"]),
        ("-o", &["--operating-system"]),
        ("-a", &["--all"]),
    ] {
        let expected = stdout(UNAME, &[short]);
        for long in longs {
            assert_eq!(stdout(UNAME, &[long]), expected, "{long}");
        }
    }
}

/// 出力の順序は引数の順序によらず -s -n -r -v -m -p -i -o。
#[test]
fn fixed_order() {
    let elems: Vec<String> = ["-s", "-n", "-r", "-v", "-m", "-p", "-i", "-o"]
        .iter()
        .map(|o| stdout(UNAME, &[o]))
        .collect();
    assert_eq!(stdout(UNAME, &["-snrvmpio"]), elems.join(" "));
    assert_eq!(stdout(UNAME, &["-oipmvrns"]), elems.join(" "));
    assert_eq!(
        stdout(UNAME, &["-m", "-s"]),
        format!("{} {}", elems[0], elems[4])
    );
    assert_eq!(
        stdout(UNAME, &["-o", "-r", "-r"]),
        format!("{} {}", elems[2], elems[7])
    );
    // -a は -p・-i が不明なら省く
    let known: Vec<&str> = elems
        .iter()
        .enumerate()
        .filter(|&(i, e)| !((i == 5 || i == 6) && e == "unknown"))
        .map(|(_, e)| e.as_str())
        .collect();
    assert_eq!(stdout(UNAME, &["-a"]), known.join(" "));
    // -a の前後の指定は -a に含まれる
    assert_eq!(stdout(UNAME, &["-s", "-a", "-p"]), known.join(" "));
}

#[cfg(target_os = "linux")]
#[test]
fn linux_values() {
    let m = stdout(UNAME, &["-m"]);
    // 上流の GNU 9.4 と同じく -p・-i は unknown (-a では省く)
    assert_eq!(stdout(UNAME, &["-p"]), "unknown");
    assert_eq!(stdout(UNAME, &["-i"]), "unknown");
    assert_eq!(stdout(UNAME, &["-o"]), "GNU/Linux");
    assert_eq!(stdout(UNAME, &["-pio"]), "unknown unknown GNU/Linux");
    assert!(stdout(UNAME, &["-a"]).ends_with(&format!(" {m} GNU/Linux")));
    // macOS 以外では UNAME_* の環境変数は使わない
    let (out, _, _) = result_env(UNAME, &["-s"], &[("UNAME_SYSNAME", "foo")]);
    assert_eq!(out, "Linux\n");
}

#[cfg(target_vendor = "apple")]
#[test]
fn apple_values() {
    let expected = if cfg!(target_arch = "aarch64") {
        "arm"
    } else {
        "i386"
    };
    assert_eq!(stdout(UNAME, &["-p"]), expected);
    assert_eq!(stdout(UNAME, &["-i"]), "unknown");
    assert_eq!(stdout(UNAME, &["-o"]), "Darwin");
    // macOS の GNU は UNAME_* の環境変数で値を上書きできる
    let (out, _, _) = result_env(
        UNAME,
        &["-snm"],
        &[("UNAME_SYSNAME", "foo"), ("UNAME_MACHINE", "bar")],
    );
    assert!(out.starts_with("foo ") && out.ends_with(" bar\n"), "{out}");
}

#[cfg(windows)]
#[test]
fn windows_values() {
    assert_eq!(stdout(UNAME, &["-p"]), "unknown");
    assert_eq!(stdout(UNAME, &["-i"]), "unknown");
    assert_eq!(stdout(UNAME, &["-o"]), "MS/Windows");
    let r = stdout(UNAME, &["-r"]);
    assert!(
        r.contains('.') && r.split('.').all(|n| n.parse::<u32>().is_ok()),
        "{r}"
    );
    assert!(stdout(UNAME, &["-v"]).parse::<u32>().is_ok());
}

#[test]
fn arch_is_machine() {
    let m = stdout(UNAME, &["-m"]);
    assert_eq!(stdout(ARCH, &[]), m);
    assert_eq!(stdout(ARCH, &["--"]), m);
}

#[test]
fn usage_errors() {
    let try_uname = "Try 'uname --help' for more information.\n";
    let try_arch = "Try 'arch --help' for more information.\n";
    let cases: [(&str, &[&str], String); 9] = [
        (
            UNAME,
            &["-x"],
            format!("uname: invalid option -- 'x'\n{try_uname}"),
        ),
        (
            UNAME,
            &["a"],
            format!("uname: extra operand 'a'\n{try_uname}"),
        ),
        (
            UNAME,
            &["-s", "a", "b"],
            format!("uname: extra operand 'a'\n{try_uname}"),
        ),
        (
            UNAME,
            &["--", "-a"],
            format!("uname: extra operand '-a'\n{try_uname}"),
        ),
        (
            UNAME,
            &["--k"],
            format!(
                "uname: option '--k' is ambiguous; possibilities: '--kernel-name' \
                 '--kernel-release' '--kernel-version'\n{try_uname}"
            ),
        ),
        (
            UNAME,
            &["--all=1"],
            format!("uname: option '--all' doesn't allow an argument\n{try_uname}"),
        ),
        (
            ARCH,
            &["-m"],
            format!("arch: invalid option -- 'm'\n{try_arch}"),
        ),
        (
            ARCH,
            &["--machine"],
            format!("arch: unrecognized option '--machine'\n{try_arch}"),
        ),
        (ARCH, &["x"], format!("arch: extra operand 'x'\n{try_arch}")),
    ];
    for (bin, args, err) in cases {
        assert_eq!(result(bin, args), (String::new(), err, 1), "{args:?}");
    }
    // UTF-8 のロケールでは引用符が変わる
    assert_eq!(
        result_env(UNAME, &["x"], &[("LC_ALL", "C.UTF-8")]),
        (
            String::new(),
            format!("uname: extra operand \u{2018}x\u{2019}\n{try_uname}"),
            1
        )
    );
}

#[test]
fn operand_and_help_order() {
    // オペランドの後ろのオプションも解釈する (--help が余分な引数より先)
    let (out, err, code) = result(UNAME, &["x", "--help"]);
    assert!(out.starts_with("Usage: uname [OPTION]...\n"), "{out}");
    assert_eq!((err.as_str(), code), ("", 0));
    // POSIXLY_CORRECT なら最初のオペランドで止まる
    assert_eq!(
        result_env(UNAME, &["x", "--help"], &[("POSIXLY_CORRECT", "1")]),
        (
            String::new(),
            "uname: extra operand 'x'\nTry 'uname --help' for more information.\n".to_owned(),
            1
        )
    );
    // 不正なオプションは余分な引数より先に報告する
    let (_, err, code) = result(UNAME, &["x", "-x"]);
    assert_eq!(
        (err.lines().next(), code),
        (Some("uname: invalid option -- 'x'"), 1)
    );
}

#[test]
fn help_and_version() {
    let (out, _, code) = result(UNAME, &["--help"]);
    assert!(out.starts_with("Usage: uname [OPTION]...\n"));
    assert!(out.contains("  -o, --operating-system   print the operating system\n"));
    assert_eq!(code, 0);
    let (out, _, code) = result(ARCH, &["--he"]);
    assert!(out.starts_with("Usage: arch [OPTION]...\nPrint machine architecture.\n"));
    assert_eq!(code, 0);
    for (bin, name) in [(UNAME, "uname"), (ARCH, "arch")] {
        let (out, _, code) = result(bin, &["--version"]);
        assert_eq!(
            (out, code),
            (
                format!("{name} (fast-shell) {}\n", env!("CARGO_PKG_VERSION")),
                0
            )
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn write_error() {
    let full = std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap();
    for bin in [UNAME, ARCH] {
        let out = Command::new(bin)
            .env("LC_ALL", "C")
            .stdout(full.try_clone().unwrap())
            .output()
            .unwrap();
        let name = if bin == UNAME { "uname" } else { "arch" };
        assert_eq!(
            (String::from_utf8(out.stderr).unwrap(), out.status.code()),
            (
                format!("{name}: write error: No space left on device\n"),
                Some(1)
            )
        );
    }
}
