//! `fsh_common::datetime` の TZ 環境変数の扱い。本物の TZ を書き換えて `tzset` するため、
//! ほかのテストと同時に走らないよう、このバイナリにはテストを 1 つだけ置く。

use fsh_common::datetime::tm::{getenv_tz, localtime_rz, setenv_tz, Tz};

/// 別のスレッドで TZ を変えた後も、古い写しを使わない。
#[test]
fn env_tz_across_threads() {
    let orig = getenv_tz();
    let tz = Tz::new(Some(b"UTC0"));
    std::thread::spawn(|| setenv_tz(Some(b"XXX-5:45")))
        .join()
        .unwrap();
    assert_eq!(getenv_tz().as_deref(), Some(&b"XXX-5:45"[..]));
    // 今の TZ と違うので、UTC0 に切り替えて変換し、XXX-5:45 に戻す
    assert_eq!(localtime_rz(Some(&tz), 0).map(|t| t.gmtoff), Some(0));
    assert_eq!(getenv_tz().as_deref(), Some(&b"XXX-5:45"[..]));
    assert_eq!(
        localtime_rz(Some(&Tz::new(Some(b"XXX-5:45"))), 0).map(|t| t.gmtoff),
        Some(5 * 3600 + 45 * 60)
    );
    setenv_tz(orig.as_deref());
    assert_eq!(getenv_tz(), orig);
}
