//! 分解した時刻 (`struct tm`) と、タイムゾーンを指定した変換 (gnulib の `time_rz.c`)。
//!
//! gnulib の `timezone_t` は TZ 環境変数の値 (または未設定) を表す。地方時への変換
//! (`localtime_rz`) と逆変換 (`mktime_z`) は、gnulib と同じく TZ 環境変数を一時的に書き換えて
//! `tzset` してから libc の `localtime_r`・`mktime` を呼び、元に戻す。値が同じなら書き換えない。
//!
//! 環境変数を書き換えるため、同時に複数のスレッドから使ってはならない ([`super`] を参照)。
//! TZ の値の写しはプロセス全体で 1 つ持つ (別のスレッドから順に使うのはよい)。

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::sys;
use crate::bytes::until_nul;

/// タイムゾーンの略称 (`tm_zone`)。`[u8]` として読む。
///
/// `date -f` では行ごとに [`Tm`] を何度も複製するため、ほとんどの略称が収まる
/// [`Zone::INLINE`] バイトまでは確保せずに持つ。
#[derive(Clone)]
pub struct Zone(ZoneRepr);

#[derive(Clone)]
enum ZoneRepr {
    /// 長さと中身 (後ろは 0)。
    Inline(u8, [u8; Zone::INLINE]),
    Heap(Box<[u8]>),
}

impl Zone {
    /// 確保せずに持てる長さ。
    const INLINE: usize = 22;
}

impl From<&[u8]> for Zone {
    fn from(s: &[u8]) -> Zone {
        if s.len() <= Zone::INLINE {
            let mut buf = [0; Zone::INLINE];
            buf[..s.len()].copy_from_slice(s);
            Zone(ZoneRepr::Inline(s.len() as u8, buf))
        } else {
            Zone(ZoneRepr::Heap(s.into()))
        }
    }
}

impl std::ops::Deref for Zone {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match &self.0 {
            ZoneRepr::Inline(len, buf) => &buf[..usize::from(*len)],
            ZoneRepr::Heap(s) => s,
        }
    }
}

impl Default for Zone {
    fn default() -> Zone {
        Zone(ZoneRepr::Inline(0, [0; Zone::INLINE]))
    }
}

impl PartialEq for Zone {
    fn eq(&self, other: &Zone) -> bool {
        **self == **other
    }
}

impl Eq for Zone {}

impl std::fmt::Debug for Zone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "\"{}\"", self.escape_ascii())
    }
}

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
    pub zone: Zone,
}

/// gnulib の `timezone_t`。`None` は TZ 環境変数が未設定の状態 (システムの既定)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tz {
    /// 変換の結果を覚えるとき ([`LocalCache`]) に確保せずに複製できるよう、共有して持つ。
    name: Option<Arc<[u8]>>,
}

impl Tz {
    /// `tzalloc (name)`。`name` は C の文字列と同じく最初の NUL までを使う。
    pub fn new(name: Option<&[u8]>) -> Tz {
        Tz {
            name: name.map(|n| until_nul(n).into()),
        }
    }

    /// TZ の値 (`tzalloc` に渡した文字列)。
    pub fn name(&self) -> Option<&[u8]> {
        self.name.as_deref()
    }

    /// 同じ TZ か (複製したものなら中身を比べずに分かる)。
    fn same(&self, other: &Tz) -> bool {
        match (&self.name, &other.name) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
            (None, None) => true,
            _ => false,
        }
    }
}

/// 今の TZ 環境変数の値 (このプログラムだけが書き換えるため、最初に一度だけ読む)。`None` はまだ
/// 読んでいない。どのスレッドから使っても同じ値を見るよう、プロセス全体で 1 つ持つ。
static ENV_TZ: Mutex<Option<Option<Vec<u8>>>> = Mutex::new(None);

/// [`ENV_TZ`] を書き換えた回数。スレッドごとの写し ([`LOCAL_TZ`]) が古くなったかを調べる。
static ENV_TZ_GEN: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// このスレッドが最後に読んだ [`ENV_TZ`] の写し (その時の [`ENV_TZ_GEN`], 値)。地方時の変換の
    /// たびに Mutex を取らずに済むよう、書き換えられていなければこれを使う。
    static LOCAL_TZ: RefCell<Option<(u64, Option<Vec<u8>>)>> = const { RefCell::new(None) };
}

