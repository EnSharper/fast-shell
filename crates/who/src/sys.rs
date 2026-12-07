//! プラットフォームに依存する処理 (プロセスの有無・起動時刻・端末の状態・名前の解決・
//! ユーザーのデータベース・地方時)。
//!
//! Windows には utmp が無く記録が 0 件になるため、記録に関わる処理は「分からない」を返す。

/// ユーザーのデータベースの 1 件 (`struct passwd` の使う部分)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Passwd {
    pub name: Vec<u8>,
    pub gecos: Vec<u8>,
    pub dir: Vec<u8>,
    pub shell: Vec<u8>,
}

/// 地方時の年月日と時分。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTime {
    pub year: i64,
    /// 0〜11
    pub mon: i32,
    pub mday: i32,
    pub hour: i32,
    pub min: i32,
    pub sec: i32,
}

/// 端末の状態 (`stat` の結果のうち使う部分)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TtyStat {
    /// グループに書き込み権限があるか (`S_IWGRP`。`mesg y` の状態)。
    pub group_writable: bool,
    /// 最終アクセス時刻 (秒)。
    pub atime: i64,
}

/// 現在時刻 (UNIX 時刻の秒。GNU の `time`)。
pub fn now() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_secs()).unwrap_or(i64::MAX),
        Err(e) => -i64::try_from(e.duration().as_secs()).unwrap_or(i64::MAX),
    }
}

/// 端末の行 `line` (`ut_line`) の状態。相対名なら `/dev/` からの名前として調べる
/// (GNU の `fstatat (open ("/dev"), line, ...)`)。
#[cfg(unix)]
pub fn tty_stat(line: &[u8]) -> Option<TtyStat> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    // 空の名前は `fstatat` が ENOENT にする (`/dev` 自身を調べない)
    if line.is_empty() {
        return None;
    }
    let path;
    let name: &[u8] = if line[0] == b'/' {
        line
    } else {
        path = [b"/dev/", line].concat();
        &path
    };
    let meta = std::fs::metadata(OsStr::from_bytes(name)).ok()?;
    Some(TtyStat {
        group_writable: meta.mode() & 0o020 != 0,
        atime: meta.atime(),
    })
}

/// 端末の行 `line` の状態 (Windows では分からない)。
#[cfg(not(unix))]
pub fn tty_stat(_line: &[u8]) -> Option<TtyStat> {
    None
}

/// プロセス `pid` が存在しないか (`kill (pid, 0)` が ESRCH で失敗するか)。
#[cfg(unix)]
pub fn process_is_gone(pid: i32) -> bool {
    // SAFETY: シグナル 0 は存在と権限の確認だけで、何も送らない。
    let r = unsafe { libc::kill(pid, 0) };
    r < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

/// プロセス `pid` が存在しないか (Windows では確かめない)。
#[cfg(not(unix))]
pub fn process_is_gone(_pid: i32) -> bool {
    false
}

/// 起動時にだけ更新されるファイルの更新時刻 (gnulib の `get_linux_boot_time_fallback`)。
#[cfg(target_os = "linux")]
pub fn boot_time_from_files() -> Option<i64> {
    use std::os::unix::fs::MetadataExt;
    [
        "/var/lib/systemd/random-seed",
        "/var/lib/urandom/random-seed",
        "/var/lib/random-seed",
        // ログインでも更新されるので最後に見る
        "/var/run/utmp",
    ]
    .iter()
    .find_map(|f| std::fs::metadata(f).ok().map(|m| m.mtime()))
}

/// 現在時刻から起動してからの時間を引いた起動時刻 (gnulib の
/// `get_linux_boot_time_final_fallback`)。
#[cfg(target_os = "linux")]
pub fn boot_time_from_uptime() -> Option<i64> {
    let get = |clock| {
        // SAFETY: timespec は整数だけの構造体で、0 埋めは有効な値。
        let mut ts: libc::timespec = unsafe { std::mem::zeroed() };
        // SAFETY: ts は有効な書き込み先。
        (unsafe { libc::clock_gettime(clock, &mut ts) } == 0).then_some(ts)
    };
    let up = get(libc::CLOCK_BOOTTIME)?;
    let now = get(libc::CLOCK_REALTIME)?;
    #[allow(
        clippy::useless_conversion,
        reason = "time_t・c_long の幅はターゲットで異なる"
    )]
    let (mut sec, nsec, up_sec, up_nsec) = (
        i64::from(now.tv_sec),
        i64::from(now.tv_nsec),
        i64::from(up.tv_sec),
        i64::from(up.tv_nsec),
    );
    if nsec < up_nsec {
        sec -= 1;
    }
    Some(sec - up_sec)
}

