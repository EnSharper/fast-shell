//! 各コマンドの統合テスト (`crates/<command>/tests/`) で共有する補助関数。
//!
//! dev-dependency としてだけ使う。製品のコードからは使わない。

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

/// fast-shell の版。各コマンドはワークスペースの版を継承しているので、
/// `--version` の出力に含まれる版と一致する。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// 標準出力を UTF-8 の文字列として取り出す (UTF-8 でなければ panic する)。
pub fn stdout_of(out: &Output) -> String {
    String::from_utf8(out.stdout.clone()).unwrap()
}

/// 標準エラーを UTF-8 の文字列として取り出す (UTF-8 でなければ panic する)。
pub fn stderr_of(out: &Output) -> String {
    String::from_utf8(out.stderr.clone()).unwrap()
}

/// `dir` を空の状態で作り直して返す (前回の実行の残りは消す)。
///
/// 通常は [`workdir!`] から使う。
pub fn fresh_dir(dir: PathBuf) -> PathBuf {
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// テスト用の空の作業ディレクトリ `$CARGO_TARGET_TMPDIR/<パッケージ名>-<name>` を作り直して返す。
///
/// `CARGO_TARGET_TMPDIR` と `CARGO_PKG_NAME` は呼び出し側 (統合テスト) のものを使う。
/// 後片付けはしない (失敗したテストの中身を調べられるように残す。次回の実行で消える)。
#[macro_export]
macro_rules! workdir {
    ($name:expr) => {
        $crate::fresh_dir(
            ::std::path::Path::new(::core::env!("CARGO_TARGET_TMPDIR")).join(::std::format!(
                "{}-{}",
                ::core::env!("CARGO_PKG_NAME"),
                $name
            )),
        )
    };
}

/// コマンドの実行結果 (標準出力・標準エラーは UTF-8 の文字列にしたもの)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub stdout: String,
    pub stderr: String,
    pub code: Option<i32>,
}

impl Outcome {
    /// `Output` を文字列にする (UTF-8 でなければ panic する)。
    pub fn from_output(out: &Output) -> Self {
        Outcome {
            stdout: stdout_of(out),
            stderr: stderr_of(out),
            code: out.status.code(),
        }
    }
}

/// `cmd` の子プロセスに、標準入出力のほかの記述子を渡さない (記述子の上限を下げるテスト用)。
///
/// macOS には `pipe2` が無く、標準ライブラリはパイプを作ってから `FD_CLOEXEC` を付ける。その間に
/// 別のテストのスレッドが子プロセスを起動すると、パイプがその子に漏れて、使える記述子が減る。
#[cfg(unix)]
pub fn close_inherited_fds(cmd: &mut Command) -> &mut Command {
    use std::os::unix::process::CommandExt;
    // SAFETY: fcntl は async-signal-safe。印を付けるだけで、exec するまでは閉じない。
    unsafe {
        cmd.pre_exec(|| {
            for fd in 3..1024 {
                // 開いていない番号では失敗する (何もしなくてよい)
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
            Ok(())
        })
    }
}

/// `bin args` を空の一時ディレクトリで実行する。
///
/// - 標準入力は `/dev/null` (Windows では NUL)。標準出力は `stdout` (`None` ならパイプ)。
/// - `LC_ALL=C` にし、`POSIXLY_CORRECT` を外す。
/// - 実行後、そのディレクトリにファイルが作られていないことを確かめてから消す。
///   失敗した (panic した) ときは、調べられるよう一時ディレクトリを残す。
pub fn run_isolated(bin: &str, args: &[&str], stdout: Option<fs::File>) -> Outcome {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "fsh-testutil-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let dir = fresh_dir(dir);
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .current_dir(&dir)
        .env("LC_ALL", "C")
        .env_remove("POSIXLY_CORRECT")
        .stdin(Stdio::null());
    if let Some(file) = stdout {
        cmd.stdout(file);
    }
    let out = cmd.output().unwrap();
    let left: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert!(left.is_empty(), "{bin} {args:?} created {left:?}");
    fs::remove_dir(&dir).unwrap();
    Outcome::from_output(&out)
}

/// `LD_PRELOAD` で読み込み、環境変数 `FSH_CLOSE_FAIL` のファイル (書き込み用に開いたもの) の最初の
/// `close` を失敗させるライブラリ。
///
/// NFS などと同じく、記述子は閉じ、エラー (`EIO`) は最初の 1 回だけ返す (複製した記述子を黙って
/// 閉じると、後で元の記述子を閉じて確かめてもエラーが分からない)。`FSH_CLOSE_FAIL` の末尾が `*` なら
/// 前方一致で比べる。
#[cfg(all(
    target_os = "linux",
    target_env = "gnu",
    any(target_arch = "x86", target_arch = "x86_64")
))]
const CLOSE_FAILURE_SHIM: &str = r#"
#define _GNU_SOURCE
#include <dlfcn.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

