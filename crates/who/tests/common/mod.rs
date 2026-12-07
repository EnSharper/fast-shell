//! 結合テストで使う glibc の utmp 形式のファイル (who・users のテストで共有する)。

#![allow(dead_code, reason = "テストのファイルごとに使う関数が異なる")]

/// テストの記録の基準の時刻 (2023-11-14 22:13:20 UTC)。
pub const T0: i32 = 1_700_000_000;

/// 1 件の記録の内容。
pub struct Rec<'a> {
    pub ut_type: i16,
    pub pid: i32,
    pub line: &'a [u8],
    pub id: &'a [u8],
    pub user: &'a [u8],
    pub host: &'a [u8],
    pub sec: i32,
    pub term: i16,
    pub exit: i16,
}

/// 記録を glibc の `struct utmpx` の並びのバイト列にする。
#[cfg(target_os = "linux")]
pub fn utmp_bytes(recs: &[Rec<'_>]) -> Vec<u8> {
    use std::mem::{offset_of, size_of};

    use libc::utmpx;

    let size = size_of::<utmpx>();
    let mut data = vec![0u8; size * recs.len()];
    for (r, rec) in recs.iter().zip(data.chunks_exact_mut(size)) {
        let mut put = |off: usize, s: &[u8]| rec[off..off + s.len()].copy_from_slice(s);
        put(offset_of!(utmpx, ut_type), &r.ut_type.to_ne_bytes());
        put(offset_of!(utmpx, ut_pid), &r.pid.to_ne_bytes());
        put(offset_of!(utmpx, ut_line), r.line);
        put(offset_of!(utmpx, ut_id), r.id);
        put(offset_of!(utmpx, ut_user), r.user);
        put(offset_of!(utmpx, ut_host), r.host);
        let exit = offset_of!(utmpx, ut_exit);
        put(exit, &r.term.to_ne_bytes());
        put(exit + 2, &r.exit.to_ne_bytes());
        // tv_sec は x86-64 では 32 ビット、その他では time_t
        let tv = offset_of!(utmpx, ut_tv);
        if tv_sec_size() == 4 {
            put(tv, &r.sec.to_ne_bytes());
        } else {
            put(tv, &i64::from(r.sec).to_ne_bytes());
        }
    }
    data
}

/// `ut_tv.tv_sec` の大きさ。
#[cfg(target_os = "linux")]
fn tv_sec_size() -> usize {
    // SAFETY: utmpx は整数 (と整数の配列) だけの構造体で、0 埋めは有効な値。
    let ut: libc::utmpx = unsafe { std::mem::zeroed() };
    std::mem::size_of_val(&ut.ut_tv.tv_sec)
}

/// 典型的な記録の並び (起動・ランレベル・時刻の変更・init・login・利用者・終了したプロセス)。
pub fn sample() -> Vec<Rec<'static>> {
    let r = |ut_type, pid, line, id, user, host, sec| Rec {
        ut_type,
        pid,
        line,
        id,
        user,
        host,
        sec,
        term: 0,
        exit: 0,
    };
    vec![
        r(2, 0, b"~", b"~~", b"reboot", b"6.8", T0),
        r(
            1,
            i32::from(b'N') * 256 + i32::from(b'5'),
            b"~",
            b"~~",
            b"runlevel",
            b"",
            T0 + 60,
        ),
        r(3, 0, b"{", b"", b"", b"", T0 + 120),
        r(5, 101, b"", b"si", b"", b"", T0 + 180),
        r(6, 201, b"tty1", b"tty1", b"LOGIN", b"", T0 + 240),
        r(
            7,
            301,
            b"nosuch/pts0",
            b"p0",
            b"alice",
            b"example.invalid:0",
            T0 + 3600,
        ),
        r(7, 302, b"nosuch/pts1", b"p1", b"bob  ", b"", T0 + 7200),
        Rec {
            term: 1,
            exit: 2,
            ..r(8, 303, b"pts/3", b"ts/3", b"", b"", T0 + 86_400)
        },
        r(7, 304, b"nosuch/pts2", b"p2", b"", b"", T0),
        r(7, 305, b"nosuch/pts3", b"p3", b"amy", b"", T0 + 30 * 86_400),
    ]
}

/// `data` を一時ファイルに書いてその名前を返す。
pub fn temp_file(tag: &str, data: &[u8]) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("fsh-who-test-{}-{tag}", std::process::id()));
    std::fs::write(&path, data).unwrap();
    path
}
