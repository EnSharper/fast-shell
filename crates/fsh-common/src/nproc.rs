//! 処理装置の数の取得 (gnulib の `nproc.c` の `num_processors` の移植)。
//!
//! GNU coreutils 9.4 が使う gnulib の版は cgroup の CPU クォータ (`cpu.max`) を読まず、
//! `sched_getaffinity` の CPU 集合も `cpu_set_t` の固定の大きさ (1024 個) で 1 回だけ問い合わせる。
//! ここでも同じ手順にする。

use std::ffi::{c_ulong, OsStr};

/// 数え方 (gnulib の `enum nproc_query`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Query {
    /// 導入されている処理装置の数 (`NPROC_ALL`)。
    All,
    /// 現在のプロセスが使える処理装置の数 (`NPROC_CURRENT`)。
    Current,
    /// [`Query::Current`] に加え、`OMP_NUM_THREADS`・`OMP_THREAD_LIMIT` で上書きできる
    /// (`NPROC_CURRENT_OVERRIDABLE`)。
    CurrentOverridable,
}

/// C の `unsigned long` の最大値 (LP64 の Unix は 64 ビット、Windows と 32 ビットの環境は 32 ビット)。
pub const ULONG_MAX: u64 = if std::mem::size_of::<c_ulong>() == 8 {
    u64::MAX
} else {
    u32::MAX as u64
};

/// gnulib の `num_processors`。結果は 1 以上 (OpenMP の環境変数で上書きした場合を除く)。
///
/// `getenv` は環境変数を読む関数 (テストで差し替えるため)。
pub fn num_processors<F>(query: Query, getenv: F) -> u64
where
    F: Fn(&str) -> Option<std::ffi::OsString>,
{
    if query != Query::CurrentOverridable {
        return num_processors_ignoring_omp(query);
    }
    // OpenMP を使うプログラムと同じく、OpenMP の環境変数に従う
    let omp = omp_threads(getenv);
    omp.requested
        .unwrap_or_else(|| num_processors_ignoring_omp(Query::Current))
        .min(omp.limit)
}

/// OpenMP の環境変数によるスレッドの数の指定。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OmpThreads {
    /// `OMP_NUM_THREADS` の値 (1 以上)。未設定か不正なら `None`。
    pub requested: Option<u64>,
    /// `OMP_THREAD_LIMIT` の値 (1 以上)。未設定か不正なら [`ULONG_MAX`]。
    pub limit: u64,
}

/// OpenMP の環境変数を [`num_processors`] と同じ規則で読む。
///
/// 使うスレッドの数の既定値を [`num_processors`] とは別の方法 (cgroup の制限を守るなど) で決める
/// コマンドが、環境変数による上書きだけを揃えるのに使う。
pub fn omp_threads<F>(getenv: F) -> OmpThreads
where
    F: Fn(&str) -> Option<std::ffi::OsString>,
{
    let positive = |name: &str| Some(parse_omp_threads(getenv(name).as_deref())).filter(|&n| n > 0);
    OmpThreads {
        requested: positive("OMP_NUM_THREADS"),
        limit: positive("OMP_THREAD_LIMIT").unwrap_or(ULONG_MAX),
    }
}

/// gnulib の `parse_omp_threads`: OpenMP の環境変数の値を解釈する。不正な値や未設定なら 0。
///
/// 前後の空白 (C ロケールの `isspace`) を許し、`,` で区切られた入れ子の指定は最初の値を使う。
/// 値は `strtoul` と同じく、`unsigned long` に収まらなければ最大値になる。
pub fn parse_omp_threads(threads: Option<&OsStr>) -> u64 {
    let Some(threads) = threads else {
        return 0;
    };
    let bytes = crate::osstr::to_bytes(threads);
    let mut s: &[u8] = &bytes;
    // gnulib は C の文字列として扱うため、NUL (Windows で起こりうる) で終わりとみなす
    if let Some(nul) = s.iter().position(|&c| c == 0) {
        s = &s[..nul];
    }
    let s = trim_start_space(s);
    if !s.first().is_some_and(u8::is_ascii_digit) {
        return 0;
    }
    let digits = s.iter().take_while(|c| c.is_ascii_digit()).count();
    let value = s[..digits].iter().try_fold(0 as c_ulong, |acc, &d| {
        acc.checked_mul(10)?.checked_add(c_ulong::from(d - b'0'))
    });
    let value = value.map_or(ULONG_MAX, ulong_to_u64);
    match trim_start_space(&s[digits..]).first() {
        None | Some(b',') => value,
        Some(_) => 0,
    }
}