/* errno.h と sys/syscall.h は、32 ビットではカーネルのヘッダー (asm/) が無い環境があるので使わない */
extern int *__errno_location(void);
#define EIO 5

int close(int fd) {
  static int done;
  char link[64], path[4096];
  const char *want = getenv("FSH_CLOSE_FAIL");
  int hit = 0;
  if (want && !done && (fcntl(fd, F_GETFL) & O_ACCMODE) != O_RDONLY) {
    snprintf(link, sizeof link, "/proc/self/fd/%d", fd);
    ssize_t n = readlink(link, path, sizeof path - 1);
    if (n > 0) {
      size_t len = strlen(want);
      path[n] = 0;
      hit = len && want[len - 1] == '*' ? !strncmp(path, want, len - 1) : !strcmp(path, want);
    }
  }
  int (*real)(int) = (int (*)(int))dlsym(RTLD_NEXT, "close");
  int r = real(fd);
  if (hit) {
    done = 1;
    *__errno_location() = EIO;
    return -1;
  }
  return r;
}
"#;

/// `bin args` を `dir` で実行し、`dir` の `file` を初めて閉じるときに `close` を `EIO` で失敗させる
/// (`write` は成功し、NFS のように `close` で初めて失敗が分かる場合の再現)。
///
/// 標準出力は、`stdout` があれば `dir` に作るその名前のファイル、無ければパイプ。他は
/// [`close_failure_command`] と同じ (`None` ならテストを飛ばす)。
#[must_use]
pub fn run_with_close_failure(
    bin: &str,
    args: &[&str],
    dir: &std::path::Path,
    file: &str,
    stdout: Option<&str>,
) -> Option<Outcome> {
    let mut cmd = close_failure_command(bin, args, dir, file)?;
    if let Some(name) = stdout {
        cmd.stdout(fs::File::create(dir.join(name)).unwrap());
    }
    Some(Outcome::from_output(&cmd.output().unwrap()))
}

/// [`run_with_close_failure`] のコマンドを、起動せずに返す。
///
/// 標準入力は `/dev/null`、`LC_ALL=C`。`file` の末尾が `*` なら前方一致。`LD_PRELOAD` を使うので、`bin` は
/// テストと同じアーキテクチャの実行ファイルにする (i686 のテストで 64 ビットの `sh` を起動すると、
/// 動的リンカーが標準エラーに警告を出す)。
///
/// x86 の glibc の Linux 以外と、C コンパイラ (`cc`) を使えない環境では `None` を返す。後者は標準エラーに
/// 知らせる。CI (環境変数 `CI` がある) では、黙って飛ばされ続けないように panic する。
#[must_use]
pub fn close_failure_command(
    bin: &str,
    args: &[&str],
    dir: &std::path::Path,
    file: &str,
) -> Option<Command> {
    #[cfg(all(
        target_os = "linux",
        target_env = "gnu",
        any(target_arch = "x86", target_arch = "x86_64")
    ))]
    {
        // `dir` の中身を調べるテストの邪魔にならないよう、隣に作る
        let shim_dir = fresh_dir(dir.with_extension("close-shim"));
        let (src, lib) = (shim_dir.join("shim.c"), shim_dir.join("shim.so"));
        fs::write(&src, CLOSE_FAILURE_SHIM).unwrap();
        let word = if cfg!(target_arch = "x86") {
            "-m32"
        } else {
            "-m64"
        };
        let built = Command::new("cc")
            .args([word, "-shared", "-fPIC", "-o"])
            .args([&lib, &src])
            .output();
        let failure = match built {
            Ok(out) if out.status.success() => None,
            Ok(out) => Some(String::from_utf8_lossy(&out.stderr).into_owned()),
            Err(e) => Some(e.to_string()),
        };
        if let Some(why) = failure {
            let msg = format!("close の失敗を注入するライブラリを `cc {word}` で作れない: {why}");
            assert!(std::env::var_os("CI").is_none(), "{msg}");
            #[expect(clippy::disallowed_macros, reason = "テストを飛ばしたことを知らせる")]
            {
                eprintln!("{msg}\nテストを飛ばす");
            }
            return None;
        }
        let mut cmd = Command::new(bin);
        cmd.args(args)
            .current_dir(dir)
            .env("LC_ALL", "C")
            .env_remove("POSIXLY_CORRECT")
            .env("LD_PRELOAD", &lib)
            .env("FSH_CLOSE_FAIL", fs::canonicalize(dir).unwrap().join(file))
            .stdin(Stdio::null());
        Some(cmd)
    }
    #[cfg(not(all(
        target_os = "linux",
        target_env = "gnu",
        any(target_arch = "x86", target_arch = "x86_64")
    )))]
    {
        let _ = (bin, args, dir, file);
        None
    }
}

