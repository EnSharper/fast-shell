//! 分解した時刻 (`struct tm`) と、タイムゾーンを指定した変換 (gnulib の `time_rz.c`)。
//!
//! gnulib の `timezone_t` は TZ 環境変数の値 (または未設定) を表す。地方時への変換
//! (`localtime_rz`) と逆変換 (`mktime_z`) は、gnulib と同じく TZ 環境変数を一時的に書き換えて
//! `tzset` してから libc の `localtime_r`・`mktime` を呼び、元に戻す。値が同じなら書き換えない。
//!
//! 環境変数を書き換えるため、同時に複数のスレッドから使ってはならない ([`super`] を参照)。
//! TZ の値の写しはプロセス全体で 1 つ持つ (別のスレッドから順に使うのはよい)。

use std::cell::RefCell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::sys;

/// 分解した時刻。各フィールドは C の `struct tm` と同じ意味・型 (`int`) で持つ。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tm {
    pub sec: i32,
    pub min: i32,
    pub hour: i32,
    pub mday: i32,
    /// 月 (0〜11)。
    pub mon: i32,
    /// 年 - 1900。
    pub year: i32,
    /// 曜日 (日曜が 0)。
    pub wday: i32,
    /// 年の通算日 (0〜365)。
    pub yday: i32,
    pub isdst: i32,
    /// UTC からの差 (秒。東が正)。
    pub gmtoff: i64,
    /// タイムゾーンの略称 (`tm_zone`)。
    pub zone: Vec<u8>,
}

/// gnulib の `timezone_t`。`None` は TZ 環境変数が未設定の状態 (システムの既定)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tz {
    name: Option<Vec<u8>>,
}

impl Tz {
    /// `tzalloc (name)`。`name` は C の文字列と同じく最初の NUL までを使う。
    pub fn new(name: Option<&[u8]>) -> Tz {
        Tz {
            name: name.map(|n| until_nul(n).to_vec()),
        }
    }

    /// TZ の値 (`tzalloc` に渡した文字列)。
    pub fn name(&self) -> Option<&[u8]> {
        self.name.as_deref()
    }
}

/// 今の TZ 環境変数の値 (このプログラムだけが書き換えるため、最初に一度だけ読む)。`None` はまだ
/// 読んでいない。どのスレッドから使っても同じ値を見るよう、プロセス全体で 1 つ持つ。
static ENV_TZ: Mutex<Option<Option<Vec<u8>>>> = Mutex::new(None);

/// [`ENV_TZ`] を書き換えた回数。スレッドごとの写し ([`LOCAL_TZ`]) が古くなったかを調べる。
static ENV_TZ_GEN: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// このスレッドが最後に読んだ [`ENV_TZ`] の写し (その時の [`ENV_TZ_GEN`], 値)。地方時の変換の
    /// たびに Mutex を取らずに済むよう、書き換えられていなければこれを使う。
    static LOCAL_TZ: RefCell<Option<(usize, Option<Vec<u8>>)>> = const { RefCell::new(None) };
}

/// [`ENV_TZ`] を取る (まだ読んでいなければ TZ 環境変数から読む)。
fn lock_env_tz() -> MutexGuard<'static, Option<Option<Vec<u8>>>> {
    let mut cell = ENV_TZ.lock().unwrap_or_else(PoisonError::into_inner);
    if cell.is_none() {
        *cell = Some(std::env::var_os("TZ").map(|v| crate::osstr::to_bytes(&v).into_owned()));
    }
    cell
}

/// TZ 環境変数の今の値を `f` に渡す。
fn with_env_tz<T>(f: impl FnOnce(Option<&[u8]>) -> T) -> T {
    let gen = ENV_TZ_GEN.load(Ordering::Acquire);
    LOCAL_TZ.with(|local| {
        let mut local = local.borrow_mut();
        if !matches!(&*local, Some((g, _)) if *g == gen) {
            let cell = lock_env_tz();
            let value = cell.clone().flatten();
            *local = Some((ENV_TZ_GEN.load(Ordering::Acquire), value));
        }
        f(local.as_ref().and_then(|(_, v)| v.as_deref()))
    })
}

/// C の文字列と同じく最初の NUL までにする (環境変数の値は NUL を含められない)。
fn until_nul(s: &[u8]) -> &[u8] {
    match s.iter().position(|&b| b == 0) {
        Some(n) => &s[..n],
        None => s,
    }
}