/// カーネルの起動時刻 (gnulib の `get_bsd_boot_time_final_fallback`。`kern.boottime`)。
#[cfg(target_vendor = "apple")]
pub fn boot_time_from_sysctl() -> Option<i64> {
    let mut mib = [libc::CTL_KERN, libc::KERN_BOOTTIME];
    // SAFETY: timeval は整数だけの構造体で、0 埋めは有効な値。
    let mut tv: libc::timeval = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::timeval>();
    // SAFETY: mib・tv・len は有効な領域を指し、len は tv の大きさ。
    let r = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            2,
            std::ptr::from_mut(&mut tv).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    (r >= 0).then_some(tv.tv_sec)
}

/// ホスト名の正式な名前 (gnulib の `canon_host`。`getaddrinfo` の `AI_CANONNAME`)。
/// 解決できなければ `None`。
#[cfg(unix)]
pub fn canon_host(host: &[u8]) -> Option<Vec<u8>> {
    use std::ffi::{CStr, CString};

    let c = CString::new(host).ok()?;
    // SAFETY: addrinfo は整数とポインタだけの構造体で、0 埋めは有効な値 (GNU の static な hints)。
    let mut hints: libc::addrinfo = unsafe { std::mem::zeroed() };
    hints.ai_flags = libc::AI_CANONNAME;
    let mut res: *mut libc::addrinfo = std::ptr::null_mut();
    // SAFETY: c は NUL で終わり、hints・res は有効な領域を指す。
    let status = unsafe { libc::getaddrinfo(c.as_ptr(), std::ptr::null(), &hints, &mut res) };
    if status != 0 {
        return None;
    }
    // SAFETY: 成功したので res は有効なリストの先頭を指す。ai_canonname は NULL か
    // NUL で終わる文字列。読んだ後に 1 回だけ解放する。
    unsafe {
        let name = (*res).ai_canonname;
        let out = if name.is_null() {
            host.to_vec()
        } else {
            CStr::from_ptr(name).to_bytes().to_vec()
        };
        libc::freeaddrinfo(res);
        Some(out)
    }
}

/// ホスト名の正式な名前 (Windows では解決しない)。
#[cfg(not(unix))]
pub fn canon_host(_host: &[u8]) -> Option<Vec<u8>> {
    None
}

/// 名前でユーザーを引く (`getpwnam`)。
#[cfg(unix)]
pub fn getpwnam(name: &[u8]) -> Option<Passwd> {
    use std::ffi::{CStr, CString};

    let c = CString::new(name).ok()?;
    let mut buf = vec![0u8; 1024];
    loop {
        // SAFETY: passwd は C の構造体で、すべて 0 のビット列は有効な値 (ポインタは NULL)。
        let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: c は NUL で終わり、pwd・result は有効な書き込み先で、buf は buf.len() バイトの
        // 書き込み可能な領域。
        let rc = unsafe {
            libc::getpwnam_r(
                c.as_ptr(),
                &mut pwd,
                buf.as_mut_ptr().cast(),
                buf.len(),
                &mut result,
            )
        };
        if rc == libc::ERANGE && buf.len() < (1 << 24) {
            let n = buf.len() * 2;
            buf.resize(n, 0);
            continue;
        }
        if result.is_null() {
            return None;
        }
        let s = |p: *const libc::c_char| {
            if p.is_null() {
                Vec::new()
            } else {
                // SAFETY: 成功したので NULL でないポインタは buf の中の NUL で終わる文字列を指す。
                unsafe { CStr::from_ptr(p) }.to_bytes().to_vec()
            }
        };
        return Some(Passwd {
            name: s(pwd.pw_name),
            gecos: s(pwd.pw_gecos),
            dir: s(pwd.pw_dir),
            shell: s(pwd.pw_shell),
        });
    }
}

