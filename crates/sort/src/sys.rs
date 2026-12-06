//! メモリの量・資源の上限・プロセッサの数・ロケールなど、OS に問い合わせる処理。

/// 物理メモリの総量 (バイト。gnulib の `physmem_total`)。
pub fn physmem_total() -> f64 {
    #[cfg(unix)]
    {
        // SAFETY: sysconf は引数の値を読むだけで、どの値でも安全に呼べる。
        let (pages, size) = unsafe {
            (
                libc::sysconf(libc::_SC_PHYS_PAGES),
                libc::sysconf(libc::_SC_PAGESIZE),
            )
        };
        if pages > 0 && size > 0 {
            return pages as f64 * size as f64;
        }
    }
    #[cfg(windows)]
    {
        if let Some((total, _)) = windows_memory() {
            return total;
        }
    }
    // 分からなければ 64 MiB とみなす (gnulib と同じ)
    64.0 * 1024.0 * 1024.0
}

/// 使える物理メモリの量 (バイト。gnulib の `physmem_available`)。
pub fn physmem_available() -> f64 {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: sysconf は引数の値を読むだけで、どの値でも安全に呼べる。
        let (pages, size) = unsafe {
            (
                libc::sysconf(libc::_SC_AVPHYS_PAGES),
                libc::sysconf(libc::_SC_PAGESIZE),
            )
        };
        if pages > 0 && size > 0 {
            return pages as f64 * size as f64;
        }
    }
    #[cfg(windows)]
    {
        if let Some((_, avail)) = windows_memory() {
            return avail;
        }
    }
    physmem_total() / 4.0
}

#[cfg(windows)]
fn windows_memory() -> Option<(f64, f64)> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: MEMORYSTATUSEX は整数だけの構造体で、0 で埋めた値は有効。
    let mut st: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    st.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: st は書き込み可能で、dwLength に正しい大きさを設定している。
    let ok = unsafe { GlobalMemoryStatusEx(&mut st) };
    (ok != 0).then_some((st.ullTotalPhys as f64, st.ullAvailPhys as f64))
}

/// glibc の malloc がスレッドごとにアリーナ (64 MiB 単位のアドレス空間の予約) を作らない
/// ようにする。並べ替えのスレッドはほとんどメモリを確保しないが、アドレス空間の上限
/// (`ulimit -v`) があると、予約だけで上限を超えて確保に失敗するため。
pub fn limit_malloc_arenas() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: mallopt は引数の値を読むだけで、スレッドを作る前の起動直後に一度だけ呼ぶ。
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 1);
    }
}

/// 資源の上限 (`getrlimit`)。取得できなければ `None`。
#[cfg(unix)]
fn rlimit(resource: libc::c_int) -> Option<u64> {
    // SAFETY: rlimit は整数だけの構造体で、0 で埋めた値は有効。
    let mut r: libc::rlimit = unsafe { std::mem::zeroed() };
    // SAFETY: r は書き込み可能な rlimit。resource の型は OS ごとに異なるので変換する。
    #[allow(
        clippy::useless_conversion,
        reason = "getrlimit の資源の型が OS によって異なる"
    )]
    let ok = unsafe { libc::getrlimit(resource as _, &mut r) } == 0;
    #[allow(clippy::useless_conversion, reason = "rlim_t の型が OS によって異なる")]
    ok.then(|| u64::from(r.rlim_cur))
}

/// 同時に開ける記述子の数 (`RLIMIT_NOFILE`。分からなければ `OPEN_MAX` の 20)。
pub fn open_max() -> u64 {
    #[cfg(unix)]
    {
        if let Some(n) = rlimit(libc::RLIMIT_NOFILE as libc::c_int) {
            return n;
        }
    }
    20
}

/// 開いたままにしておく一時ファイルの数の上限。標準入出力・出力先・入力・作成中の
/// 一時ファイル・圧縮プログラムとのパイプの分を記述子の上限から引く。超えた分は名前を
/// 残して閉じる。Windows には記述子の上限が無いので制限しない (閉じたときに削除される
/// ように開くため、名前で開き直せない)。
pub fn max_open_temps() -> usize {
    #[cfg(windows)]
    {
        usize::MAX
    }
    #[cfg(not(windows))]
    {
        usize::try_from(open_max().saturating_sub(10)).unwrap_or(usize::MAX)
    }
}