/// TZ 環境変数の今の値。
pub fn getenv_tz() -> Option<Vec<u8>> {
    with_env_tz(|v| v.map(<[u8]>::to_vec))
}

/// TZ 環境変数を `value` (`None` は削除。最初の NUL までを使う) にして `tzset` する。
pub fn setenv_tz(value: Option<&[u8]>) {
    let value = value.map(until_nul);
    let mut cell = lock_env_tz();
    sys::set_tz_env(value);
    *cell = Some(value.map(<[u8]>::to_vec));
    ENV_TZ_GEN.fetch_add(1, Ordering::Release);
    sys::tzset();
}

/// `tz` を有効にして `f` を呼び、元の TZ に戻す (gnulib の `set_tz`・`revert_tz`)。
fn with_tz<T>(tz: &Tz, f: impl FnOnce() -> T) -> T {
    let old = with_env_tz(|cur| (cur != tz.name()).then(|| cur.map(<[u8]>::to_vec)));
    let Some(old) = old else {
        return f();
    };
    setenv_tz(tz.name());
    let r = f();
    setenv_tz(old.as_deref());
    r
}

/// 覚えておく `localtime_rz` の結果 (タイムゾーン, 時刻, 結果)。
type CacheEntry = (Option<Vec<u8>>, i64, Option<Tm>);

thread_local! {
    /// 最近の `localtime_rz` の結果 (タイムゾーン, 時刻, 結果)。`-f` では行ごとに今の時刻と
    /// その先の四半期を同じように変換するため、覚えておいて使い回す (同じ TZ と時刻なら
    /// 結果は同じ)。
    static LOCAL_CACHE: RefCell<Vec<CacheEntry>> =
        const { RefCell::new(Vec::new()) };
}

/// 覚えておく `localtime_rz` の結果の数。
const LOCAL_CACHE_SIZE: usize = 8;

/// gnulib の `localtime_rz`。`tz` が `None` なら UTC (`gmtime_r`)。
pub fn localtime_rz(tz: Option<&Tz>, t: i64) -> Option<Tm> {
    let Some(tz) = tz else {
        return sys::gmtime(t);
    };
    let hit = LOCAL_CACHE.with(|c| {
        c.borrow()
            .iter()
            .find(|(name, time, _)| *time == t && *name == tz.name)
            .map(|(_, _, tm)| tm.clone())
    });
    if let Some(tm) = hit {
        return tm;
    }
    let tm = with_tz(tz, || sys::localtime(t));
    LOCAL_CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() >= LOCAL_CACHE_SIZE {
            c.remove(0);
        }
        c.push((tz.name.clone(), t, tm.clone()));
    });
    tm
}

/// gnulib の `mktime_z`。成功すれば `tm` を正規化した値に置き換えて時刻を返す。
/// 失敗すれば `tm` を変えずに -1 を返す (呼び出し側は `tm.wday` を -1 にしておき、
/// 負のままなら失敗とみなす。GNU と同じ)。
pub fn mktime_z(tz: Option<&Tz>, tm: &mut Tm) -> i64 {
    let r = match tz {
        None => sys::timegm(tm),
        Some(tz) => with_tz(tz, || sys::mktime(tm)),
    };
    match r {
        Some((t, out)) => {
            *tm = out;
            t
        }
        None => -1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 別のスレッドで TZ を変えた後も、古い写しを使わない。
    #[test]
    fn env_tz_across_threads() {
        let orig = getenv_tz();
        let tz = Tz::new(Some(b"UTC0"));
        assert_eq!(getenv_tz(), orig);
        std::thread::spawn(|| setenv_tz(Some(b"XXX-5:45")))
            .join()
            .unwrap();
        assert_eq!(getenv_tz().as_deref(), Some(&b"XXX-5:45"[..]));
        // 今の TZ と違うので、UTC0 に切り替えて変換し、XXX-5:45 に戻す
        assert_eq!(localtime_rz(Some(&tz), 0).map(|t| t.gmtoff), Some(0));
        assert_eq!(getenv_tz().as_deref(), Some(&b"XXX-5:45"[..]));
        setenv_tz(orig.as_deref());
        assert_eq!(getenv_tz(), orig);
    }

    #[test]
    fn tz_name_until_nul() {
        assert_eq!(Tz::new(Some(b"UTC0\0junk")).name(), Some(&b"UTC0"[..]));
        assert_eq!(Tz::new(None).name(), None);
    }
}