/// 名前でユーザーを引く (Windows にはユーザーのデータベースが無い)。
#[cfg(not(unix))]
pub fn getpwnam(_name: &[u8]) -> Option<Passwd> {
    None
}

/// 標準入力の端末のファイル名 (`ttyname (STDIN_FILENO)`)。
#[cfg(unix)]
pub fn stdin_ttyname() -> Option<Vec<u8>> {
    let mut buf = vec![0u8; 4096];
    // SAFETY: buf は buf.len() バイトの書き込み可能な領域。
    let rc = unsafe { libc::ttyname_r(0, buf.as_mut_ptr().cast(), buf.len()) };
    if rc != 0 {
        return None;
    }
    let n = buf.iter().position(|&b| b == 0)?;
    buf.truncate(n);
    Some(buf)
}

/// 標準入力の端末のファイル名 (Windows では分からない)。
#[cfg(not(unix))]
pub fn stdin_ttyname() -> Option<Vec<u8>> {
    None
}

/// ロケールを環境変数から設定し (GNU の `setlocale (LC_ALL, "")`)、`LC_TIME` が C・POSIX
/// 以外か (gnulib の `hard_locale (LC_TIME)`) を返す。
#[cfg(unix)]
pub fn hard_time_locale() -> bool {
    use std::ffi::CStr;

    // SAFETY: 引数は NUL で終わる文字列か NULL。他のスレッドがロケールを使っていない起動時に呼ぶ。
    // 戻り値は次の setlocale までの間だけ読む。
    unsafe {
        libc::setlocale(libc::LC_ALL, c"".as_ptr());
        let p = libc::setlocale(libc::LC_TIME, std::ptr::null());
        if p.is_null() {
            return false;
        }
        let name = CStr::from_ptr(p).to_bytes();
        name != b"C" && name != b"POSIX"
    }
}

/// `LC_TIME` が C・POSIX 以外か。Windows では `LC_ALL` → `LC_TIME` → `LANG` の順に最初に
/// 設定されている値を見る。
#[cfg(not(unix))]
pub fn hard_time_locale() -> bool {
    for name in ["LC_ALL", "LC_TIME", "LANG"] {
        if let Some(value) = std::env::var_os(name) {
            if !value.is_empty() {
                return value != "C" && value != "POSIX";
            }
        }
    }
    false
}

/// 地方時を初期化する (`TZ` を読み込む)。最初の変換の前に 1 回呼ぶ。
pub fn tzset() {
    #[cfg(unix)]
    {
        extern "C" {
            fn tzset();
        }
        // SAFETY: 引数を取らず、他のスレッドが時刻の関数を呼んでいない起動時に呼ぶ。
        unsafe { tzset() };
    }
}

/// UNIX 時刻 `t` を地方時に分解する (`localtime`)。変換できなければ `None`。
#[cfg(unix)]
pub fn localtime(t: i64) -> Option<LocalTime> {
    let tt = libc::time_t::try_from(t).ok()?;
    // SAFETY: `libc::tm` は整数とポインタだけの構造体で、0 埋めは有効な値。
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: `tt` と `tm` は有効な領域を指し、`localtime_r` はスレッド安全。
    if unsafe { libc::localtime_r(&tt, &mut tm) }.is_null() {
        return None;
    }
    Some(LocalTime {
        year: i64::from(tm.tm_year) + 1900,
        mon: tm.tm_mon,
        mday: tm.tm_mday,
        hour: tm.tm_hour,
        min: tm.tm_min,
        sec: tm.tm_sec,
    })
}

/// UNIX 時刻 `t` を地方時に分解する (Windows では記録が無いため使わない)。
#[cfg(not(unix))]
pub fn localtime(_t: i64) -> Option<LocalTime> {
    None
}