/// [`ENV_TZ`] を取る (まだ読んでいなければ TZ 環境変数から読む)。
fn lock_env_tz() -> MutexGuard<'static, Option<Option<Vec<u8>>>> {
    let mut cell = ENV_TZ.lock().unwrap_or_else(PoisonError::into_inner);
    if cell.is_none() {
        *cell = Some(crate::environ::getenv("TZ"));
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

/// 覚えておく `localtime_rz` の結果。
struct CacheEntry {
    tz: Tz,
    time: i64,
    tm: Option<Tm>,
    /// 最後に使った順番 ([`LocalCache::clock`])。
    used: u64,
}

/// 最近の `localtime_rz` の結果。`date -f` では行ごとに今の時刻とその先の四半期を同じように変換する
/// ため、覚えておいて使い回す (同じ TZ と時刻なら結果は同じ)。行ごとに異なる時刻の結果が今の時刻の
/// 結果を追い出さないよう、最後に使ってから最も長いものを捨てる。
struct LocalCache {
    entries: Vec<CacheEntry>,
    clock: u64,
}

impl LocalCache {
    /// 覚えておく結果の数。
    const SIZE: usize = 8;

    fn get(&mut self, tz: &Tz, time: i64) -> Option<Option<Tm>> {
        let e = self
            .entries
            .iter_mut()
            .find(|e| e.time == time && e.tz.same(tz))?;
        self.clock += 1;
        e.used = self.clock;
        Some(e.tm.clone())
    }

    fn put(&mut self, tz: &Tz, time: i64, tm: Option<Tm>) {
        self.clock += 1;
        let entry = CacheEntry {
            tz: tz.clone(),
            time,
            tm,
            used: self.clock,
        };
        if self.entries.len() < Self::SIZE {
            self.entries.push(entry);
        } else if let Some(oldest) = self.entries.iter_mut().min_by_key(|e| e.used) {
            *oldest = entry;
        }
    }
}

thread_local! {
    static LOCAL_CACHE: RefCell<LocalCache> = const {
        RefCell::new(LocalCache {
            entries: Vec::new(),
            clock: 0,
        })
    };
}

/// gnulib の `localtime_rz`。`tz` が `None` なら UTC (`gmtime_r`)。
pub fn localtime_rz(tz: Option<&Tz>, t: i64) -> Option<Tm> {
    let Some(tz) = tz else {
        return sys::gmtime(t);
    };
    if let Some(tm) = LOCAL_CACHE.with(|c| c.borrow_mut().get(tz, t)) {
        return tm;
    }
    let tm = with_tz(tz, || sys::localtime(t));
    LOCAL_CACHE.with(|c| c.borrow_mut().put(tz, t, tm.clone()));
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
            // glibc の mktime が返す struct tm は `localtime_r (t)` の結果そのものなので、続けて同じ
            // 時刻を変換するとき (`date -f` の表示) に使えるよう覚えておく
            #[cfg(all(target_os = "linux", target_env = "gnu"))]
            if let Some(tz) = tz {
                LOCAL_CACHE.with(|c| {
                    let mut c = c.borrow_mut();
                    if c.get(tz, t).is_none() {
                        c.put(tz, t, Some(out.clone()));
                    }
                });
            }
            *tm = out;
            t
        }
        None => -1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zone_inline_and_heap() {
        for n in [0, 3, Zone::INLINE, Zone::INLINE + 1, 200] {
            let s = vec![b'x'; n];
            let z = Zone::from(&s[..]);
            assert_eq!(&*z, &s[..]);
            assert_eq!(z.clone(), z);
        }
        assert_ne!(Zone::from(&b"JST"[..]), Zone::from(&b"JS"[..]));
        assert_eq!(format!("{:?}", Zone::from(&b"JST"[..])), "\"JST\"");
    }

    #[test]
    fn cache_keeps_recently_used() {
        let tz = Tz::new(Some(b"UTC0"));
        let mut c = LocalCache {
            entries: Vec::new(),
            clock: 0,
        };
        c.put(&tz, -1, None);
        for t in 0..100 {
            c.put(&tz, t, None);
            // 使い続けている結果は追い出されない
            assert_eq!(c.get(&Tz::new(Some(b"UTC0")), -1), Some(None));
        }
        assert_eq!(c.entries.len(), LocalCache::SIZE);
        assert_eq!(c.get(&tz, 99), Some(None));
        assert_eq!(c.get(&tz, 0), None);
        assert_eq!(c.get(&Tz::new(None), 99), None);
    }

    /// `mktime_z` の後で覚えた結果が `localtime_r` の結果と同じか (夏時間の境目を含む)。
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn mktime_result_is_localtime() {
        for t in (0..400).map(|i| 1_600_000_000 + i * 397_123) {
            let mut tm = sys::localtime(t).unwrap();
            tm.isdst = -1;
            tm.sec += 7200;
            let (r, out) = sys::mktime(&tm).unwrap();
            assert_eq!(Some(out), sys::localtime(r));
        }
    }

    #[test]
    fn tz_name_until_nul() {
        assert_eq!(Tz::new(Some(b"UTC0\0junk")).name(), Some(&b"UTC0"[..]));
        assert_eq!(Tz::new(None).name(), None);
    }
}