/// C の `unsigned long` を `u64` にする。
#[allow(
    clippy::useless_conversion,
    reason = "c_ulong は環境により u32 か u64 (u64 の環境でだけ lint が出る)"
)]
fn ulong_to_u64(v: c_ulong) -> u64 {
    u64::from(v)
}

/// C ロケールの `isspace` (空白・`\t`・`\n`・`\v`・`\f`・`\r`) を先頭から除く。
fn trim_start_space(s: &[u8]) -> &[u8] {
    let n = s
        .iter()
        .take_while(|&&c| matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r'))
        .count();
    &s[n..]
}

/// gnulib の `num_processors_ignoring_omp`。`query` は [`Query::All`] か [`Query::Current`]。
fn num_processors_ignoring_omp(query: Query) -> u64 {
    // 順に試し、0 (不明) でない最初の値を使う
    if query == Query::All {
        let nprocs = sysconf_nprocessors_conf();
        if nprocs > 0 {
            return nprocs;
        }
    } else {
        let nprocs = via_affinity_mask();
        if nprocs > 0 {
            return nprocs;
        }
        let nprocs = sysconf_nprocessors_onln();
        if nprocs > 0 {
            return nprocs;
        }
    }
    let nprocs = fallback();
    if nprocs > 0 {
        return nprocs;
    }
    1
}

/// gnulib の `num_processors_via_affinity_mask` (Linux): `sched_getaffinity` の CPU 集合の数。
#[cfg(target_os = "linux")]
fn via_affinity_mask() -> u64 {
    // SAFETY: cpu_set_t はビットの配列なので 0 埋めは正しい値
    let mut set: libc::cpu_set_t = unsafe { std::mem::zeroed() };
    // SAFETY: set は大きさ size_of::<cpu_set_t>() の書き込める領域
    let rc =
        unsafe { libc::sched_getaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &mut set) };
    if rc != 0 {
        return 0;
    }
    // SAFETY: cpu_set_t は大きさ size_of::<cpu_set_t>() のビットの配列で、初期化済み
    let bytes = unsafe {
        std::slice::from_raw_parts(
            std::ptr::addr_of!(set).cast::<u8>(),
            std::mem::size_of::<libc::cpu_set_t>(),
        )
    };
    bytes.iter().map(|b| u64::from(b.count_ones())).sum()
}

/// gnulib の `num_processors_via_affinity_mask` (Windows): プロセスのアフィニティマスクの数。
///
/// gnulib と同じく、現在のプロセッサグループの中だけを数える (64 個まで。32 ビットの Windows では 32 個まで)。
#[cfg(windows)]
fn via_affinity_mask() -> u64 {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessAffinityMask};
    let mut process_mask = 0usize;
    let mut system_mask = 0usize;
    // SAFETY: 2 つのポインタは書き込める usize を指す。GetCurrentProcess は擬似ハンドルを返す
    let ok =
        unsafe { GetProcessAffinityMask(GetCurrentProcess(), &mut process_mask, &mut system_mask) };
    if ok == 0 {
        return 0;
    }
    u64::from(process_mask.count_ones())
}

/// アフィニティを問い合わせる手段が無い環境 (macOS 等)。
#[cfg(not(any(target_os = "linux", windows)))]
fn via_affinity_mask() -> u64 {
    0
}

/// `sysconf (_SC_NPROCESSORS_CONF)`。glibc の Linux で 1 か 2 なら、/sys や /proc が
/// 無い可能性があるため、アフィニティの数の方が大きければそれを使う (gnulib と同じ)。
#[cfg(unix)]
fn sysconf_nprocessors_conf() -> u64 {
    // SAFETY: sysconf は引数を読むだけ
    let nprocs = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_CONF) };
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    let nprocs = if nprocs == 1 || nprocs == 2 {
        let current = via_affinity_mask();
        if current > nprocs as u64 {
            current as libc::c_long
        } else {
            nprocs
        }
    } else {
        nprocs
    };
    u64::try_from(nprocs).unwrap_or(0)
}

