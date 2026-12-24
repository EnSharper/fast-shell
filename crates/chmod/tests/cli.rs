//! `chmod` バイナリを実際に起動して確認する結合テスト。
//!
//! 期待値は GNU coreutils 9.4 の `chmod` の出力に合わせている。モードを扱うテストは Unix だけで
//! 行う (Windows は読み込み専用の属性による近似)。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_chmod");

const TRY_HELP: &str = "Try 'chmod --help' for more information.\n";

/// テスト用の一時ディレクトリ (テストごとに別の名前)。
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fsh-chmod-{}-{name}", std::process::id()));
    if dir.exists() {
        remove_tree(&dir);
    }
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// 権限を戻してから消す。
fn remove_tree(dir: &Path) {
    #[cfg(unix)]
    {
        let _ = Command::new(BIN).args(["-R", "u+rwx"]).arg(dir).output();
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// umask 022 で実行する。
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
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: umask は async-signal-safe で、子プロセスの中で呼ぶだけ。
        unsafe {
            cmd.pre_exec(|| {
                libc::umask(0o022);
                Ok(())
            });
        }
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

#[cfg(unix)]
fn ok(stdout: &str) -> (String, String, i32) {
    (stdout.to_owned(), String::new(), 0)
}

/// エラー番号 `code` の OS のエラー文 (本体と同じく `fsh_common::io_error_message` で作る)。
/// 2 は Unix の ENOENT、Windows の `ERROR_FILE_NOT_FOUND`。
fn os_error(code: i32) -> String {
    fsh_common::io_error_message(&std::io::Error::from_raw_os_error(code))
}

#[cfg(unix)]
fn mode_of(path: &Path) -> u32 {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(path).unwrap().mode() & 0o7777
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// 内容が空のファイルを `mode` で作る。
#[cfg(unix)]
fn touch(path: &Path, mode: u32) {
    std::fs::write(path, "").unwrap();
    set_mode(path, mode);
}

#[test]
fn usage_errors() {
    let dir = temp_dir("usage");
    let cases: [(&[&str], &str); 13] = [
        (&[], "chmod: missing operand"),
        (&["-v"], "chmod: missing operand"),
        (&["-w"], "chmod: missing operand"),
        (&["644"], "chmod: missing operand after '644'"),
        (&["--", "u+x"], "chmod: missing operand after 'u+x'"),
        (&["--reference=f"], "chmod: missing operand"),
        (
            &["--reference=f", "-w", "x"],
            "chmod: cannot combine mode and --reference options",
        ),
        (&["-y", "f"], "chmod: invalid option -- 'y'"),
        (
            &["--re", "f"],
            "chmod: option '--re' is ambiguous; possibilities: '--recursive' '--reference'",
        ),
        (
            &["--reference"],
            "chmod: option '--reference' requires an argument",
        ),
        (
            &["--verbose=1", "644", "f"],
            "chmod: option '--verbose' doesn't allow an argument",
        ),
        // 前のオプションの文字も含めた引数全体がモードになる
        (&["-Rw", "f"], "chmod: invalid mode: '-Rw'"),
        (&["u+q", "f"], "chmod: invalid mode: 'u+q'"),
    ];
    for (args, msg) in cases {
        assert_eq!(
            result(run_in(&dir, args)),
            (String::new(), format!("{msg}\n{TRY_HELP}"), 1),
            "{args:?}"
        );
    }
    // UTF-8 のロケールでは gnulib の quote の引用符が変わる
    assert_eq!(
        result(run_env(&dir, &["zz", "f"], &[("LC_ALL", "C.UTF-8")])),
        (
            String::new(),
            format!("chmod: invalid mode: \u{2018}zz\u{2019}\n{TRY_HELP}"),
            1
        )
    );
    remove_tree(&dir);
}

#[test]
fn help_and_version() {
    for args in [&["--help"][..], &["--help", "-y"], &["644", "--he"]] {
        fsh_testutil::assert_help(
            BIN,
            args,
            "Usage: chmod [OPTION]... MODE[,MODE]... FILE...\n  \
         or:  chmod [OPTION]... OCTAL-MODE FILE...\n",
        );
    }
    fsh_testutil::assert_version(BIN, &["--vers"], "chmod");
}

#[test]
fn missing_files() {
    let dir = temp_dir("missing");
    assert_eq!(
        result(run_in(&dir, &["-v", "644", "nonexist", ""])),
        (
            "'nonexist' could not be accessed\n'' could not be accessed\n".to_owned(),
            format!(
                "chmod: cannot access 'nonexist': {}\nchmod: cannot access '': {}\n",
                os_error(2),
                // 空の名前は Unix では ENOENT、Windows では ERROR_PATH_NOT_FOUND (3)
                os_error(if cfg!(windows) { 3 } else { 2 })
            ),
            1
        )
    );
    // -f はエラーメッセージだけを消す
    assert_eq!(
        result(run_in(&dir, &["-f", "644", "nonexist"])),
        (String::new(), String::new(), 1)
    );
    assert_eq!(
        result(run_in(&dir, &["--reference=nonexist", "f"])),
        (
            String::new(),
            format!(
                "chmod: failed to get attributes of 'nonexist': {}\n",
                os_error(2)
            ),
            1
        )
    );
    remove_tree(&dir);
}

#[cfg(unix)]
#[test]
fn modes_and_verbose() {
    let dir = temp_dir("modes");
    touch(&dir.join("f"), 0o644);
    touch(&dir.join("g"), 0o600);
    std::fs::create_dir(dir.join("d")).unwrap();
    set_mode(&dir.join("d"), 0o2755);
    assert_eq!(result(run_in(&dir, &["755", "f"])), ok(""));
    assert_eq!(mode_of(&dir.join("f")), 0o755);
    assert_eq!(
        result(run_in(&dir, &["-v", "u=rw,go=", "f", "g"])),
        ok(
            "mode of 'f' changed from 0755 (rwxr-xr-x) to 0600 (rw-------)\n\
            mode of 'g' retained as 0600 (rw-------)\n"
        )
    );
    // -c は変わったものだけ
    assert_eq!(
        result(run_in(&dir, &["-c", "go+r", "f", "g"])),
        ok(
            "mode of 'f' changed from 0600 (rw-------) to 0644 (rw-r--r--)\n\
            mode of 'g' changed from 0600 (rw-------) to 0644 (rw-r--r--)\n"
        )
    );
    assert_eq!(result(run_in(&dir, &["-c", "644", "f", "g"])), ok(""));
    // 特殊なビットと X
    assert_eq!(
        result(run_in(&dir, &["-v", "u+s,g+s,+t", "f"])),
        ok("mode of 'f' changed from 0644 (rw-r--r--) to 7644 (rwSr-Sr-T)\n")
    );
    assert_eq!(
        result(run_in(&dir, &["-v", "a+X", "f", "d"])),
        ok("mode of 'f' retained as 7644 (rwSr-Sr-T)\n\
            mode of 'd' retained as 2755 (rwxr-sr-x)\n")
    );
    // ディレクトリの set-group-ID は 8 進の 4 桁以下では消えない
    assert_eq!(
        result(run_in(&dir, &["-v", "755", "d"])),
        ok("mode of 'd' retained as 2755 (rwxr-sr-x)\n")
    );
    assert_eq!(
        result(run_in(&dir, &["-v", "00755", "d"])),
        ok("mode of 'd' changed from 2755 (rwxr-sr-x) to 0755 (rwxr-xr-x)\n")
    );
    // ugoa を省くと umask (022) が掛かる。u=g のような写しも
    assert_eq!(
        result(run_in(&dir, &["-v", "=rwx,o=u", "g"])),
        ok("mode of 'g' changed from 0644 (rw-r--r--) to 0757 (rwxr-xrwx)\n")
    );
    remove_tree(&dir);
}

#[cfg(unix)]
#[test]
fn mode_options_and_umask_warning() {
    let dir = temp_dir("surprise");
    touch(&dir.join("f"), 0o666);
    touch(&dir.join("-w"), 0o666);
    // `-w` はモード。umask で書き込みのビットが残ると警告して終了コード 1
    assert_eq!(
        result(run_in(&dir, &["-v", "-w", "f"])),
        (
            "mode of 'f' changed from 0666 (rw-rw-rw-) to 0466 (r--rw-rw-)\n".to_owned(),
            "chmod: f: new permissions are r--rw-rw-, not r--r--r--\n".to_owned(),
            1
        )
    );
    assert_eq!(mode_of(&dir.join("f")), 0o466);
    // `--` の後ろならオペランド (モードの警告もしない)
    assert_eq!(result(run_in(&dir, &["--", "-w", "-w"])), ok(""));
    assert_eq!(mode_of(&dir.join("-w")), 0o466);
    // 複数のモードのオプションは `,` でつなぐ (`-r,-x,-w`。`-w` はファイルではない)
    assert_eq!(
        result(run_in(&dir, &["-r", "f", "-x", "-w"])),
        (
            String::new(),
            "chmod: f: new permissions are ----w--w-, not ---------\n".to_owned(),
            1
        )
    );
    assert_eq!(mode_of(&dir.join("f")), 0o022);
    assert_eq!(mode_of(&dir.join("-w")), 0o466);
    remove_tree(&dir);
}

#[cfg(unix)]
#[test]
fn symlinks() {
    let dir = temp_dir("symlinks");
    touch(&dir.join("f"), 0o644);
    std::os::unix::fs::symlink("f", dir.join("l")).unwrap();
    std::os::unix::fs::symlink("nowhere", dir.join("dl")).unwrap();
    std::fs::create_dir(dir.join("d")).unwrap();
    set_mode(&dir.join("d"), 0o755);
    std::os::unix::fs::symlink("../f", dir.join("d/ln")).unwrap();
    // コマンドラインのリンクは辿る
    assert_eq!(
        result(run_in(&dir, &["-v", "600", "l", "dl"])),
        (
            "mode of 'l' changed from 0644 (rw-r--r--) to 0600 (rw-------)\n\
             'dl' could not be accessed\n"
                .to_owned(),
            "chmod: cannot operate on dangling symlink 'dl'\n".to_owned(),
            1
        )
    );
    assert_eq!(mode_of(&dir.join("f")), 0o600);
    // 走査中のリンクは辿らない
    assert_eq!(
        result(run_in(&dir, &["-Rv", "a+r", "d"])),
        ok("mode of 'd' retained as 0755 (rwxr-xr-x)\n\
            neither symbolic link 'd/ln' nor referent has been changed\n")
    );
    assert_eq!(mode_of(&dir.join("f")), 0o600);
    remove_tree(&dir);
}

#[cfg(unix)]
#[test]
fn recursive() {
    let dir = temp_dir("recursive");
    // 各ディレクトリの項目を 1 つにして、readdir の順序によらない期待値にする
    std::fs::create_dir_all(dir.join("a/b/c")).unwrap();
    touch(&dir.join("a/b/c/f"), 0o644);
    for d in ["a", "a/b", "a/b/c"] {
        set_mode(&dir.join(d), 0o755);
    }
    // 末尾の `/` は 1 つにする
    assert_eq!(
        result(run_in(&dir, &["-Rc", "go-rx", "a///"])),
        ok(
            "mode of 'a/' changed from 0755 (rwxr-xr-x) to 0700 (rwx------)\n\
            mode of 'a/b' changed from 0755 (rwxr-xr-x) to 0700 (rwx------)\n\
            mode of 'a/b/c' changed from 0755 (rwxr-xr-x) to 0700 (rwx------)\n\
            mode of 'a/b/c/f' changed from 0644 (rw-r--r--) to 0600 (rw-------)\n"
        )
    );
    // -R が無ければ中へ進まない
    assert_eq!(
        result(run_in(&dir, &["-v", "755", "a"])),
        ok("mode of 'a' changed from 0700 (rwx------) to 0755 (rwxr-xr-x)\n")
    );
    assert_eq!(mode_of(&dir.join("a/b")), 0o700);
    assert_eq!(
        result(run_in(
            &dir,
            &["-R", "--preserve-root", "--no-preserve-root", "a+r", "."]
        )),
        ok("")
    );
    assert_eq!(mode_of(&dir.join("a/b/c/f")), 0o644);
    remove_tree(&dir);
}

/// 深さ `depth` の木を作り、各階層のディレクトリと兄弟のファイルの名前を返す。
///
/// 各階層に兄弟のファイルを置き、`..` で開き直した親でも処理する項目が残るようにする
/// (readdir の順序によらず、どれかは子のディレクトリより後になる)。
#[cfg(unix)]
fn make_deep_tree(root: &Path, depth: usize) -> Vec<PathBuf> {
    let mut all = Vec::new();
    let mut p = root.to_path_buf();
    for _ in 0..depth {
        std::fs::create_dir(&p).unwrap();
        set_mode(&p, 0o755);
        all.push(p.clone());
        for name in ["a", "m", "z", "f0", "f1", "f2"] {
            touch(&p.join(name), 0o644);
            all.push(p.join(name));
        }
        p.push("d");
    }
    all
}

#[cfg(unix)]
#[test]
fn deep_tree() {
    // 開いておくディレクトリの数の上限 (64) を超える深さでも、すべて処理する
    let dir = temp_dir("deep");
    let all = make_deep_tree(&dir.join("t"), 150);
    assert_eq!(result(run_in(&dir, &["-R", "go-r", "t"])), ok(""));
    for p in &all {
        let expected = if p.is_dir() { 0o711 } else { 0o600 };
        assert_eq!(mode_of(p), expected, "{}", p.display());
    }
    remove_tree(&dir);
}

#[cfg(unix)]
#[test]
fn deep_tree_with_few_descriptors() {
    // 記述子の上限が小さくても (GNU の fts と同じく) 深い木を処理できる
    let dir = temp_dir("deep-nofile");
    let all = make_deep_tree(&dir.join("t"), 100);
    for limit in [20, 10] {
        let mut cmd = Command::new(BIN);
        cmd.args(["-R", "go-r", "t"])
            .current_dir(&dir)
            .env("LC_ALL", "C");
        fsh_testutil::close_inherited_fds(&mut cmd);
        {
            use std::os::unix::process::CommandExt;
            // SAFETY: setrlimit は async-signal-safe で、子プロセスの中で呼ぶだけ。
            unsafe {
                cmd.pre_exec(move || {
                    let lim = libc::rlimit {
                        rlim_cur: limit,
                        rlim_max: limit,
                    };
                    if libc::setrlimit(libc::RLIMIT_NOFILE, &lim) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        assert_eq!(result(cmd.output().unwrap()), ok(""), "ulimit -n {limit}");
        for p in &all {
            let expected = if p.is_dir() { 0o711 } else { 0o600 };
            assert_eq!(mode_of(p), expected, "{}", p.display());
        }
        // 次の上限のために戻す
        assert_eq!(result(run_in(&dir, &["-R", "go+r", "t"])), ok(""));
    }
    remove_tree(&dir);
}

/// `--preserve-root` の `/` の判定。
///
/// 判定が効かなかった場合にもシステムのファイルを変えないよう、モードは何も変えない `a+` にし、
/// `/` そのものになることが確実な名前だけを使う (macOS の `/tmp/..` は `/private` なので使わない)。
#[cfg(unix)]
#[test]
fn preserve_root() {
    let dir = temp_dir("root");
    assert_eq!(
        result(run_in(
            &dir,
            &["-R", "--preserve-root", "a+", "/", "//", "///"]
        )),
        (
            String::new(),
            "chmod: it is dangerous to operate recursively on '/'\n\
             chmod: use --no-preserve-root to override this failsafe\n\
             chmod: it is dangerous to operate recursively on '//' (same as '/')\n\
             chmod: use --no-preserve-root to override this failsafe\n\
             chmod: it is dangerous to operate recursively on '/'\n\
             chmod: use --no-preserve-root to override this failsafe\n"
                .to_owned(),
            1
        )
    );
    // 別名の `/`。Linux では `/tmp` が `/` の直下の実在のディレクトリなので `/tmp/..` は `/`
    // (macOS の `/tmp` は `/private/tmp` へのシンボリックリンクで、`/tmp/..` は `/private`)
    #[cfg(target_os = "linux")]
    if std::fs::symlink_metadata("/tmp").is_ok_and(|m| m.is_dir()) {
        assert_eq!(
            result(run_in(&dir, &["-R", "--preserve-root", "a+", "/tmp/.."])),
            (
                String::new(),
                "chmod: it is dangerous to operate recursively on '/tmp/..' (same as '/')\n\
                 chmod: use --no-preserve-root to override this failsafe\n"
                    .to_owned(),
                1
            )
        );
    }
    remove_tree(&dir);
}

#[cfg(unix)]
#[test]
fn reference() {
    let dir = temp_dir("reference");
    touch(&dir.join("r"), 0o4751);
    touch(&dir.join("f"), 0o644);
    std::os::unix::fs::symlink("r", dir.join("l")).unwrap();
    assert_eq!(
        result(run_in(&dir, &["-v", "--reference=l", "f"])),
        ok("mode of 'f' changed from 0644 (rw-r--r--) to 4751 (rwsr-x--x)\n")
    );
    remove_tree(&dir);
}

#[cfg(unix)]
#[test]
fn quoting() {
    let dir = temp_dir("quoting");
    touch(&dir.join("a b"), 0o644);
    touch(&dir.join("new\nline"), 0o666);
    assert_eq!(
        result(run_in(&dir, &["-v", "-w", "a b", "new\nline"])),
        (
            "mode of 'a b' changed from 0644 (rw-r--r--) to 0444 (r--r--r--)\n\
             mode of 'new'$'\\n''line' changed from 0666 (rw-rw-rw-) to 0466 (r--rw-rw-)\n"
                .to_owned(),
            "chmod: 'new'$'\\n''line': new permissions are r--rw-rw-, not r--r--r--\n".to_owned(),
            1
        )
    );
    remove_tree(&dir);
}

#[test]
fn posixly_correct() {
    let dir = temp_dir("posix");
    std::fs::write(dir.join("f"), "").unwrap();
    // 最初のオペランド以降はすべてオペランド (`-v` はファイル名)
    let (out, err, code) = result(run_env(
        &dir,
        &["644", "f", "-v"],
        &[("POSIXLY_CORRECT", "1")],
    ));
    assert_eq!((out.as_str(), code), ("", 1));
    assert!(err.starts_with("chmod: cannot access '-v': "), "{err}");
    remove_tree(&dir);
}

#[cfg(unix)]
#[test]
fn write_errors() {
    let dir = temp_dir("write");
    touch(&dir.join("f"), 0o644);
    if fsh_testutil::has_dev_full() {
        let out = Command::new(BIN)
            .args(["-v", "600", "f"])
            .current_dir(&dir)
            .env("LC_ALL", "C")
            .stdout(fsh_testutil::dev_full())
            .output()
            .unwrap();
        assert_eq!(
            result(out),
            (
                String::new(),
                "chmod: write error: No space left on device\n".to_owned(),
                1
            )
        );
        assert_eq!(mode_of(&dir.join("f")), 0o600);
    }
    remove_tree(&dir);
}

/// 更新時刻が 2038 年より後の項目 (32bit の glibc の `time_t` が 32 ビットの版の `stat` は `EOVERFLOW` に
/// なる)。
#[cfg(unix)]
#[test]
fn mtime_after_2038() {
    let dir = temp_dir("y2038");
    std::fs::create_dir(dir.join("d")).unwrap();
    std::fs::write(dir.join("d/f"), "x").unwrap();
    assert_eq!(result(run_in(&dir, &["-R", "755", "d"])), ok(""));
    let far = std::time::UNIX_EPOCH + std::time::Duration::from_secs(2_300_000_000);
    std::fs::File::open(dir.join("d/f"))
        .unwrap()
        .set_modified(far)
        .unwrap();
    std::fs::File::open(dir.join("d"))
        .unwrap()
        .set_modified(far)
        .unwrap();
    assert_eq!(
        result(run_in(&dir, &["-Rv", "700", "d"])),
        ok(concat!(
            "mode of 'd' changed from 0755 (rwxr-xr-x) to 0700 (rwx------)\n",
            "mode of 'd/f' changed from 0755 (rwxr-xr-x) to 0700 (rwx------)\n"
        ))
    );
}