/// `bin args` を、標準入力を読み書き両用で開いた `dir` のファイル `f` (中身は `input`) にして実行し、それを
/// 閉じるときに失敗させる ([`close_failure_command`]。`None` ならテストを飛ばす)。
#[must_use]
pub fn run_with_stdin_close_failure(
    bin: &str,
    args: &[&str],
    dir: &std::path::Path,
    input: &str,
) -> Option<Outcome> {
    fs::write(dir.join("f"), input).unwrap();
    let mut cmd = close_failure_command(bin, args, dir, "f")?;
    let mut options = fs::File::options();
    cmd.stdin(options.read(true).write(true).open(dir.join("f")).unwrap());
    Some(Outcome::from_output(&cmd.output().unwrap()))
}

/// `bin args` がヘルプを表示して成功することを確かめ、その出力を返す。
///
/// 終了コードが 0・標準エラーが空・標準出力が `usage` で始まることを確かめる
/// (実行のしかたは [`run_isolated`])。
pub fn assert_help(bin: &str, args: &[&str], usage: &str) -> String {
    assert_help_status(bin, args, usage, 0)
}

/// [`assert_help`] と同じだが、終了コードが `code` であることを確かめる (`false --help` など)。
pub fn assert_help_status(bin: &str, args: &[&str], usage: &str, code: i32) -> String {
    let out = run_isolated(bin, args, None);
    assert_eq!(
        (out.stderr.as_str(), out.code),
        ("", Some(code)),
        "{args:?}"
    );
    assert!(out.stdout.starts_with(usage), "{args:?}: {}", out.stdout);
    out.stdout
}

/// `bin args` が版を表示して成功することを確かめる。
///
/// 標準出力が `"<prog> (fast-shell) <版>\n"` と一致し、標準エラーが空で、
/// 終了コードが 0 であることを確かめる (実行のしかたは [`run_isolated`])。
pub fn assert_version(bin: &str, args: &[&str], prog: &str) {
    assert_version_status(bin, args, prog, 0);
}

/// [`assert_version`] と同じだが、終了コードが `code` であることを確かめる (`false --version` など)。
pub fn assert_version_status(bin: &str, args: &[&str], prog: &str, code: i32) {
    assert_eq!(
        run_isolated(bin, args, None),
        Outcome {
            stdout: version_line(prog),
            stderr: String::new(),
            code: Some(code),
        },
        "{args:?}"
    );
}

/// `--version` の出力 (`"<prog> (fast-shell) <版>\n"`)。
pub fn version_line(prog: &str) -> String {
    format!("{prog} (fast-shell) {VERSION}\n")
}

/// 書き込むと ENOSPC で失敗する `/dev/full` を書き込み用に開く。
///
/// `/dev/full` が無いシステム (macOS など) では panic するので、呼び出し側のテストは
/// `#[cfg(target_os = "linux")]` などで限定するか、[`has_dev_full`] で確かめる。
#[cfg(unix)]
pub fn dev_full() -> fs::File {
    fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap()
}

/// `/dev/full` があるか。
#[cfg(unix)]
pub fn has_dev_full() -> bool {
    std::path::Path::new("/dev/full").exists()
}

/// 標準出力を `/dev/full` にして `bin args` を実行し、GNU の close_stdout と同じく
/// `"<prog>: write error: No space left on device\n"` を表示して終了コード 1 で終わることを確かめる
/// (実行のしかたは [`run_isolated`])。
#[cfg(unix)]
pub fn assert_write_error(bin: &str, args: &[&str], prog: &str) {
    assert_write_error_status(bin, args, prog, 1);
}

/// [`assert_write_error`] と同じだが、終了コードが `code` であることを確かめる
/// (`env` の 125、`expr` の 3 など)。
#[cfg(unix)]
pub fn assert_write_error_status(bin: &str, args: &[&str], prog: &str, code: i32) {
    let out = run_isolated(bin, args, Some(dev_full()));
    assert_eq!(
        (out.stderr, out.code),
        (
            format!("{prog}: write error: No space left on device\n"),
            Some(code)
        ),
        "{args:?}"
    );
}

/// 新しいパイプ 2 本が既定の容量 (64 KiB) で、どちらも `size` バイトまで広げられるか試す。
///
/// 容量を調べるテストは、偽なら飛ばす。次の環境では広げられない。
///
/// - 利用者ごとの上限 (`/proc/sys/fs/pipe-user-pages-soft`・`pipe-user-pages-hard`) までの残りが少ない
/// - `/proc/sys/fs/pipe-max-size` が小さい
/// - ページの大きさが違う
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn pipes_can_grow(size: usize) -> bool {
    let pipes = [new_pipe(), new_pipe()];
    pipes.iter().all(|(r, _)| pipe_capacity(r) == 64 << 10)
        && pipes.iter().all(|(r, _)| {
            use std::os::fd::AsRawFd;
            // SAFETY: 有効な記述子に対する、ポインタを伴わない fcntl。
            let n = unsafe { libc::fcntl(r.as_raw_fd(), libc::F_SETPIPE_SZ, size as libc::c_int) };
            usize::try_from(n) == Ok(size)
        })
}