/// ロケールを環境変数から設定し (GNU の `setlocale (LC_ALL, "")`)、直後の `errno` を返す。
///
/// GNU の uptime は起動時刻が分からないとき、その時点の `errno` を添えて表示する。読み込みで
/// エラーが起きなければ、`setlocale` が (ロケールのファイルを探して) 残した値がそのまま表示される
/// ため、それを再現するのに使う。
#[cfg(unix)]
pub fn setlocale_errno() -> i32 {
    fsh_common::errno::set_errno(0);
    // SAFETY: 引数は NUL で終わる文字列。他のスレッドがロケールを使っていない起動時に呼ぶ。
    unsafe { libc::setlocale(libc::LC_ALL, c"".as_ptr()) };
    fsh_common::errno::errno()
}

/// ロケールを設定した直後の `errno` (Windows では設定しないので 0)。
#[cfg(not(unix))]
pub fn setlocale_errno() -> i32 {
    0
}

/// `LC_NUMERIC` の小数点 (`localeconv ()->decimal_point`。`printf` の `%f` が使う)。
#[cfg(unix)]
pub fn decimal_point() -> Vec<u8> {
    use std::ffi::CStr;

    // SAFETY: localeconv は静的な領域を指すポインタを返す。次の setlocale・localeconv までの間に
    // すぐ複製する。
    unsafe {
        let lc = libc::localeconv();
        if lc.is_null() || (*lc).decimal_point.is_null() {
            return b".".to_vec();
        }
        let p = CStr::from_ptr((*lc).decimal_point).to_bytes();
        // glibc の printf と同じく、空なら `.`
        if p.is_empty() {
            b".".to_vec()
        } else {
            p.to_vec()
        }
    }
}

/// `LC_NUMERIC` の小数点 (Windows では常に `.`)。
#[cfg(not(unix))]
pub fn decimal_point() -> Vec<u8> {
    b".".to_vec()
}

/// 1・5・15 分のロードアベレージ (`getloadavg`)。得られなければ `None` (`-1`)。
#[cfg(unix)]
pub fn loadavg() -> Option<Vec<f64>> {
    let mut avg = [0f64; 3];
    // SAFETY: avg は 3 要素の書き込み可能な配列。
    let n = unsafe { libc::getloadavg(avg.as_mut_ptr(), 3) };
    let n = usize::try_from(n).ok()?;
    Some(avg[..n.min(3)].to_vec())
}

/// ロードアベレージ (Windows には無い。GNU の native Windows 版の `getloadavg` も `-1`)。
#[cfg(not(unix))]
pub fn loadavg() -> Option<Vec<f64>> {
    None
}

/// 現在時刻 `now` を地方時に分解する。Windows では `GetLocalTime` の結果を使う。
#[cfg(unix)]
pub fn local_now(now: i64) -> Option<LocalTime> {
    localtime(now)
}

/// 現在時刻を地方時に分解する (Windows の `GetLocalTime`)。
#[cfg(windows)]
pub fn local_now(_now: i64) -> Option<LocalTime> {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;

    // SAFETY: GetLocalTime は引数の構造体に書くだけで、失敗しない。
    let st = unsafe {
        let mut st = std::mem::zeroed();
        GetLocalTime(&mut st);
        st
    };
    Some(LocalTime {
        year: i64::from(st.wYear),
        mon: i32::from(st.wMonth) - 1,
        mday: i32::from(st.wDay),
        hour: i32::from(st.wHour),
        min: i32::from(st.wMinute),
        sec: i32::from(st.wSecond),
    })
}

/// 起動してからの時間から求めた起動時刻 (Windows の `GetTickCount64`)。
#[cfg(windows)]
pub fn boot_time_from_tick_count(now: i64) -> Option<i64> {
    use windows_sys::Win32::System::SystemInformation::GetTickCount64;

    // SAFETY: 引数を取らず、失敗しない。
    let ms = unsafe { GetTickCount64() };
    now.checked_sub(i64::try_from(ms / 1000).ok()?)
}
