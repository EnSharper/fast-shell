//! 分解した時刻 (`struct tm`) と、タイムゾーンを指定した変換 (gnulib の `time_rz.c`)。
//!
//! gnulib の `timezone_t` は TZ 環境変数の値 (または未設定) を表す。地方時への変換
//! (`localtime_rz`) と逆変換 (`mktime_z`) は、gnulib と同じく TZ 環境変数を一時的に書き換えて
//! `tzset` してから libc の `localtime_r`・`mktime` を呼び、元に戻す。値が同じなら書き換えない。
//!
//! 環境変数を書き換えるため、シングルスレッド専用 (状態はスレッドローカルに持つ)。

use std::cell::RefCell;

use crate::sys;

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
    /// `tzalloc (name)`。
    pub fn new(name: Option<&[u8]>) -> Tz {
        Tz {
            name: name.map(<[u8]>::to_vec),
        }
    }

    /// TZ の値 (`tzalloc` に渡した文字列)。
    pub fn name(&self) -> Option<&[u8]> {
        self.name.as_deref()
    }
}

thread_local! {
    /// 今の TZ 環境変数の値 (このプログラムだけが書き換えるため、最初に一度だけ読む)。
    static ENV_TZ: RefCell<Option<Option<Vec<u8>>>> = const { RefCell::new(None) };
}

/// TZ 環境変数の今の値。
pub fn getenv_tz() -> Option<Vec<u8>> {
    ENV_TZ.with(|cell| {
        cell.borrow_mut()
            .get_or_insert_with(|| {
                std::env::var_os("TZ").map(|v| fsh_common::osstr::to_bytes(&v).into_owned())
            })
            .clone()
    })
}

/// TZ 環境変数を `value` (`None` は削除) にして `tzset` する。
pub fn setenv_tz(value: Option<&[u8]>) {
    sys::set_tz_env(value);
    ENV_TZ.with(|cell| *cell.borrow_mut() = Some(value.map(<[u8]>::to_vec)));
    sys::tzset();
}

/// `tz` を有効にして `f` を呼び、元の TZ に戻す (gnulib の `set_tz`・`revert_tz`)。
fn with_tz<T>(tz: &Tz, f: impl FnOnce() -> T) -> T {
    let same = ENV_TZ.with(|cell| {
        let mut cell = cell.borrow_mut();
        let cur = cell.get_or_insert_with(|| {
            std::env::var_os("TZ").map(|v| fsh_common::osstr::to_bytes(&v).into_owned())
        });
        *cur == tz.name
    });
    if same {
        return f();
    }
    let old = getenv_tz();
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