/// `sysconf (_SC_NPROCESSORS_ONLN)`。
#[cfg(unix)]
fn sysconf_nprocessors_onln() -> u64 {
    // SAFETY: sysconf は引数を読むだけ
    let nprocs = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) };
    u64::try_from(nprocs).unwrap_or(0)
}

/// Windows には `sysconf` が無い。
#[cfg(not(unix))]
fn sysconf_nprocessors_conf() -> u64 {
    0
}

/// Windows には `sysconf` が無い。
#[cfg(not(unix))]
fn sysconf_nprocessors_onln() -> u64 {
    0
}

/// 全体と現在のプロセスを区別しない最後の手段 (macOS 等の `sysctl (hw.ncpu)`)。
#[cfg(target_vendor = "apple")]
fn fallback() -> u64 {
    let mut mib = [libc::CTL_HW, libc::HW_NCPU];
    let mut nprocs: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>();
    // SAFETY: mib は 2 要素の配列、nprocs は len バイトの書き込める領域
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            2,
            std::ptr::addr_of_mut!(nprocs).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc == 0 && len == std::mem::size_of::<libc::c_int>() && nprocs > 0 {
        nprocs as u64
    } else {
        0
    }
}

/// 全体と現在のプロセスを区別しない最後の手段 (Windows の `GetSystemInfo`)。
#[cfg(windows)]
fn fallback() -> u64 {
    use windows_sys::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
    // SAFETY: SYSTEM_INFO は整数とポインタだけの構造体なので 0 埋めは正しい値
    let mut info: SYSTEM_INFO = unsafe { std::mem::zeroed() };
    // SAFETY: info は書き込める SYSTEM_INFO
    unsafe { GetSystemInfo(&mut info) };
    u64::from(info.dwNumberOfProcessors)
}

/// 最後の手段が無い環境 (glibc の Linux など)。
#[cfg(not(any(target_vendor = "apple", windows)))]
fn fallback() -> u64 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn omp(s: &str) -> u64 {
        parse_omp_threads(Some(OsStr::new(s)))
    }

    #[test]
    fn omp_values() {
        assert_eq!(parse_omp_threads(None), 0);
        assert_eq!(omp(""), 0);
        assert_eq!(omp("3"), 3);
        assert_eq!(omp(" \t\n3 \x0b\x0c\r"), 3);
        assert_eq!(omp("3,2,1"), 3);
        assert_eq!(omp("3 ,x"), 3);
        assert_eq!(omp("007"), 7);
        assert_eq!(omp("0"), 0);
        assert_eq!(omp("3x"), 0);
        assert_eq!(omp("3 4"), 0);
        assert_eq!(omp("+3"), 0);
        assert_eq!(omp("-3"), 0);
        assert_eq!(omp(",3"), 0);
        assert_eq!(omp("0x10"), 0);
        assert_eq!(omp("99999999999999999999999"), ULONG_MAX);
        assert_eq!(omp("18446744073709551616"), ULONG_MAX);
    }

    fn env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| {
            vars.iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| OsString::from(v))
        }
    }

    #[test]
    fn omp_override() {
        let current = num_processors(Query::Current, env(&[]));
        assert!(current >= 1);
        assert_eq!(num_processors(Query::CurrentOverridable, env(&[])), current);
        assert_eq!(
            num_processors(
                Query::CurrentOverridable,
                env(&[("OMP_NUM_THREADS", "100")])
            ),
            100
        );
        assert_eq!(
            num_processors(
                Query::CurrentOverridable,
                env(&[("OMP_NUM_THREADS", "100"), ("OMP_THREAD_LIMIT", "7")])
            ),
            7
        );
        assert_eq!(
            num_processors(
                Query::CurrentOverridable,
                env(&[("OMP_NUM_THREADS", "x"), ("OMP_THREAD_LIMIT", "1")])
            ),
            1
        );
        // 上限が 0 や不正なら制限しない
        assert_eq!(
            num_processors(
                Query::CurrentOverridable,
                env(&[("OMP_NUM_THREADS", "100"), ("OMP_THREAD_LIMIT", "0")])
            ),
            100
        );
        // --all は環境変数を見ない
        let all = num_processors(Query::All, env(&[("OMP_NUM_THREADS", "100")]));
        assert_eq!(all, num_processors(Query::All, env(&[])));
        assert!(all >= current);
    }
}
