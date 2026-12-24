//! メモリの量・資源の上限・プロセッサの数・ロケールなど、OS に問い合わせる処理。

use std::ffi::OsString;

use fsh_common::nproc::omp_threads;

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

/// 開いたままにしておく一時ファイルの数の上限。いま空いている記述子の数から、これから開く
/// 入力・作成中の一時ファイル・圧縮プログラムとのパイプの分を引く。超えた分は名前を残して
/// 閉じる。最初の一時ファイルを作る直前に呼ぶ (標準入出力・出力先・読んでいる入力のほか、
/// 親から受け継いだ記述子も空きから除かれる)。Windows には記述子の上限が無いので制限しない
/// (閉じたときに削除されるように開くため、名前で開き直せない)。
pub fn max_open_temps() -> usize {
    #[cfg(windows)]
    {
        usize::MAX
    }
    #[cfg(not(windows))]
    {
        usize::try_from(free_descriptors().saturating_sub(7)).unwrap_or(usize::MAX)
    }
}

/// 空いている記述子の数。番号は小さい順に使われるので、[`SCAN`] より大きい番号は調べずに
/// 空いているとみなす (上限が大きいときに時間をかけない)。
#[cfg(unix)]
fn free_descriptors() -> u64 {
    const SCAN: u64 = 1024;
    let max = open_max();
    let used = (0..max.min(SCAN))
        // SAFETY: F_GETFD は記述子の状態を読むだけで、開いていない番号なら -1 (EBADF) を返す。
        .filter(|&fd| unsafe { libc::fcntl(fd as libc::c_int, libc::F_GETFD) } != -1)
        .count();
    max - used as u64
}

#[cfg(not(any(unix, windows)))]
fn free_descriptors() -> u64 {
    open_max().saturating_sub(3)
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

/// 既定のスレッド数の上限 (GNU の `DEFAULT_MAX_THREADS`)。
const DEFAULT_MAX_THREADS: u64 = 8;

/// `--parallel` を指定しないときのスレッド数。
///
/// 環境変数 (`OMP_NUM_THREADS`・`OMP_THREAD_LIMIT`) の扱いは GNU と同じ。`OMP_NUM_THREADS` の指定が
/// 無ければ、使えるプロセッサの数を使う。GNU の `num_processors` と違い、CPU のアフィニティだけでなく
/// cgroup の CPU 時間の制限も守る (制限より多いスレッドを動かすと、途中で止められて遅くなり得る)。
/// `getenv` は環境変数を読む関数 (テストで差し替えるため)。
pub fn default_threads(getenv: impl Fn(&str) -> Option<OsString>) -> u64 {
    let omp = omp_threads(getenv);
    omp.requested
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get() as u64))
        .min(omp.limit)
        .min(DEFAULT_MAX_THREADS)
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

/// ファイルの識別子 (GNU の `SAME_INODE` の比較に使う) と、開いているファイルの識別子。
pub use fsh_common::fileid::{file_id, FileId};