/// パイプを作り、(読み取り側, 書き込み側) を返す。
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn new_pipe() -> (fs::File, fs::File) {
    use std::os::fd::FromRawFd;
    let mut fds = [0; 2];
    // SAFETY: `fds` は 2 要素の配列。成功したら 2 つの記述子の所有権を得る。
    unsafe {
        assert_eq!(libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC), 0);
        (fs::File::from_raw_fd(fds[0]), fs::File::from_raw_fd(fds[1]))
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn pipe_capacity(f: &fs::File) -> usize {
    use std::os::fd::AsRawFd;
    // SAFETY: 有効な記述子に対する、ポインタを伴わない fcntl。
    let n = unsafe { libc::fcntl(f.as_raw_fd(), libc::F_GETPIPE_SZ) };
    usize::try_from(n).unwrap()
}

/// `cmd` を、既定の容量のパイプ 2 本 (標準入力と標準出力) でつないで動かす。
///
/// `input` を標準入力に流し、終わった後の (入力のパイプの容量, 出力のパイプの容量, 出力) を返す。
/// 作ったパイプが 64 KiB でないか、256 KiB まで広げられない環境 ([`pipes_can_grow`]) では、調べずに
/// `None` を返す。
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn pipe_capacities(mut cmd: Command, input: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    use std::io::{Read, Write};

    let ((in_r, mut in_w), (mut out_r, out_w)) = (new_pipe(), new_pipe());
    let default = [&in_r, &out_r].map(pipe_capacity) == [64 << 10; 2];
    if !default || !pipes_can_grow(256 << 10) {
        return None;
    }
    let mut child = cmd
        .stdin(in_r.try_clone().unwrap())
        .stdout(out_w)
        .spawn()
        .unwrap();
    // 書き込み側を持つ Command を捨てる (残ると出力が終端にならない)
    drop(cmd);
    let mut output = Vec::new();
    std::thread::scope(|s| {
        s.spawn(move || in_w.write_all(input).unwrap());
        out_r.read_to_end(&mut output).unwrap();
    });
    assert!(child.wait().unwrap().success());
    Some((pipe_capacity(&in_r), pipe_capacity(&out_r), output))
}

/// 端末・ソケット・パイプの標準入力から標準出力のパイプへ、次の入力を待つ間も書き込み済みの
/// データが読み手に届くことを確かめる。`cmd` は、読めた分をすぐに標準出力へ書くコマンド。
///
/// パイプへの `splice` は、次の入力を待つ間もパイプをロックしたままにするので、入力の種類に
/// よってはデータが届かなくなる。
#[cfg(target_os = "linux")]
pub fn assert_data_arrives_while_waiting(cmd: impl Fn() -> Command) {
    use std::io::{Read, Write};
    use std::os::fd::OwnedFd;
    use std::time::Duration;

    let (master, slave) = open_pty();
    let (socket, peer) = std::os::unix::net::UnixStream::pair().expect("socketpair");
    let (pipe_rd, pipe_wr) = new_pipe();
    let inputs = [
        ("terminal", OwnedFd::from(slave), master),
        ("socket", socket.into(), OwnedFd::from(peer).into()),
        ("pipe", pipe_rd.into(), pipe_wr),
    ];
    for (name, input, mut peer) in inputs {
        let mut child = cmd()
            .stdin(input)
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn");
        let mut stdout = child.stdout.take().expect("piped");
        let (tx, rx) = std::sync::mpsc::channel();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        // 届かない場合は read も戻らないので、別のスレッドで読んで時間を区切る
        let reader = std::thread::spawn(move || {
            while wait.recv().is_ok() {
                let mut buf = [0; 4];
                let got = stdout.read_exact(&mut buf).ok().map(|()| buf);
                if tx.send(got).is_err() {
                    return;
                }
            }
        });
        let mut results = Vec::new();
        for line in [b"one\n", b"two\n"] {
            peer.write_all(line).expect("write input");
            // コマンドが次の入力を待ち始めてから読む (早すぎても誤って失敗することは無い)
            std::thread::sleep(Duration::from_millis(50));
            go.send(()).expect("reader");
            let got = rx.recv_timeout(Duration::from_secs(10));
            let ok = got == Ok(Some(*line));
            results.push(got);
            if !ok {
                break;
            }
        }
        // 止めればロックが外れ、読み手も戻る
        let _ = child.kill();
        child.wait().expect("wait");
        drop((go, rx));
        reader.join().expect("reader");
        assert_eq!(
            results,
            [Ok(Some(*b"one\n")), Ok(Some(*b"two\n"))],
            "{name}"
        );
    }
}

/// パイプの相手が止まっている間、眠って CPU 時間を使わないことを確かめる。
///
/// 出力のパイプの読み手が止まった場合は、`endless` (標準入力は `/dev/zero`) で確かめる。`copy` があれば、
/// 入力のパイプの書き手が止まった場合も確かめる (標準入力を標準出力へ写すコマンド)。
#[cfg(target_os = "linux")]
pub fn assert_sleeps_while_peer_stalls(mut endless: Command, copy: Option<Command>) {
    use std::io::{Read, Write};
    use std::time::Duration;
    /// 眠らずに短く待つ処理が始まるのに十分な量。
    const LEN: usize = 8 << 20;

    fn read(child: &mut std::process::Child) {
        let mut buf = vec![0; LEN];
        let stdout = child.stdout.as_mut().expect("piped");
        stdout.read_exact(&mut buf).expect("read output");
    }
    fn check(mut child: std::process::Child, name: &str) {
        // (状態、ユーザーとシステムの CPU 時間の合計)。名前に空白は無いので単純に分ける
        let stat = |pid: u32| {
            let text = fs::read_to_string(format!("/proc/{pid}/stat")).expect("stat");
            let fields: Vec<&str> = text.split(' ').collect();
            let time = |i: usize| fields[i].parse::<u64>().expect("time");
            (fields[2].to_owned(), time(13) + time(14))
        };
        std::thread::sleep(Duration::from_millis(100));
        let before = stat(child.id());
        std::thread::sleep(Duration::from_millis(500));
        let after = stat(child.id());
        child.kill().expect("kill");
        child.wait().expect("wait");
        // 眠らずに待ち続ければ 50 目盛り (1 目盛りは 10 ms) ほど進む
        assert!(after.1 - before.1 <= 2, "{name}: {before:?} {after:?}");
        assert_eq!(after.0, "S", "{name}");
    }

    let zero = fs::File::open("/dev/zero").expect("open");
    let mut child = endless
        .stdin(zero)
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn");
    read(&mut child);
    check(child, "reader");

    if let Some(mut copy) = copy {
        let mut child = copy
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn");
        let mut stdin = child.stdin.take().expect("piped");
        let writer = std::thread::spawn(move || {
            stdin.write_all(&vec![0; LEN]).expect("write input");
            stdin
        });
        read(&mut child);
        // 書き込む側は開いたままにする
        let _stdin = writer.join().expect("writer");
        check(child, "writer");
    }
}

/// 位置を調べられる、名前の無い一時ファイル。
#[cfg(target_os = "linux")]
fn unnamed_file(data: &[u8]) -> fs::File {
    use std::io::{Seek, Write};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "fsh-testutil-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = fs::File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .expect("create");
    fs::remove_file(&path).expect("remove");
    file.write_all(data).expect("write");
    file.rewind().expect("seek");
    file
}

/// 8 バイトごとに違う `len` バイトのデータ (欠け・重複・入れ替わりを見分けられる)。
pub fn numbered(len: usize) -> Vec<u8> {
    (0..len as u64 / 8).flat_map(u64::to_be_bytes).collect()
}

/// 複数の読み手が分けて読んだ `parts` を合わせると、[`numbered`] の `len` バイトのデータがちょうど
/// 1 度ずつ含まれることを確かめる (どの読み手がどの部分を読んだかは問わない)。
pub fn assert_numbered_once(parts: &[&[u8]], len: usize) {
    let mut words: Vec<&[u8]> = parts.iter().flat_map(|part| part.chunks(8)).collect();
    words.sort_unstable();
    assert_eq!(parts.iter().map(|part| part.len()).sum::<usize>(), len);
    assert!(words.concat() == numbered(len));
}

/// `f` が 100 ミリ秒の間変わらなくなるまで待ち、その値を返す。最初の値 `initial` のままなら待ち続ける。
#[cfg(target_os = "linux")]
pub fn wait_until_stable(initial: u64, mut f: impl FnMut() -> u64) -> u64 {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut last = initial;
    loop {
        std::thread::sleep(std::time::Duration::from_millis(100));
        let now = f();
        if now == last && now != initial {
            return now;
        }
        assert!(std::time::Instant::now() < deadline, "still {now}");
        last = now;
    }
}

/// 標準出力の通常ファイルの位置を他の書き手と共有していても (`(a | cmd; b) > log 2>&1` など)、
/// 書いたデータが失われないことを確かめる。
///
/// `cmd` は、標準入力を標準出力にそのままコピーし、読めた分をすぐに書くコマンド。入力のパイプを待つ間に
/// 書かれたデータを、`splice` は古い位置に書いて消してしまう。
#[cfg(target_os = "linux")]
pub fn assert_shared_output_keeps_data(cmd: impl Fn() -> Command) {
    use std::io::{Seek, Write};
    use std::os::unix::fs::FileExt;

    let mut log = unnamed_file(b"");
    let mut child = cmd()
        .stdin(Stdio::piped())
        .stdout(log.try_clone().expect("dup"))
        .spawn()
        .expect("spawn");
    let mut stdin = child.stdin.take().expect("piped");
    stdin.write_all(b"one\n").expect("write input");
    let len = || log.metadata().expect("fstat").len();
    // コマンドが書いて、次の入力を待ち始めるまで待つ (早すぎても誤って失敗することは無い)
    assert_eq!(wait_until_stable(0, len), 4);
    log.write_all(b"OTHER\n").expect("write log");
    stdin.write_all(b"two\n").expect("write input");
    drop(stdin);
    assert!(child.wait().expect("wait").success());
    let mut got = [0; 32];
    let n = log.read_at(&mut got, 0).expect("read log");
    assert_eq!(String::from_utf8_lossy(&got[..n]), "one\nOTHER\ntwo\n");
    assert_eq!(log.stream_position().expect("lseek"), 14);
}

/// 標準出力の通常ファイルに、`cmd` が標準入力の通常ファイルをコピーする間に他の書き手が書いても、
/// どちらのデータも失われないことを確かめる。
///
/// `copy_file_range` は、始めに読んだ位置から書き続けるので、その間に書かれたデータを消してしまう
/// (GNU の `cat` も同じなので、`cat` では確かめない)。
#[cfg(target_os = "linux")]
pub fn assert_concurrent_writers_keep_data(cmd: impl Fn() -> Command) {
    use std::io::Write;

    let data = vec![b'a'; 8 << 20];
    let mut log = unnamed_file(b"");
    let mut child = cmd()
        .stdin(unnamed_file(&data))
        .stdout(log.try_clone().expect("dup"))
        .spawn()
        .expect("spawn");
    let mut written = 0;
    loop {
        let done = child.try_wait().expect("wait");
        log.write_all(b"b").expect("write log");
        written += 1;
        if let Some(status) = done {
            assert!(status.success());
            break;
        }
    }
    assert_eq!(
        log.metadata().expect("fstat").len(),
        data.len() as u64 + written
    );
}

/// 標準入力の通常ファイルの位置を他の読み手と共有していても (`{ cmd1 & cmd2; } < file` など)、
/// どのデータもちょうど 1 度だけ読まれることを確かめる。
///
/// `cmd` は標準入力を標準出力にそのままコピーするコマンド。`splice` は、出力のパイプの空きを待つ前の
/// 位置から読むので、待つ間に他の読み手が読んだデータを重ねて読んでしまう。
///
/// `cmd` が出力のパイプの空きを待つ間に、他の読み手が残りをすべて読み、`on_blocked` を呼んでから、
/// `cmd` の出力を読む。
#[cfg(target_os = "linux")]
pub fn assert_shared_input_is_read_once_with(
    cmd: impl Fn() -> Command,
    on_blocked: impl Fn(&std::process::Child),
) {
    use std::io::{Read, Seek};

    let data = numbered(4 << 20);
    let (mut input, mut child, other) = blocked_with_shared_input(cmd, &data);
    on_blocked(&child);
    let mut got = Vec::new();
    let mut stdout = child.stdout.take().expect("piped");
    stdout.read_to_end(&mut got).expect("read output");
    assert!(child.wait().expect("wait").success());
    assert_numbered_once(&[&got, &other], data.len());
    assert_eq!(input.stream_position().expect("lseek"), data.len() as u64);
}

/// `cmd` を、通常ファイルの標準入力と、読まないパイプの標準出力で動かし、パイプがいっぱいになって
/// 止まってから、入力の残りを同じ位置で読む。入力・子プロセス・読んだデータを返す。
#[cfg(target_os = "linux")]
fn blocked_with_shared_input(
    cmd: impl Fn() -> Command,
    data: &[u8],
) -> (fs::File, std::process::Child, Vec<u8>) {
    use std::io::{Read, Seek};

    let mut input = unnamed_file(data);
    let child = cmd()
        .stdin(input.try_clone().expect("dup"))
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn");
    wait_until_stable(0, || input.stream_position().expect("lseek"));
    let mut other = Vec::new();
    input.read_to_end(&mut other).expect("read input");
    assert!(!other.is_empty());
    (input, child, other)
}

/// [`assert_shared_input_is_read_once_with`] に加え、出力のパイプの読み手がいなくなって終了する場合に、
/// 他の読み手が進めた位置を戻さないことを確かめる。
#[cfg(target_os = "linux")]
pub fn assert_shared_input_is_read_once(cmd: impl Fn() -> Command) {
    use std::io::Seek;

    assert_shared_input_is_read_once_with(&cmd, |_| {});
    let data = numbered(4 << 20);
    let (mut input, mut child, _) = blocked_with_shared_input(&cmd, &data);
    drop(child.stdout.take());
    child.wait().expect("wait");
    assert_eq!(input.stream_position().expect("lseek"), data.len() as u64);
}

/// 1 つのメッセージで送れない大きさの出力を、メッセージ単位のソケット (`SOCK_SEQPACKET`) へ、GNU の
/// 書き込みの単位 `unit` に分けて送ることを確かめる。
///
/// `send_buffer` はソケットの送信バッファの大きさ (およそこの 2 倍が 1 つのメッセージの上限になる)。
#[cfg(target_os = "linux")]
pub fn assert_long_messages(cmd: &mut Command, send_buffer: i32, data: &[u8], unit: usize) {
    use std::io::Read;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    let mut fds = [0; 2];
    // SAFETY: 2 つの記述子を書き込める配列を渡す。
    let r = unsafe {
        libc::socketpair(
            libc::AF_UNIX,
            libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC,
            0,
            fds.as_mut_ptr(),
        )
    };
    assert_eq!(r, 0, "socketpair");
    // SAFETY: socketpair が返した、他に所有者のいない記述子。
    let [stdout, peer] = fds.map(|fd| unsafe { OwnedFd::from_raw_fd(fd) });
    // SAFETY: 有効な記述子と、`c_int` の値とその大きさを渡す。
    let r = unsafe {
        libc::setsockopt(
            stdout.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_SNDBUF,
            (&raw const send_buffer).cast(),
            size_of::<i32>() as libc::socklen_t,
        )
    };
    assert_eq!(r, 0, "SO_SNDBUF");

    let child = cmd
        .env("LC_ALL", "C")
        .stdout(stdout)
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    // 送る側の記述子を閉じる (閉じないと、下の読み込みが終わらない)
    cmd.stdout(Stdio::null());
    let mut peer = fs::File::from(peer);
    let mut buf = vec![0; 1 << 20];
    let (mut got, mut sizes) = (Vec::new(), Vec::new());
    loop {
        let n = peer.read(&mut buf).expect("read");
        if n == 0 {
            break;
        }
        got.extend_from_slice(&buf[..n]);
        sizes.push(n);
    }
    let out = child.wait_with_output().expect("wait");
    assert_eq!(
        (stderr_of(&out), out.status.code()),
        (String::new(), Some(0))
    );
    assert_eq!(got.len(), data.len());
    assert!(got == data);
    assert!(sizes.contains(&unit), "{sizes:?}");
}

/// ソケットからパイプへのコピーが、read/write で読んだ場合 (GNU) と同じ結果になることを確かめる。
///
/// 入力の終わりでない 0 バイトや、1 度しか返らないエラーがあるため、`splice` では取り違えやすい。
/// `cmd` は、標準入力をすべて標準出力へコピーするコマンド。`expected` は、読み込みのエラーの文面から、
/// 標準エラー出力と終了コードを返す。
#[cfg(target_os = "linux")]
pub fn assert_socket_inputs(cmd: impl Fn() -> Command, expected: impl Fn(&str) -> (String, i32)) {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::time::Duration;

    let tcp_pair = || {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let peer = TcpStream::connect(listener.local_addr().expect("address")).expect("connect");
        (listener.accept().expect("accept").0, peer)
    };
    // (標準入力, コピーされるはずのデータ, 読み込みのエラー) を確かめる。`before_read` は、出力を読み始める
    // 前に、コマンドが動いている間に行う処理
    let check = |name: &str,
                 input: OwnedFd,
                 before_read: &mut dyn FnMut(),
                 data: &[u8],
                 error: Option<&str>| {
        let mut child = cmd()
            .env("LC_ALL", "C")
            .stdin(input)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn");
        before_read();
        let mut stdout = child.stdout.take().expect("piped");
        let (tx, rx) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            let mut got = Vec::new();
            let _ = stdout.read_to_end(&mut got);
            let _ = tx.send(got);
        });
        let got = rx.recv_timeout(Duration::from_secs(20));
        if got.is_err() {
            let _ = child.kill();
        }
        let out = child.wait_with_output().expect("wait");
        reader.join().expect("reader");
        let got = got.unwrap_or_else(|_| panic!("{name}: does not finish"));
        assert_eq!(got.len(), data.len(), "{name}");
        assert!(got == data, "{name}");
        assert_eq!(
            (stderr_of(&out), out.status.code()),
            error.map_or((String::new(), Some(0)), |e| {
                let (message, code) = expected(e);
                (message, Some(code))
            }),
            "{name}"
        );
    };
    let mut nothing = || {};

    // TCP の緊急データの位置では、splice が 0 を返す
    let (input, mut peer) = tcp_pair();
    let rest = b"after\n".repeat(1000);
    peer.write_all(b"before\n").expect("write");
    // SAFETY: 有効な記述子と、長さの合ったデータを渡す。
    let n = unsafe { libc::send(peer.as_raw_fd(), b"U".as_ptr().cast(), 1, libc::MSG_OOB) };
    assert_eq!(n, 1);
    peer.write_all(&rest).expect("write");
    drop(peer);
    let data = [b"before\n", &rest[..]].concat();
    check("urgent data", input.into(), &mut nothing, &data, None);

    // 受信の時間切れ
    let (input, mut peer) = UnixStream::pair().expect("socketpair");
    input
        .set_read_timeout(Some(Duration::from_millis(200)))
        .expect("SO_RCVTIMEO");
    peer.write_all(b"data\n").expect("write");
    let error = Some("Resource temporarily unavailable");
    check("timeout", input.into(), &mut nothing, b"data\n", error);
    drop(peer);

    // 接続を待っているソケット
    let input = TcpListener::bind("127.0.0.1:0").expect("bind");
    let error = Some("Transport endpoint is not connected");
    check("listening TCP", input.into(), &mut nothing, b"", error);
    let path = std::env::temp_dir().join(format!("fsh-listen-{}", std::process::id()));
    let _ = fs::remove_file(&path);
    let input = UnixListener::bind(&path).expect("bind");
    fs::remove_file(&path).expect("remove");
    let error = Some("Invalid argument");
    check("listening Unix", input.into(), &mut nothing, b"", error);

    // 接続の切断。読まれていないデータを残して閉じると、FIN ではなく RST が送られる
    for nonblocking in [false, true] {
        let (mut input, peer) = tcp_pair();
        input.write_all(b"unread").expect("write");
        peer.peek(&mut [0]).expect("peek");
        input.set_nonblocking(nonblocking).expect("O_NONBLOCK");
        drop(peer);
        let error = Some("Connection reset by peer");
        check("reset", input.into(), &mut nothing, b"", error);
    }

    // 受け取ったデータがある場合の切断。データを読む前に切断するとデータも失われるので、読まれるまで待つ
    let (mut input, mut peer) = tcp_pair();
    peer.write_all(b"data\n").expect("write");
    let command_input = input.try_clone().expect("dup");
    let mut peer = Some(peer);
    let mut reset = || {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let mut unread: libc::c_int = 0;
            // SAFETY: 有効な記述子と、結果を書き込める変数を渡す。
            let r = unsafe { libc::ioctl(input.as_raw_fd(), libc::FIONREAD, &mut unread) };
            assert_eq!(r, 0, "FIONREAD");
            if unread == 0 || std::time::Instant::now() > deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        input.write_all(b"unread").expect("write");
        let peer = peer.take().expect("called once");
        peer.peek(&mut [0]).expect("peek");
        drop(peer);
    };
    let error = Some("Connection reset by peer");
    check(
        "reset after data",
        command_input.into(),
        &mut reset,
        b"data\n",
        error,
    );

    // 読み手が遅く、パイプの空きが小さいときに受け取るメッセージ
    let mut fds = [0; 2];
    // SAFETY: 長さ 2 の配列を渡す。
    let r = unsafe {
        let kind = libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC;
        libc::socketpair(libc::AF_UNIX, kind, 0, fds.as_mut_ptr())
    };
    assert_eq!(r, 0);
    // SAFETY: socketpair が返した有効な記述子で、他に所有者はいない。
    let (input, mut peer) =
        unsafe { (OwnedFd::from_raw_fd(fds[0]), fs::File::from_raw_fd(fds[1])) };
    let messages: Vec<Vec<u8>> = (b'a'..=b'z').map(|c| vec![c; 10_000]).collect();
    let data = messages.concat();
    let writer = std::thread::spawn(move || {
        for message in messages {
            if peer.write_all(&message).is_err() {
                return;
            }
        }
    });
    let mut wait = || std::thread::sleep(Duration::from_millis(100));
    check("messages", input, &mut wait, &data, None);
    writer.join().expect("writer");
}

/// 擬似端末を作り (マスター, スレーブ) を返す。
#[cfg(target_os = "linux")]
pub fn open_pty() -> (fs::File, fs::File) {
    use std::os::fd::FromRawFd;
    let (mut master, mut slave) = (-1, -1);
    // SAFETY: 記述子を書き込む先は有効で、名前・属性・大きさは NULL (指定しない) でよい。
    let r = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    assert_eq!(r, 0, "openpty");
    // 並行するテストの子プロセスに渡らないようにする
    for fd in [master, slave] {
        // SAFETY: openpty が返した有効な記述子に対する fcntl。
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    // SAFETY: openpty が返した有効な記述子で、他に所有者はいない。
    unsafe { (fs::File::from_raw_fd(master), fs::File::from_raw_fd(slave)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_dir_recreates() {
        let dir = std::env::temp_dir().join(format!("fsh-testutil-self-{}", std::process::id()));
        let dir = fresh_dir(dir);
        fs::write(dir.join("f"), "x").unwrap();
        let dir = fresh_dir(dir);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn version_line_format() {
        assert_eq!(version_line("cat"), format!("cat (fast-shell) {VERSION}\n"));
    }
}
