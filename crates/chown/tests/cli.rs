//! `chown` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `chown` の出力に合わせている。所有者を実際に変えるテストは
//! root で実行したときだけ行い、それ以外は自分の UID・GID への (変化の無い) 変更で確かめる。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_chown");

/// どのファイルの所有者とも一致しない `--from` (システムのパスを対象にするテストで、所有者の変更を
/// 発行させないために付ける)。
#[cfg(unix)]
const NOBODY_FROM: &str = "--from=4294967294";

const TRY_HELP: &str = "Try 'chown --help' for more information.\n";

/// テスト用の一時ディレクトリ (テストごとに別の名前)。
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fsh-chown-{}-{name}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir).unwrap();
    }
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_in(dir: &Path, args: &[&str]) -> Output {
    run_env(dir, args, &[])
}

fn run_env(dir: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .current_dir(dir)
        .env("LC_ALL", "C")
        .env_remove("POSIXLY_CORRECT");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().unwrap()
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

/// エラー番号 `code` の OS のエラー文 (本体と同じく `fsh_common::io_error_message` で作る)。
fn os_error(code: i32) -> String {
    fsh_common::io_error_message(&std::io::Error::from_raw_os_error(code))
}

#[cfg(unix)]
mod ids {
    use std::ffi::CStr;
    use std::path::Path;

    pub fn uid() -> u32 {
        // SAFETY: 引数の無いシステムコール。
        unsafe { libc::geteuid() }
    }

    pub fn gid() -> u32 {
        // SAFETY: 引数の無いシステムコール。
        unsafe { libc::getegid() }
    }

    /// 本体と同じく `getpwuid` の名前 (無ければ 10 進数)。
    pub fn user_name(uid: u32) -> String {
        // SAFETY: テストの中で結果をすぐに写す。
        let pw = unsafe { libc::getpwuid(uid) };
        if pw.is_null() {
            return uid.to_string();
        }
        // SAFETY: pw は NULL でなく、pw_name は NUL で終わる。
        unsafe { CStr::from_ptr((*pw).pw_name) }
            .to_string_lossy()
            .into_owned()
    }

    pub fn group_name(gid: u32) -> String {
        // SAFETY: user_name と同じ。
        let gr = unsafe { libc::getgrgid(gid) };
        if gr.is_null() {
            return gid.to_string();
        }
        // SAFETY: gr は NULL でなく、gr_name は NUL で終わる。
        unsafe { CStr::from_ptr((*gr).gr_name) }
            .to_string_lossy()
            .into_owned()
    }

    /// シンボリックリンクを辿らない (所有者, グループ)。
    pub fn owner(path: &Path) -> (u32, u32) {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::symlink_metadata(path).unwrap();
        (m.uid(), m.gid())
    }
}

#[test]
fn usage_errors() {
    let dir = temp_dir("usage");
    let cases: [(&[&str], &str); 9] = [
        (&[], "chown: missing operand"),
        (&["-v"], "chown: missing operand"),
        (&["root"], "chown: missing operand after 'root'"),
        (&["--", "-v"], "chown: missing operand after '-v'"),
        (&["--reference=f"], "chown: missing operand"),
        (&["-y", "f"], "chown: invalid option -- 'y'"),
        (
            &["--re", "f"],
            "chown: option '--re' is ambiguous; possibilities: '--recursive' '--reference'",
        ),
        (&["--from"], "chown: option '--from' requires an argument"),
        (
            &["--verbose=1", "0", "f"],
            "chown: option '--verbose' doesn't allow an argument",
        ),
    ];
    for (args, msg) in cases {
        assert_eq!(
            result(run_in(&dir, args)),
            (String::new(), format!("{msg}\n{TRY_HELP}"), 1),
            "{args:?}"
        );
    }
    // `Try ...` を付けないエラー
    let fatal: [(&[&str], &str); 9] = [
        (
            &["-R", "--dereference", "0", "f"],
            "chown: -R --dereference requires either -H or -L",
        ),
        (
            &["fsh-no-such-user", "f"],
            "chown: invalid user: 'fsh-no-such-user'",
        ),
        (&["0:", "f"], "chown: invalid spec: '0:'"),
        (&["+0:", "f"], "chown: invalid spec: '+0:'"),
        (&["4294967295", "f"], "chown: invalid user: '4294967295'"),
        (&["--", "-1", "f"], "chown: invalid user: '-1'"),
        (
            &[":fsh-no-such-group", "f"],
            "chown: invalid group: ':fsh-no-such-group'",
        ),
        (&["1.2.3", "f"], "chown: invalid user: '1.2.3'"),
        // --from はオプションを読んだ時点で解釈する (後ろの不正なオプションより先)
        (
            &["--from=fsh-no-such-user", "-y", "f"],
            "chown: invalid user: 'fsh-no-such-user'",
        ),
    ];
    for (args, msg) in fatal {
        assert_eq!(
            result(run_in(&dir, args)),
            (String::new(), format!("{msg}\n"), 1),
            "{args:?}"
        );
    }
    assert_eq!(
        result(run_env(&dir, &["fsh-x", "f"], &[("LC_ALL", "C.UTF-8")])),
        (
            String::new(),
            "chown: invalid user: \u{2018}fsh-x\u{2019}\n".to_owned(),
            1
        )
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn help_and_version() {
    for args in [&["--help"][..], &["--help", "-y"], &["0", "--he"]] {
        let help = fsh_testutil::assert_help(
            BIN,
            args,
            "Usage: chown [OPTION]... [OWNER][:[GROUP]] FILE...\n  \
         or:  chown [OPTION]... --reference=RFILE FILE...\n",
        );
        assert!(
            help.contains("      --from=CURRENT_OWNER:CURRENT_GROUP\n"),
            "{help}"
        );
    }
    fsh_testutil::assert_version(BIN, &["--vers"], "chown");
}

#[test]
fn missing_files() {
    let dir = temp_dir("missing");
    // 所有者もグループも変えない指定 (`:`) の表示
    assert_eq!(
        result(run_in(&dir, &["-v", ":", "nonexist"])),
        (
            "failed to change ownership of 'nonexist'\n".to_owned(),
            format!("chown: cannot access 'nonexist': {}\n", os_error(2)),
            1
        )
    );
    assert_eq!(
        result(run_in(&dir, &["-v", "0", "nonexist"])),
        (
            "failed to change ownership of 'nonexist' to 0\n".to_owned(),
            format!("chown: cannot access 'nonexist': {}\n", os_error(2)),
            1
        )
    );
    // -f はエラーメッセージだけを消す
    assert_eq!(
        result(run_in(&dir, &["-f", "0", "nonexist"])),
        (String::new(), String::new(), 1)
    );
    assert_eq!(
        result(run_in(&dir, &["--reference=nonexist", "f"])),
        (
            String::new(),
            format!(
                "chown: failed to get attributes of 'nonexist': {}\n",
                os_error(2)
            ),
            1
        )
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 変えない指定 (`:`・空) は何もせずに成功する (Windows でも)。
#[test]
fn no_change() {
    let dir = temp_dir("nochange");
    std::fs::write(dir.join("f"), "").unwrap();
    assert_eq!(
        result(run_in(&dir, &["-v", ":", "f"])),
        ok("ownership of 'f' retained\n")
    );
    assert_eq!(result(run_in(&dir, &["-c", "", "f"])), ok(""));
    assert_eq!(result(run_in(&dir, &["-R", ":", "."])), ok(""));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Windows では所有者を変えられない (GNU を MinGW でビルドした場合と同じく失敗する)。
#[cfg(windows)]
#[test]
fn windows_unsupported() {
    let dir = temp_dir("windows");
    std::fs::write(dir.join("f"), "").unwrap();
    assert_eq!(
        result(run_in(&dir, &["-v", "0:0", "f"])),
        (
            "failed to change ownership of 'f' from 0:0 to 0:0\n".to_owned(),
            format!("chown: changing ownership of 'f': {}\n", os_error(120)),
            1
        )
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn own_ids_verbose() {
    let dir = temp_dir("own");
    std::fs::write(dir.join("f"), "").unwrap();
    let (uid, gid) = (ids::uid(), ids::gid());
    // テストのファイルは作ったプロセスの所有 (グループはディレクトリによって異なりうる)
    let (fu, fg) = ids::owner(&dir.join("f"));
    assert_eq!(fu, uid);
    let user = ids::user_name(uid);
    let old_group = ids::group_name(fg);
    // 数字で指定すると、新しい側は数字で表示する
    assert_eq!(
        result(run_in(&dir, &["-v", &uid.to_string(), "f"])),
        ok(&format!("ownership of 'f' retained as {user}\n"))
    );
    let spec = format!("{uid}:{gid}");
    let expected = if fg == gid {
        format!("ownership of 'f' retained as {user}:{old_group}\n")
    } else {
        format!("changed ownership of 'f' from {user}:{old_group} to {spec}\n")
    };
    assert_eq!(result(run_in(&dir, &["-v", &spec, "f"])), ok(&expected));
    assert_eq!(ids::owner(&dir.join("f")), (uid, gid));
    // -c は変えたときだけ
    assert_eq!(result(run_in(&dir, &["-c", &spec, "f"])), ok(""));
    // `.` 区切りは警告して続ける
    assert_eq!(
        result(run_in(&dir, &["-v", &format!("{uid}.{gid}"), "f"])),
        (
            format!(
                "ownership of 'f' retained as {user}:{}\n",
                ids::group_name(gid)
            ),
            format!("chown: warning: '.' should be ':': '{uid}.{gid}'\n"),
            0
        )
    );
    // グループだけを数字で指定すると `group of` の形で表示する (名前なら `ownership of`)
    assert_eq!(
        result(run_in(&dir, &["-v", &format!(":{gid}"), "f"])),
        ok(&format!(
            "group of 'f' retained as {}\n",
            ids::group_name(gid)
        ))
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn symlinks() {
    let dir = temp_dir("symlinks");
    std::fs::write(dir.join("f"), "").unwrap();
    std::os::unix::fs::symlink("f", dir.join("l")).unwrap();
    std::os::unix::fs::symlink("nowhere", dir.join("dl")).unwrap();
    let uid = ids::uid().to_string();
    let user = ids::user_name(ids::uid());
    assert_eq!(
        result(run_in(&dir, &["-v", &uid, "l"])),
        ok(&format!("ownership of 'l' retained as {user}\n"))
    );
    assert_eq!(
        result(run_in(&dir, &["-hv", &uid, "l", "dl"])),
        ok(&format!(
            "ownership of 'l' retained as {user}\nownership of 'dl' retained as {user}\n"
        ))
    );
    // 参照先の無いリンクは辿れない (元の所有者は不明として表示する。README の「GNU との差異」)
    assert_eq!(
        result(run_in(&dir, &["-v", &uid, "dl"])),
        (
            format!("failed to change ownership of 'dl' to {uid}\n"),
            format!("chown: cannot dereference 'dl': {}\n", os_error(2)),
            1
        )
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn recursive_postorder() {
    let dir = temp_dir("recursive");
    std::fs::create_dir_all(dir.join("d/e")).unwrap();
    std::fs::write(dir.join("d/e/f"), "").unwrap();
    let uid = ids::uid().to_string();
    let user = ids::user_name(ids::uid());
    // ディレクトリは中を処理した後に変える (GNU は FTS_DP で変える)
    assert_eq!(
        result(run_in(&dir, &["-Rv", &uid, "d///"])),
        ok(&format!(
            "ownership of 'd/e/f' retained as {user}\n\
             ownership of 'd/e' retained as {user}\n\
             ownership of 'd/' retained as {user}\n"
        ))
    );
    // --from が一致しなければ変えない (成功のまま)
    let other = if ids::uid() == 4242 { "4243" } else { "4242" };
    assert_eq!(
        result(run_in(&dir, &["-Rv", &format!("--from={other}"), "0", "d"])),
        ok(&format!(
            "ownership of 'd/e/f' retained as {user}\n\
             ownership of 'd/e' retained as {user}\n\
             ownership of 'd' retained as {user}\n"
        ))
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn preserve_root() {
    let dir = temp_dir("root");
    // システムのファイルに所有者の変更 (`fchownat`) を発行しないよう、誰も所有しない `--from` を
    // 付ける (`:` だけでも `fchownat (-1, -1)` は ctime を更新し、macOS の `/` では EROFS になる。
    // 万一 --preserve-root が効かなくなっても、`/` 以下には何も発行しない)
    assert_eq!(
        result(run_in(
            &dir,
            &["-R", "--preserve-root", NOBODY_FROM, ":", "/", "//", "///"]
        )),
        (
            String::new(),
            "chown: it is dangerous to operate recursively on '/'\n\
             chown: use --no-preserve-root to override this failsafe\n\
             chown: it is dangerous to operate recursively on '//' (same as '/')\n\
             chown: use --no-preserve-root to override this failsafe\n\
             chown: it is dangerous to operate recursively on '/'\n\
             chown: use --no-preserve-root to override this failsafe\n"
                .to_owned(),
            1
        )
    );
    // -R が無ければ `/` 自体を処理する (--from が一致しないので変えない)
    assert_eq!(
        result(run_in(
            &dir,
            &["-v", "--preserve-root", NOBODY_FROM, ":", "/"]
        )),
        ok("ownership of '/' retained\n")
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn reference() {
    let dir = temp_dir("reference");
    std::fs::write(dir.join("r"), "").unwrap();
    std::fs::write(dir.join("f"), "").unwrap();
    std::os::unix::fs::symlink("r", dir.join("l")).unwrap();
    let (ru, rg) = ids::owner(&dir.join("r"));
    assert_eq!(
        result(run_in(&dir, &["-v", "--reference=l", "f"])),
        ok(&format!(
            "ownership of 'f' retained as {}:{}\n",
            ids::user_name(ru),
            ids::group_name(rg)
        ))
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// root でだけ、実際に所有者を変える。
#[cfg(unix)]
#[test]
fn change_as_root() {
    if ids::uid() != 0 {
        return;
    }
    let dir = temp_dir("asroot");
    std::fs::create_dir(dir.join("d")).unwrap();
    std::fs::write(dir.join("d/f"), "").unwrap();
    std::os::unix::fs::symlink("f", dir.join("d/l")).unwrap();
    let root = ids::user_name(0);
    let root_group = ids::group_name(0);
    for p in ["d", "d/f", "d/l"] {
        std::os::unix::fs::lchown(dir.join(p), Some(0), Some(0)).unwrap();
    }
    assert_eq!(
        result(run_in(&dir, &["-v", "4242:4243", "d/f"])),
        ok(&format!(
            "changed ownership of 'd/f' from {root}:{root_group} to 4242:4243\n"
        ))
    );
    assert_eq!(ids::owner(&dir.join("d/f")), (4242, 4243));
    // -R は既定でシンボリックリンク自体を変える
    assert_eq!(result(run_in(&dir, &["-R", "4244", "d"])), ok(""));
    assert_eq!(ids::owner(&dir.join("d")), (4244, 0));
    assert_eq!(ids::owner(&dir.join("d/l")), (4244, 0));
    assert_eq!(ids::owner(&dir.join("d/f")), (4244, 4243));
    // --preserve-root だけなら、木の中のディレクトリ以外は stat せずに変える (GNU の FTS_NOSTAT)
    assert_eq!(
        result(run_in(&dir, &["-R", "--preserve-root", "4244", "d"])),
        ok("")
    );
    assert_eq!(ids::owner(&dir.join("d/f")), (4244, 4243));
    assert_eq!(
        result(run_in(&dir, &["-R", "--preserve-root", "4246", "d"])),
        ok("")
    );
    assert_eq!(ids::owner(&dir.join("d/l")), (4246, 0));
    assert_eq!(result(run_in(&dir, &["-R", "4244", "d"])), ok(""));
    // --from で一致するものだけ (d/f はグループが違うので変えない)
    assert_eq!(
        result(run_in(&dir, &["-Rc", "--from=:0", "0:0", "d"])),
        ok(&format!(
            "changed ownership of 'd/l' from 4244:{root_group} to 0:0\n\
             changed ownership of 'd' from 4244:{root_group} to 0:0\n"
        ))
    );
    assert_eq!(ids::owner(&dir.join("d/f")), (4244, 4243));
    assert_eq!(ids::owner(&dir.join("d")), (0, 0));
    // 数字の所有者と名前のグループは `:GROUP` の形で表示する (GNU と同じ)
    assert_eq!(
        result(run_in(&dir, &["-v", &format!("4245:{root_group}"), "d/f"])),
        ok(&format!(
            "changed ownership of 'd/f' from 4244:4243 to :{root_group}\n"
        ))
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn posixly_correct() {
    let dir = temp_dir("posix");
    std::fs::write(dir.join("f"), "").unwrap();
    // 最初のオペランド以降はすべてオペランド (`-v` はファイル名)
    let (out, err, code) = result(run_env(
        &dir,
        &[":", "f", "-v"],
        &[("POSIXLY_CORRECT", "1")],
    ));
    assert_eq!((out.as_str(), code), ("", 1));
    assert!(err.starts_with("chown: cannot access '-v': "), "{err}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn write_errors() {
    let dir = temp_dir("write");
    std::fs::write(dir.join("f"), "").unwrap();
    if fsh_testutil::has_dev_full() {
        let out = Command::new(BIN)
            .args(["-v", ":", "f"])
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .stdout(fsh_testutil::dev_full())
            .output()
            .unwrap();
        assert_eq!(
            result(out),
            (
                String::new(),
                "chown: write error: No space left on device\n".to_owned(),
                1
            )
        );
    }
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
        .uid()
        .to_string();
    assert_eq!(result(run_in(&dir, &["-R", &id, "d"])), ok(""));
}
