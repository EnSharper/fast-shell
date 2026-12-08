//! マウントされたファイルシステムの一覧 (gnulib の `mountlist.c`) と、ファイルを含むマウント
//! ポイントの探索 (coreutils の `find-mount-point.c`)。
//!
//! Linux の `/proc/self/mountinfo` と `/etc/mtab` (`getmntent`) の形式の解析と、
//! ダミー・リモートのファイルシステムの判定 (`ME_DUMMY`・`ME_REMOTE`) はどの環境でも同じ
//! 関数で行う (単体テストのため)。一覧の読み込み ([`read_file_system_list`]) と
//! [`find_mount_point`] は Unix だけ。

#[cfg(unix)]
use std::io;

/// 装置番号が分からない (`(dev_t) -1`)。
pub const DEV_UNKNOWN: u64 = u64::MAX;
/// 装置番号を調べられなかった (`(dev_t) -2`。df の `get_point` が付ける印)。
pub const DEV_BOGUS: u64 = u64::MAX - 1;

/// マウントの 1 項目 (gnulib の `struct mount_entry`)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MountEntry {
    /// 装置の名前 (`/dev/sda1` 等)。
    pub devname: Vec<u8>,
    /// マウント先。
    pub mountdir: Vec<u8>,
    /// マウントしているファイルシステム内の位置 (bind mount。mountinfo の場合だけ)。
    pub mntroot: Option<Vec<u8>>,
    /// ファイルシステムの型。
    pub fstype: Vec<u8>,
    /// ダミーのファイルシステム (`ME_DUMMY`)。
    pub dummy: bool,
    /// リモートのファイルシステム (`ME_REMOTE`)。
    pub remote: bool,
    /// 装置番号 ([`DEV_UNKNOWN`] なら不明)。
    pub dev: u64,
}

impl MountEntry {
    /// 判定の印を付けた項目を作る。
    pub fn new(
        devname: Vec<u8>,
        mountdir: Vec<u8>,
        mntroot: Option<Vec<u8>>,
        fstype: Vec<u8>,
        bind: bool,
        dev: u64,
    ) -> Self {
        let dummy = me_dummy(&fstype, bind);
        let remote = me_remote(&devname, &fstype);
        MountEntry {
            devname,
            mountdir,
            mntroot,
            fstype,
            dummy,
            remote,
            dev,
        }
    }
}

/// `ME_DUMMY (Fs_name, Fs_type, Bind)`。`none` は bind mount でなければダミー。
pub fn me_dummy(fstype: &[u8], bind: bool) -> bool {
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
    ) || (fstype == b"none" && !bind)
}

