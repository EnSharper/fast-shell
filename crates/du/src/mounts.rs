//! ローカルのマウントポイントのデバイスと i-node 番号 (GNU du の `fill_mount_table`)。
//!
//! 輪 (`FTS_DC`) を見つけたとき、輪の中にマウントポイント (バインドマウント) があれば警告しない
//! ために使う。マウントの一覧は gnulib の `read_file_system_list` と同じく、Linux では
//! `/proc/self/mountinfo` (読めなければ `/etc/mtab`)、macOS 等では `getmntinfo` から読み、
//! リモートとダミーのファイルシステムを除いて各マウントポイントを `stat` する (失敗は無視する)。

use std::collections::HashSet;

use fsh_common::fts::DevIno;

/// `ME_DUMMY`。mountinfo・mtab の項目は bind mount として扱わない (gnulib と同じ)。
fn me_dummy(fstype: &[u8]) -> bool {
    matches!(
        fstype,
        b"autofs"
            | b"proc"
            | b"subfs"
            | b"debugfs"
            | b"devpts"
            | b"fusectl"
            | b"fuse.portal"
            | b"mqueue"
            | b"rpc_pipefs"
            | b"sysfs"
            | b"devfs"
            | b"kernfs"
            | b"ignore"
            | b"none"
    )
}

/// `ME_REMOTE`。
fn me_remote(devname: &[u8], fstype: &[u8]) -> bool {
    devname.contains(&b':')
        || (devname.starts_with(b"//") && matches!(fstype, b"smbfs" | b"smb3" | b"cifs"))
        || matches!(
            fstype,
            b"acfs"
                | b"afs"
                | b"coda"
                | b"auristorfs"
                | b"fhgfs"
                | b"gpfs"
                | b"ibrix"
                | b"ocfs2"
                | b"vxfs"
        )
        || devname == b"-hosts"
}

/// mountinfo の `\ooo` を戻す (gnulib の `unescape_tab`)。
#[cfg_attr(
    not(any(target_os = "linux", test)),
    expect(dead_code, reason = "mountinfo は Linux だけで読む")
)]
fn unescape_tab(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'\\'
            && i + 3 < s.len()
            && (b'0'..=b'3').contains(&s[i + 1])
            && (b'0'..=b'7').contains(&s[i + 2])
            && (b'0'..=b'7').contains(&s[i + 3])
        {
            out.push((s[i + 1] - b'0') * 64 + (s[i + 2] - b'0') * 8 + (s[i + 3] - b'0'));
            i += 4;
        } else {
            out.push(s[i]);
            i += 1;
        }
    }
    out
}

/// mountinfo の 1 行から (装置名, マウントポイント, 型) を取り出す。
#[cfg_attr(
    not(any(target_os = "linux", test)),
    expect(dead_code, reason = "mountinfo は Linux だけで読む")
)]
fn parse_mountinfo_line(line: &[u8]) -> Option<(Vec<u8>, Vec<u8>, Vec<u8>)> {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    let mut fields = line.split(|&c| c == b' ');
    // ID・親の ID・major:minor・root・マウントポイント
    let _ = fields.next()?;
    let _ = fields.next()?;
    let _ = fields.next()?;
    let _ = fields.next()?;
    let target = fields.next()?;
    // 省略可能な項目は `-` で終わる
    for f in fields.by_ref() {
        if f == b"-" {
            break;
        }
    }
    let fstype = fields.next()?;
    let source = fields.next()?;
    Some((
        unescape_tab(source),
        unescape_tab(target),
        unescape_tab(fstype),
    ))
}

/// ローカルのマウントポイントの一覧 (装置名, マウントポイント, 型)。
#[cfg(target_os = "linux")]
fn mount_list() -> Vec<(Vec<u8>, Vec<u8>, Vec<u8>)> {
    if let Ok(data) = std::fs::read("/proc/self/mountinfo") {
        return data
            .split_inclusive(|&c| c == b'\n')
            .filter_map(parse_mountinfo_line)
            .collect();
    }
    // /etc/mtab (getmntent の形式。空白で区切られた 装置 マウントポイント 型 ...)
    let Ok(data) = std::fs::read("/etc/mtab") else {
        return Vec::new();
    };
    data.split(|&c| c == b'\n')
        .filter_map(|line| {
            let mut f = line
                .split(|&c| c == b' ' || c == b'\t')
                .filter(|s| !s.is_empty());
            let dev = f.next()?;
            if dev.starts_with(b"#") {
                return None;
            }
            let dir = f.next()?;
            let ty = f.next()?;
            Some((dev.to_vec(), unescape_tab(dir), ty.to_vec()))
        })
        .collect()
}

/// ローカルのマウントポイントの一覧 (`getmntinfo (MNT_NOWAIT)`)。
#[cfg(all(unix, not(target_os = "linux")))]
fn mount_list() -> Vec<(Vec<u8>, Vec<u8>, Vec<u8>)> {
    use std::ffi::CStr;
    let mut buf: *mut libc::statfs = std::ptr::null_mut();
    // SAFETY: getmntinfo は内部の領域へのポインタを `buf` に書く。
    let n = unsafe { libc::getmntinfo(&mut buf, libc::MNT_NOWAIT) };
    if n <= 0 || buf.is_null() {
        return Vec::new();
    }
    // SAFETY: getmntinfo が返した `n` 個の要素の配列 (次の呼び出しまで有効)。
    let list = unsafe { std::slice::from_raw_parts(buf, n as usize) };
    list.iter()
        .map(|fs| {
            // 固定長の配列の中で NUL までを取り出す (NUL が無ければ配列全体)
            let s = |a: &[libc::c_char]| {
                let b: Vec<u8> = a.iter().map(|&c| c as u8).collect();
                match CStr::from_bytes_until_nul(&b) {
                    Ok(c) => c.to_bytes().to_vec(),
                    Err(_) => b,
                }
            };
            (
                s(&fs.f_mntfromname),
                s(&fs.f_mntonname),
                s(&fs.f_fstypename),
            )
        })
        .collect()
}

/// ローカルで、ダミーでないファイルシステムのマウントポイントのデバイスと i-node 番号の集まり。
#[cfg(unix)]
pub fn mount_points() -> HashSet<DevIno> {
    use std::os::unix::fs::MetadataExt;
    let mut set = HashSet::new();
    for (dev, dir, ty) in mount_list() {
        if me_remote(&dev, &ty) || me_dummy(&ty) {
            continue;
        }
        if let Ok(m) = std::fs::metadata(fsh_common::osstr::from_bytes(&dir)) {
            set.insert(DevIno {
                dev: m.dev(),
                ino: m.ino(),
            });
        }
    }
    set
}

/// Windows ではデバイス・i-node 番号が無いため空。
#[cfg(not(unix))]
pub fn mount_points() -> HashSet<DevIno> {
    let _ = (me_dummy, me_remote);
    HashSet::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mountinfo_line() {
        let line = b"36 35 98:0 /mnt1 /mnt\\0402 rw,noatime master:1 - ext3 /dev/root rw,errors=continue\n";
        let (dev, dir, ty) = parse_mountinfo_line(line).unwrap();
        assert_eq!(dev, b"/dev/root");
        assert_eq!(dir, b"/mnt 2");
        assert_eq!(ty, b"ext3");
        assert!(!me_dummy(&ty) && !me_remote(&dev, &ty));
        assert!(me_remote(b"host:/x", b"nfs"));
        assert!(me_dummy(b"proc"));
    }
}