/// 名前で指定したファイルの識別子 (`-` は標準入力)。取得できなければ `None`。
pub fn file_id_of(name: &std::ffi::OsStr) -> Option<FileId> {
    if name == "-" {
        return fsh_common::stdin_file().ok().and_then(|f| file_id(&f));
    }
    #[cfg(unix)]
    {
        Some(FileId::from_metadata(&std::fs::metadata(name).ok()?))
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

/// 大きな領域に Transparent Huge Pages を使うよう、カーネルに助言する
/// (`madvise (MADV_HUGEPAGE)`。Linux 以外では何もしない)。
///
/// THP の設定が `madvise` (多くのディストリビューションの既定) のときは、助言した領域
/// だけが 2 MiB のページで割り当てられ、行の配列などに初めて触れるときのページフォールトが
/// 減る。既に触れたページは小さいページのまま (khugepaged が後でまとめるまで) なので、
/// 確保した直後 (書き込む前) に呼ぶ。
///
/// 領域はページの境界まで外側に広げて助言する。glibc が `mmap` で確保した場合はその領域の
/// 全体になる (一部だけに助言すると領域の VMA が分かれ、`realloc` が `mremap` で広げられずに
/// 複写するようになるため)。glibc は `mmap` を使う閾値を最大 32 MiB (32 ビットでは 16 MiB)
/// まで引き上げるので、それより小さい確保は brk のヒープ上に置かれることがあり、その場合は
/// 前後の確保と共有するページも含む。いずれも助言はメモリの内容を変えず、触れていない
/// ページを割り当てることもない。2 MiB に揃った部分を含まないほど小さい領域には何もしない。
/// 失敗しても並べ替えの結果は変わらないので無視する。
pub fn advise_huge_pages<T>(v: &Vec<T>) {
    #[cfg(target_os = "linux")]
    {
        /// x86-64 などの PMD の大きさ (THP の大きさ)。
        const HUGE: usize = 2 << 20;
        let bytes = v.capacity().saturating_mul(std::mem::size_of::<T>());
        if bytes < HUGE {
            return;
        }
        let start = v.as_ptr() as usize;
        let Some(end) = start.checked_add(bytes) else {
            return;
        };
        // 2 MiB に揃った部分が無ければ THP は使われない
        if start.next_multiple_of(HUGE) >= end & !(HUGE - 1) {
            return;
        }
        let page = page_size();
        let from = start & !(page - 1);
        let to = end.next_multiple_of(page);
        // SAFETY: madvise (MADV_HUGEPAGE) はメモリの内容を変えず、VMA の属性を変えるだけ。
        // 範囲は Vec が確保した領域を含むページの範囲で、このプロセスに割り当てられている。
        unsafe {
            libc::madvise(from as *mut libc::c_void, to - from, libc::MADV_HUGEPAGE);
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = v;
}

/// ページの大きさ (バイト)。
#[cfg(target_os = "linux")]
fn page_size() -> usize {
    use std::sync::OnceLock;
    static PAGE: OnceLock<usize> = OnceLock::new();
    *PAGE.get_or_init(|| {
        // SAFETY: sysconf は引数の値を読むだけで、どの値でも安全に呼べる。
        let n = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        usize::try_from(n)
            .ok()
            .filter(|n| n.is_power_of_two())
            .unwrap_or(4096)
    })
}

#[cfg(test)]
mod tests {
    use super::{advise_huge_pages, default_threads, DEFAULT_MAX_THREADS};

    #[test]
    fn advise_huge_pages_accepts_any_vec() {
        // 空の Vec (ダングリングポインタ)
        advise_huge_pages(&Vec::<u8>::new());
        advise_huge_pages(&Vec::<u64>::new());
        // 大きさ 0 の型 (容量は usize::MAX)
        let zst: Vec<()> = vec![(); 10];
        advise_huge_pages(&zst);
        // 2 MiB 未満
        let small: Vec<u8> = Vec::with_capacity((2 << 20) - 1);
        advise_huge_pages(&small);
        // 4 MiB (確保しただけのものと、書き込んだもの)
        let mut big: Vec<u8> = Vec::with_capacity(4 << 20);
        advise_huge_pages(&big);
        big.resize(4 << 20, 1);
        advise_huge_pages(&big);
        assert!(big.iter().all(|&b| b == 1));
        let recs: Vec<u64> = vec![7; 1 << 19];
        advise_huge_pages(&recs);
        assert!(recs.iter().all(|&r| r == 7));
    }

    #[test]
    fn default_threads_follow_openmp_variables() {
        let threads = |num: &str, limit: &str| {
            default_threads(|name| match name {
                "OMP_NUM_THREADS" => Some(num.into()),
                "OMP_THREAD_LIMIT" => Some(limit.into()),
                _ => None,
            })
        };
        let default = default_threads(|_| None);
        assert!((1..=DEFAULT_MAX_THREADS).contains(&default));
        // 不正な値と 0 は、指定しないのと同じ
        for invalid in ["", "0", "1x", "1 2", "+1", "-1", ",1"] {
            assert_eq!(threads(invalid, ""), default, "{invalid:?}");
            assert_eq!(threads("5", invalid), 5, "{invalid:?}");
        }
        for (num, limit, expected) in [
            ("4,2", "", 4),
            (" \t3 ", "", 3),
            ("100", "", DEFAULT_MAX_THREADS),
            ("99999999999999999999999", "", DEFAULT_MAX_THREADS),
            ("5", "2", 2),
            ("100", " 7 ,1", 7),
            ("", "1", 1),
        ] {
            assert_eq!(threads(num, limit), expected, "{num:?} {limit:?}");
        }
    }
}