/// `ME_REMOTE (Fs_name, Fs_type)`。
pub fn me_remote(devname: &[u8], fstype: &[u8]) -> bool {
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

/// mountinfo の `\ooo` (先頭の桁が 0〜3 の 3 桁の 8 進数) を戻す (`unescape_tab`)。
fn unescape_tab(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        // gnulib は NUL を含めた長さで `i + 4 < len` を調べる (3 桁がそろっている)
        if s[i] == b'\\'
            && i + 4 < s.len() + 1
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

/// `sscanf` の `%u` (先頭の空白・符号を許す `strtoul`)。値と読んだ後の位置。
fn scan_u32(s: &[u8], mut i: usize) -> Option<(u32, usize)> {
    while i < s.len() && s[i].is_ascii_whitespace() {
        i += 1;
    }
    let mut neg = false;
    if i < s.len() && (s[i] == b'+' || s[i] == b'-') {
        neg = s[i] == b'-';
        i += 1;
    }
    let start = i;
    let mut v: u64 = 0;
    let mut overflow = false;
    while i < s.len() && s[i].is_ascii_digit() {
        match v
            .checked_mul(10)
            .and_then(|v| v.checked_add(u64::from(s[i] - b'0')))
        {
            Some(n) => v = n,
            None => overflow = true,
        }
        i += 1;
    }
    if i == start {
        return None;
    }
    // `unsigned long` を `unsigned int` に入れる (64 ビットの glibc と同じく下位 32 ビット)
    let v = if overflow { u64::MAX } else { v };
    let v = if neg { v.wrapping_neg() } else { v };
    Some((v as u32, i))
}

/// `sscanf` の書式中の空白 (0 個以上の空白に一致する)。
fn skip_ws(s: &[u8], mut i: usize) -> usize {
    while i < s.len() && s[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

/// `/proc/self/mountinfo` の内容を解析する。`makedev` は装置番号を作る関数。
pub fn parse_mountinfo(data: &[u8], makedev: impl Fn(u32, u32) -> u64) -> Vec<MountEntry> {
    let mut list = Vec::new();
    for line in data.split_inclusive(|&c| c == b'\n') {
        // getline の行は NUL で終わる C 文字列として扱われる
        let line = match line.iter().position(|&c| c == 0) {
            Some(n) => &line[..n],
            None => line,
        };
        if let Some(me) = parse_mountinfo_line(line, &makedev) {
            list.push(me);
        }
    }
    list
}

fn parse_mountinfo_line(line: &[u8], makedev: &impl Fn(u32, u32) -> u64) -> Option<MountEntry> {
    // "%*u %*u %u:%u %n"
    let (_, i) = scan_u32(line, 0)?;
    let i = skip_ws(line, i);
    let (_, i) = scan_u32(line, i)?;
    let i = skip_ws(line, i);
    let (devmaj, i) = scan_u32(line, i)?;
    if line.get(i) != Some(&b':') {
        return None;
    }
    let (devmin, i) = scan_u32(line, i + 1)?;
    let mntroot_s = skip_ws(line, i);

    let blank = |from: usize| {
        line[from..]
            .iter()
            .position(|&c| c == b' ')
            .map(|p| from + p)
    };
    let mntroot_end = blank(mntroot_s)?;
    let target_s = mntroot_end + 1;
    let target_end = blank(target_s)?;
    // 省略可能な項目は " - " で終わる
    let rest = &line[target_end + 1..];
    let dash = rest.windows(3).position(|w| w == b" - ")? + target_end + 1;
    let fstype_s = dash + 3;
    let fstype_end = blank(fstype_s)?;
    let source_s = fstype_end + 1;
    let source_end = blank(source_s)?;

    let source = unescape_tab(&line[source_s..source_end]);
    let target = unescape_tab(&line[target_s..target_end]);
    let mntroot = unescape_tab(&line[mntroot_s..mntroot_end]);
    let fstype = unescape_tab(&line[fstype_s..fstype_end]);
    Some(MountEntry::new(
        source,
        target,
        Some(mntroot),
        fstype,
        false,
        makedev(devmaj, devmin),
    ))
}

/// glibc の `getmntent` の `decode_name` (`\040`・`\011`・`\012`・`\134`・`\\` を戻す)。
fn decode_name(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let rest = &s[i..];
        let (c, n) = if rest.starts_with(b"\\040") {
            (b' ', 4)
        } else if rest.starts_with(b"\\011") {
            (b'\t', 4)
        } else if rest.starts_with(b"\\012") {
            (b'\n', 4)
        } else if rest.starts_with(b"\\\\") {
            (b'\\', 2)
        } else if rest.starts_with(b"\\134") {
            (b'\\', 4)
        } else {
            (s[i], 1)
        };
        out.push(c);
        i += n;
    }
    out
}

/// `hasmntopt (mnt, opt)`。
fn hasmntopt(opts: &[u8], opt: &[u8]) -> bool {
    let mut i = 0;
    while let Some(p) = opts[i..].windows(opt.len()).position(|w| w == opt) {
        let start = i + p;
        let end = start + opt.len();
        if (start == 0 || opts[start - 1] == b',')
            && (end == opts.len() || opts[end] == b',' || opts[end] == b'=')
        {
            return true;
        }
        i = start + 1;
        if i >= opts.len() {
            break;
        }
    }
    false
}

/// `/etc/mtab` (`getmntent` の形式) の内容を解析する。装置番号は分からない
/// (Linux では gnulib は `dev=` のマウントオプションを信用しない)。
pub fn parse_mtab(data: &[u8]) -> Vec<MountEntry> {
    let mut list = Vec::new();
    for line in data.split(|&c| c == b'\n') {
        let line = match line.iter().position(|&c| c == 0) {
            Some(n) => &line[..n],
            None => line,
        };
        // 行末の空白を除く
        let mut end = line.len();
        while end > 0 && (line[end - 1] == b' ' || line[end - 1] == b'\t') {
            end -= 1;
        }
        let line = &line[..end];
        let start = line
            .iter()
            .position(|&c| c != b' ' && c != b'\t')
            .unwrap_or(line.len());
        let head = &line[start..];
        if head.is_empty() || head[0] == b'#' {
            continue;
        }
        let mut fields = head
            .split(|&c| c == b' ' || c == b'\t')
            .filter(|f| !f.is_empty());
        let fsname = decode_name(fields.next().unwrap_or_default());
        let dir = decode_name(fields.next().unwrap_or_default());
        let fstype = decode_name(fields.next().unwrap_or_default());
        let opts = decode_name(fields.next().unwrap_or_default());
        let bind = hasmntopt(&opts, b"bind");
        list.push(MountEntry::new(
            fsname,
            dir,
            None,
            fstype,
            bind,
            DEV_UNKNOWN,
        ));
    }
    list
}

/// マウントされたファイルシステムの一覧 (`read_file_system_list`)。
///
/// Linux では gnulib と同じく `/proc/self/mountinfo` を読み、開けなければ `/etc/mtab`
/// (glibc の `MOUNTED`) を `getmntent` の形式で読む。mountinfo を開けなかったときの誤りは
/// `open_error` に残す (df は `/etc/mtab` の一覧が空のときにこれを表示する)。読み込みの誤りは
/// 失敗とする。
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn read_file_system_list(open_error: &mut Option<io::Error>) -> io::Result<Vec<MountEntry>> {
    use std::io::Read;
    let makedev = |maj: u32, min: u32| libc::makedev(maj, min);
    match std::fs::File::open("/proc/self/mountinfo") {
        Ok(mut f) => {
            // /proc のファイルは大きさが 0 と報告されるため、read_to_end の大きさの推定
            // (statx・lseek と小さな読み込みの繰り返し) を避けて大きな単位で読む
            let mut data = vec![0; 16 * 1024];
            let mut len = 0;
            loop {
                if len == data.len() {
                    data.resize(len * 2, 0);
                }
                match f.read(&mut data[len..]) {
                    Ok(0) => break,
                    Ok(n) => len += n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(e),
                }
            }
            Ok(parse_mountinfo(&data[..len], makedev))
        }
        Err(e) => {
            *open_error = Some(e);
            std::fs::read("/etc/mtab").map(|data| parse_mtab(&data))
        }
    }
}

/// マウントされたファイルシステムの一覧 (`read_file_system_list`。`getmntinfo (MNT_NOWAIT)`)。
///
/// gnulib と同じく装置番号は分からず ([`DEV_UNKNOWN`])、bind mount の区別も無い
/// (`none` は常にダミー)。
#[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
pub fn read_file_system_list(_open_error: &mut Option<io::Error>) -> io::Result<Vec<MountEntry>> {
    use std::ffi::CStr;
    let mut buf: *mut libc::statfs = std::ptr::null_mut();
    // SAFETY: getmntinfo は内部の領域へのポインタを `buf` に書く
    let n = unsafe { libc::getmntinfo(&mut buf, libc::MNT_NOWAIT) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut list = Vec::with_capacity(n as usize);
    for i in 0..n as usize {
        // SAFETY: getmntinfo が返した `n` 個の要素の範囲内
        let fs = unsafe { &*buf.add(i) };
        // 名前は固定長の配列。NUL が無くても配列の範囲の中だけを読む
        let s = |a: &[libc::c_char]| {
            let b: Vec<u8> = a.iter().map(|&c| c as u8).collect();
            match CStr::from_bytes_until_nul(&b) {
                Ok(c) => c.to_bytes().to_vec(),
                Err(_) => b,
            }
        };
        list.push(MountEntry::new(
            s(&fs.f_mntfromname),
            s(&fs.f_mntonname),
            None,
            s(&fs.f_fstypename),
            false,
            DEV_UNKNOWN,
        ));
    }
    Ok(list)
}

/// [`read_file_system_list`] を呼び、gnulib が `NULL` を返す場合 (読めない、または一覧が空) を
/// `Err` にする。`Err` の値は GNU が表示する `errno` に当たる誤り (読み込みの誤りか、一覧が空なら
/// mountinfo を開けなかったときの誤り)。分からなければ `None`。
#[cfg(unix)]
pub fn read_nonempty_file_system_list() -> Result<Vec<MountEntry>, Option<io::Error>> {
    let mut open_error = None;
    match read_file_system_list(&mut open_error) {
        Ok(list) if !list.is_empty() => Ok(list),
        Ok(_) => Err(open_error),
        Err(e) => Err(Some(e)),
    }
}

/// 一覧を読めなかったときのメッセージ (`cannot read table of mounted file systems`。誤りが
/// 分かれば `: ` と説明を付ける)。
pub fn table_error_message(err: Option<&std::io::Error>) -> String {
    const MSG: &str = "cannot read table of mounted file systems";
    match err {
        Some(e) => format!("{MSG}: {}", crate::io_error_message(e)),
        None => MSG.to_owned(),
    }
}

/// [`find_mount_point`] の失敗。
#[cfg(unix)]
#[derive(Debug)]
pub enum FindMountPointError<E> {
    /// `report` が返した誤り。
    Report(E),
    /// 元の作業ディレクトリへ戻れなかった。値は表示するメッセージ (GNU はこれを表示して
    /// 終了コード 1 で終了する)。
    Restore(String),
}

/// `find_mount_point (file, file_stat)`: `file` (装置番号 `dev`・i ノード番号 `ino`、
/// ディレクトリなら `is_dir`) を含むマウントポイント。
///
/// GNU と同じく、親ディレクトリへ `chdir` しながら装置番号が変わる位置を探し、最後に元の
/// ディレクトリへ戻る。途中の誤りは GNU と同じメッセージ (名前は `quoteaf` で引用する) を
/// `report` に渡して `None` を返す。`report` が `Err` を返したら、作業ディレクトリを戻してから
/// その誤りを返す。
#[cfg(unix)]
pub fn find_mount_point<E>(
    file: &[u8],
    dev: u64,
    ino: u64,
    is_dir: bool,
    utf8: bool,
    report: &mut dyn FnMut(String) -> Result<(), E>,
) -> Result<Option<Vec<u8>>, FindMountPointError<E>> {
    use crate::quote::{shell_quote, Style};
    use crate::savecwd::SavedCwd;
    use std::os::unix::fs::MetadataExt;

    let q = |s: &[u8]| shell_quote(s, Style::Always, utf8);
    let msg = crate::io_error_message;
    let path = crate::osstr::from_bytes;
    let cwd = match SavedCwd::save() {
        Ok(c) => c,
        Err(e) => {
            report(format!("cannot get current directory: {}", msg(&e)))
                .map_err(FindMountPointError::Report)?;
            return Ok(None);
        }
    };
    let chdir = |p: &[u8]| std::env::set_current_dir(path(p));
    let mut last = (dev, ino);
    let mut mp = None;
    let mut failed = None;
    'walk: {
        if is_dir {
            if let Err(e) = chdir(file) {
                // まだ作業ディレクトリを移していない
                report(format!(
                    "cannot change to directory {}: {}",
                    q(file),
                    msg(&e)
                ))
                .map_err(FindMountPointError::Report)?;
                return Ok(None);
            }
        } else {
            let dir = crate::filename::dir_name(file);
            if let Err(e) = chdir(&dir) {
                report(format!(
                    "cannot change to directory {}: {}",
                    q(&dir),
                    msg(&e)
                ))
                .map_err(FindMountPointError::Report)?;
                return Ok(None);
            }
            match std::fs::metadata(".") {
                Ok(m) => last = (m.dev(), m.ino()),
                Err(e) => {
                    failed = Some(format!(
                        "cannot stat current directory (now {}): {}",
                        q(&dir),
                        msg(&e)
                    ));
                    break 'walk;
                }
            }
        }
        loop {
            let m = match std::fs::metadata("..") {
                Ok(m) => m,
                Err(e) => {
                    failed = Some(format!("cannot stat {}: {}", q(b".."), msg(&e)));
                    break 'walk;
                }
            };
            if m.dev() != last.0 || m.ino() == last.1 {
                break;
            }
            if let Err(e) = chdir(b"..") {
                failed = Some(format!(
                    "cannot change to directory {}: {}",
                    q(b".."),
                    msg(&e)
                ));
                break 'walk;
            }
            last = (m.dev(), m.ino());
        }
        mp = std::env::current_dir()
            .ok()
            .map(|p| crate::osstr::to_bytes(p.as_os_str()).into_owned());
    }
    // GNU は誤りを表示してから元のディレクトリへ戻る
    let reported = match failed {
        Some(m) => report(m),
        None => Ok(()),
    };
    if let Err(e) = cwd.restore() {
        return Err(FindMountPointError::Restore(format!(
            "failed to return to initial working directory: {}",
            msg(&e)
        )));
    }
    reported.map_err(FindMountPointError::Report)?;
    Ok(mp)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mkdev(maj: u32, min: u32) -> u64 {
        (u64::from(maj) << 8) | u64::from(min)
    }

    #[test]
    fn mountinfo() {
        let data = b"22 27 0:21 / /proc rw,relatime - proc proc rw\n\
27 1 254:0 / / rw,relatime - ext4 /dev/vda rw,discard\n\
78 52 0:41 /sub /tmp/a\\040b rw shared:1 - tmpfs my\\011dev rw,size=1024k\n\
bogus line\n\
79 52 0:41 / /x rw - tmpfs\n";
        let list = parse_mountinfo(data, mkdev);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].devname, b"proc");
        assert_eq!(list[0].mountdir, b"/proc");
        assert!(list[0].dummy && !list[0].remote);
        assert_eq!(list[0].dev, mkdev(0, 21));
        assert_eq!(list[1].mntroot.as_deref(), Some(&b"/"[..]));
        assert_eq!(list[1].fstype, b"ext4");
        assert!(!list[1].dummy);
        assert_eq!(list[2].mountdir, b"/tmp/a b");
        assert_eq!(list[2].devname, b"my\tdev");
        assert_eq!(list[2].mntroot.as_deref(), Some(&b"/sub"[..]));
    }

    #[test]
    fn unescape() {
        assert_eq!(unescape_tab(b"a\\040b"), b"a b");
        assert_eq!(unescape_tab(b"a\\040"), b"a ");
        assert_eq!(unescape_tab(b"a\\04"), b"a\\04");
        assert_eq!(unescape_tab(b"a\\400"), b"a\\400");
        assert_eq!(unescape_tab(b"\\134"), b"\\");
    }

    #[test]
    fn mtab() {
        let data = b"# comment\n\n  /dev/sda1 /mnt\\040x ext4 rw 0 0\n\
none /b none rw,bind 0 0\nnone /c none rw 0 0\nhost:/x /n nfs rw\n";
        let list = parse_mtab(data);
        assert_eq!(list.len(), 4);
        assert_eq!(list[0].mountdir, b"/mnt x");
        assert_eq!(list[0].dev, DEV_UNKNOWN);
        assert!(!list[1].dummy);
        assert!(list[2].dummy);
        assert!(list[3].remote);
    }

    /// find_mount_point が使う `dir_name` が、移行前の df・stat の独自実装と同じ結果になる。
    #[cfg(unix)]
    #[test]
    fn dir_names() {
        use crate::filename::dir_name;
        for (f, d) in [
            (&b"a/b"[..], &b"a"[..]),
            (b"a/b/", b"a"),
            (b"a", b"."),
            (b"/a", b"/"),
            (b"/", b"/"),
            (b"//a//b//", b"//a"),
            (b"a//b", b"a"),
            (b"", b"."),
        ] {
            assert_eq!(&*dir_name(f), d, "{:?}", String::from_utf8_lossy(f));
        }
    }

    #[test]
    fn flags() {
        assert!(me_remote(b"//srv/share", b"cifs"));
        assert!(!me_remote(b"//srv/share", b"ext4"));
        assert!(me_remote(b"-hosts", b"autofs"));
        assert!(me_dummy(b"autofs", false));
        assert!(!me_dummy(b"tmpfs", false));
        assert!(!me_dummy(b"none", true));
        assert!(hasmntopt(b"rw,bind", b"bind"));
        assert!(!hasmntopt(b"rw,rbind", b"bind"));
        assert!(hasmntopt(b"bind=1", b"bind"));
    }
}
