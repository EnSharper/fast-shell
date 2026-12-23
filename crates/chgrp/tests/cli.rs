//! `chgrp` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `chgrp` の出力に合わせている。処理の大部分は chown と共通
//! (chown の結合テストで確かめる) なので、chgrp に固有の解釈と表示を確かめる。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_chgrp");

const TRY_HELP: &str = "Try 'chgrp --help' for more information.\n";

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fsh-chgrp-{}-{name}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir).unwrap();
    }
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_in(dir: &Path, args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .current_dir(dir)
        .env("LC_ALL", "C")
        .env_remove("POSIXLY_CORRECT")
        .output()
        .unwrap()
}

/// (標準出力, 標準エラー, 終了コード)
fn result(out: Output) -> (String, String, i32) {
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn ok(stdout: &str) -> (String, String, i32) {
    (stdout.to_owned(), String::new(), 0)
}

fn os_error(code: i32) -> String {
    fsh_common::io_error_message(&std::io::Error::from_raw_os_error(code))
}

#[cfg(unix)]
fn group_name(gid: u32) -> String {
    // SAFETY: テストの中で結果をすぐに写す。
    let gr = unsafe { libc::getgrgid(gid) };
    if gr.is_null() {
        return gid.to_string();
    }
    // SAFETY: gr は NULL でなく、gr_name は NUL で終わる。
    unsafe { std::ffi::CStr::from_ptr((*gr).gr_name) }
        .to_string_lossy()
        .into_owned()
}

#[cfg(unix)]
fn group_of(path: &Path) -> u32 {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(path).unwrap().gid()
}

#[test]
fn usage_errors() {
    let dir = temp_dir("usage");
    let cases: [(&[&str], &str); 6] = [
        (&[], "chgrp: missing operand"),
        (&["g"], "chgrp: missing operand after 'g'"),
        (&["--reference=f"], "chgrp: missing operand"),
        (&["-y", "f"], "chgrp: invalid option -- 'y'"),
        // chgrp には --from が無い
        (&["--from=0", "0", "f"], "chgrp: unrecognized option '--from=0'"),
        (
            &["--no-", "0", "f"],
            "chgrp: option '--no-' is ambiguous; possibilities: '--no-dereference' '--no-preserve-root'",
        ),
    ];
    for (args, msg) in cases {
        assert_eq!(
            result(run_in(&dir, args)),
            (String::new(), format!("{msg}\n{TRY_HELP}"), 1),
            "{args:?}"
        );
    }
    let fatal: [(&[&str], &str); 5] = [
        (
            &["-R", "--dereference", "0", "f"],
            "chgrp: -R --dereference requires either -H or -L",
        ),
        (
            &["fsh-no-such-group", "f"],
            "chgrp: invalid group: 'fsh-no-such-group'",
        ),
        (&["4294967296", "f"], "chgrp: invalid group: '4294967296'"),
        (&["--", "-1", "f"], "chgrp: invalid group: '-1'"),
        (&["0:0", "f"], "chgrp: invalid group: '0:0'"),
    ];
    for (args, msg) in fatal {
        assert_eq!(
            result(run_in(&dir, args)),
            (String::new(), format!("{msg}\n"), 1),
            "{args:?}"
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn help_and_version() {
    let help = fsh_testutil::assert_help(
        BIN,
        &["--help"],
        "Usage: chgrp [OPTION]... GROUP FILE...\n  \
         or:  chgrp [OPTION]... --reference=RFILE FILE...\n",
    );
    assert!(!help.contains("--from"), "{help}");
    fsh_testutil::assert_version(BIN, &["--version"], "chgrp");
}

#[test]
fn empty_group_and_missing() {
    let dir = temp_dir("empty");
    std::fs::write(dir.join("f"), "").unwrap();
    // 空のグループは変えない指定
    assert_eq!(
        result(run_in(&dir, &["-v", "", "f"])),
        ok("ownership of 'f' retained\n")
    );
    // `(gid_t) -1` も受け付ける (変えない。表示は指定したグループの名前があるときの形)
    let (out, err, code) = result(run_in(&dir, &["-v", "4294967295", "f"]));
    assert!(out.starts_with("group of 'f' retained as "), "{out}");
    assert_eq!((err.as_str(), code), ("", 0));
    assert_eq!(
        result(run_in(&dir, &["-v", "0", "nonexist"])),
        (
            "failed to change group of 'nonexist' to 0\n".to_owned(),
            format!("chgrp: cannot access 'nonexist': {}\n", os_error(2)),
            1
        )
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn own_group() {
    let dir = temp_dir("own");
    std::fs::create_dir(dir.join("d")).unwrap();
    std::fs::write(dir.join("d/f"), "").unwrap();
    let gid = group_of(&dir.join("d/f"));
    let name = group_name(gid);
    assert_eq!(
        result(run_in(&dir, &["-v", &gid.to_string(), "d/f"])),
        ok(&format!("group of 'd/f' retained as {name}\n"))
    );
    assert_eq!(
        result(run_in(&dir, &["-c", &format!("+{gid}"), "d/f"])),
        ok("")
    );
    let dgid = group_of(&dir.join("d"));
    assert_eq!(
        result(run_in(&dir, &["-Rv", &gid.to_string(), "d"])),
        if dgid == gid {
            ok(&format!(
                "group of 'd/f' retained as {name}\ngroup of 'd' retained as {name}\n"
            ))
        } else {
            ok(&format!(
                "group of 'd/f' retained as {name}\nchanged group of 'd' from {} to {gid}\n",
                group_name(dgid)
            ))
        }
    );
    // --reference はグループだけ
    assert_eq!(
        result(run_in(&dir, &["-v", "--reference=d/f", "d"])),
        ok(&format!("group of 'd' retained as {name}\n"))
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// root でだけ、実際にグループを変える。名前は指定したとおりに表示する。
#[cfg(unix)]
#[test]
fn change_as_root() {
    // SAFETY: 引数の無いシステムコール。
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let dir = temp_dir("asroot");
    std::fs::write(dir.join("f"), "").unwrap();
    std::os::unix::fs::chown(dir.join("f"), Some(0), Some(0)).unwrap();
    let root_group = group_name(0);
    assert_eq!(
        result(run_in(&dir, &["-v", "+4242", "f"])),
        ok(&format!(
            "changed group of 'f' from {root_group} to +4242\n"
        ))
    );
    assert_eq!(group_of(&dir.join("f")), 4242);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 更新時刻が 2038 年より後の項目 (32bit の glibc の `time_t` が 32 ビットの版の `stat` は `EOVERFLOW` に
/// なる)。
#[cfg(unix)]
#[test]
fn mtime_after_2038() {
    use std::os::unix::fs::MetadataExt;
    let dir = temp_dir("y2038");
    std::fs::create_dir(dir.join("d")).unwrap();
    std::fs::write(dir.join("d/f"), "x").unwrap();
    let far = std::time::UNIX_EPOCH + std::time::Duration::from_secs(2_300_000_000);
    std::fs::File::open(dir.join("d/f"))
        .unwrap()
        .set_modified(far)
        .unwrap();
    std::fs::File::open(dir.join("d"))
        .unwrap()
        .set_modified(far)
        .unwrap();
    // 今の値のままにするだけなので、root でなくても成功する
    let id = std::fs::metadata(dir.join("d/f"))
        .unwrap()
        .gid()
        .to_string();
    assert_eq!(result(run_in(&dir, &["-R", &id, "d"])), ok(""));
}