/// 既定のメモリの上限 (GNU の `default_sort_size`)。
pub fn default_sort_size(min_sort_size: u64) -> u64 {
    let mut size = usize::MAX as f64;
    #[cfg(unix)]
    {
        for res in [
            libc::RLIMIT_DATA as libc::c_int,
            libc::RLIMIT_AS as libc::c_int,
        ] {
            if let Some(v) = rlimit(res) {
                size = size.min(v as f64);
            }
        }
    }
    size /= 2.0;
    #[cfg(unix)]
    {
        if let Some(v) = rlimit(libc::RLIMIT_RSS as libc::c_int) {
            let rss = (v / 16 * 15) as f64;
            size = size.min(rss);
        }
    }
    let avail = physmem_available();
    let total = physmem_total();
    let mem = avail.max(total / 8.0);
    size = size.min(total * 0.75);
    size = size.min(mem);
    // 32 ビットのアドレス空間では、データと行の配列などを合わせて確保できる大きさに抑える
    // (GNU はアドレス空間の半分 (SIZE_MAX / 2) を上限にし、確保に失敗すると小さくして
    // 再試行する。本実装も確保に失敗すると塊を小さくする)
    if usize::BITS < 64 {
        size = size.min(MAX_SORT_SIZE_32BIT);
    }
    (size as u64).max(min_sort_size)
}

/// 32 ビットのターゲットでの既定のメモリの上限。
const MAX_SORT_SIZE_32BIT: f64 = (512u64 << 20) as f64;

/// 既定のスレッド数に使うプロセッサの数 (gnulib の `num_processors (NPROC_CURRENT_OVERRIDABLE)`)。
pub fn num_processors() -> u64 {
    let parse = |name: &str| -> Option<u64> {
        let v = std::env::var(name).ok()?;
        let v = v.trim_start_matches([' ', '\t', '\n']);
        let end = v.find(|c: char| !c.is_ascii_digit()).unwrap_or(v.len());
        v[..end].parse::<u64>().ok().filter(|&n| n > 0)
    };
    let available = std::thread::available_parallelism().map_or(1, |n| n.get() as u64);
    let mut n = parse("OMP_NUM_THREADS").unwrap_or(available);
    if let Some(limit) = parse("OMP_THREAD_LIMIT") {
        n = n.min(limit);
    }
    n
}

/// ロケールを設定し、`LC_COLLATE` のロケール名を返す (`setlocale (LC_ALL, "")` と
/// `setlocale (LC_COLLATE, NULL)`)。設定に失敗すれば `ok` が偽。
pub struct LocaleInfo {
    pub ok: bool,
    pub collate: String,
}

pub fn locale_info() -> LocaleInfo {
    #[cfg(unix)]
    {
        // SAFETY: 引数は NUL 終端の文字列で、スレッドを作る前の起動直後に一度だけ呼ぶ。
        let ok = !unsafe { libc::setlocale(libc::LC_ALL, c"".as_ptr()) }.is_null();
        // SAFETY: NULL を渡すと現在のロケール名を返す。返された文字列は次の呼び出しまで有効。
        let p = unsafe { libc::setlocale(libc::LC_COLLATE, std::ptr::null()) };
        let collate = if p.is_null() {
            String::from("C")
        } else {
            // SAFETY: p は setlocale が返した NUL 終端の文字列。
            unsafe { std::ffi::CStr::from_ptr(p) }
                .to_string_lossy()
                .into_owned()
        };
        // 数値の書式などが変わらないよう、C ロケールに戻す (照合は自前で行う)
        // SAFETY: 引数は NUL 終端の文字列。
        unsafe { libc::setlocale(libc::LC_ALL, c"C".as_ptr()) };
        LocaleInfo { ok, collate }
    }
    #[cfg(not(unix))]
    {
        let mut collate = String::from("C");
        for name in ["LC_ALL", "LC_COLLATE", "LANG"] {
            if let Ok(v) = std::env::var(name) {
                if !v.is_empty() {
                    collate = v;
                    break;
                }
            }
        }
        LocaleInfo { ok: true, collate }
    }
}

/// ファイルの識別子 (GNU の `SAME_INODE` の比較に使う)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileId(u64, u64);

/// 開いているファイルの識別子。取得できなければ `None`。
#[cfg(unix)]
pub fn file_id(file: &std::fs::File) -> Option<FileId> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata().ok()?;
    Some(FileId(meta.dev(), meta.ino()))
}

/// 開いているファイルの識別子 (ボリュームのシリアル番号とファイルインデックス)。
#[cfg(windows)]
pub fn file_id(file: &std::fs::File) -> Option<FileId> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: `file` が有効なハンドルを所有しており、`info` は書き込み可能な構造体。
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
    if ok == 0 {
        return None;
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Some(FileId(u64::from(info.dwVolumeSerialNumber), index))
}

#[cfg(not(any(unix, windows)))]
pub fn file_id(_file: &std::fs::File) -> Option<FileId> {
    None
}

/// 名前で指定したファイルの識別子 (`-` は標準入力)。取得できなければ `None`。
pub fn file_id_of(name: &std::ffi::OsStr) -> Option<FileId> {
    if name == "-" {
        return file_id(&fsh_common::stdin_file().ok()?);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(name).ok()?;
        Some(FileId(meta.dev(), meta.ino()))
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // 属性を読むだけの権限で開く (FILE_READ_ATTRIBUTES)。書き込み中のファイルも開ける
        let f = std::fs::OpenOptions::new()
            .access_mode(0x80)
            .open(name)
            .ok()?;
        file_id(&f)
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}
