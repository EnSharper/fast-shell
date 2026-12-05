//! inotify による追従 (Linux。GNU の `tail_forever_inotify` と同じ動作)。
//!
//! 変化の通知を待つので、ポーリングと違って追記・切り詰め・置き換えをすぐに検出する。
//! 使えない状況になった場合は `Ok(())` を返し、呼び出し側がポーリングに切り替える。

use std::collections::HashMap;
use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;

use fsh_common::io_error_message;

use crate::args::FollowMode;
use crate::follow::{self, FileSpec, Follow};
use crate::output::{Fatal, Limit, Out};
use crate::sys;

/// inotify のインスタンス。
pub struct Inotify {
    fd: OwnedFd,
}

impl Inotify {
    pub fn init() -> io::Result<Self> {
        // SAFETY: ポインタを伴わない呼び出し。
        let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: 成功した inotify_init1 が返した記述子で、他に所有者はいない。
        Ok(Inotify {
            fd: unsafe { OwnedFd::from_raw_fd(fd) },
        })
    }

    /// 監視を加える。失敗したら -1 を返し、エラーも返す。
    fn add_watch(&self, path: &[u8], mask: u32) -> (i32, Option<io::Error>) {
        let Ok(c) = CString::new(path) else {
            return (-1, Some(io::Error::from_raw_os_error(libc::ENOENT)));
        };
        // SAFETY: 有効な記述子と NUL 終端の文字列を渡す。
        let wd = unsafe { libc::inotify_add_watch(self.fd.as_raw_fd(), c.as_ptr(), mask) };
        if wd < 0 {
            (-1, Some(io::Error::last_os_error()))
        } else {
            (wd, None)
        }
    }

    fn rm_watch(&self, wd: i32) {
        // SAFETY: 有効な記述子に対する、ポインタを伴わない呼び出し。
        unsafe { libc::inotify_rm_watch(self.fd.as_raw_fd(), wd) };
    }
}

/// gnulib の `last_component`: 最後の要素の開始位置。
fn last_component(name: &[u8]) -> usize {
    let mut base = 0;
    while base < name.len() && name[base] == b'/' {
        base += 1;
    }
    let mut last_was_slash = false;
    for (i, &c) in name.iter().enumerate().skip(base) {
        if c == b'/' {
            last_was_slash = true;
        } else if last_was_slash {
            base = i;
            last_was_slash = false;
        }
    }
    base
}

/// gnulib の `dir_len`: ディレクトリ部分の長さ (末尾の余分な `/` を除く)。
fn dir_len(name: &[u8]) -> usize {
    let prefix = usize::from(name.first() == Some(&b'/'));
    let mut len = last_component(name);
    while prefix < len {
        if name[len - 1] != b'/' {
            break;
        }
        len -= 1;
    }
    len
}

fn is_resource_error(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(libc::ENOSPC) | Some(libc::ENOMEM))
}

/// inotify のイベント。
struct Event {
    wd: i32,
    mask: u32,
    /// ディレクトリ内のファイルの名前 (NUL を除く。無ければ空)。
    name: Vec<u8>,
    /// 名前の領域の長さ (`ev->len`)。
    len: u32,
}

/// 読み込んだイベントの列を分解する。
fn parse_events(buf: &[u8]) -> Vec<Event> {
    const HEADER: usize = 16;
    let mut events = Vec::new();
    let mut off = 0;
    while off + HEADER <= buf.len() {
        let field = |i: usize| {
            let b: [u8; 4] = buf[off + i..off + i + 4].try_into().expect("4 バイト");
            b
        };
        let wd = i32::from_ne_bytes(field(0));
        let mask = u32::from_ne_bytes(field(4));
        let len = u32::from_ne_bytes(field(12));
        let name_area =
            &buf[(off + HEADER).min(buf.len())..(off + HEADER + len as usize).min(buf.len())];
        let name_len = name_area
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(name_area.len());
        events.push(Event {
            wd,
            mask,
            name: name_area[..name_len].to_vec(),
            len,
        });
        off += HEADER + len as usize;
    }
    events
}

/// 変化のあったファイルの新しいデータを出力する (GNU の `check_fspec`)。
fn check_fspec(
    out: &mut Out,
    specs: &mut [FileSpec],
    i: usize,
    prev: &mut usize,
    fl: &Follow,
) -> Result<(), Fatal> {
    let f = &mut specs[i];
    let Some(file) = f.file.as_ref() else {
        return Ok(());
    };
    let st = match sys::fstat(file) {
        Ok(st) => st,
        Err(e) => {
            f.errnum = follow::errno_of(&e);
            f.close();
            return Ok(());
        }
    };
    if f.kind == sys::Kind::Regular && st.size < f.size {
        out.error(format!("{}: file truncated", out.quotef(&f.pretty)))?;
        let file = f.file.as_mut().expect("開いている");
        crate::tail::xlseek(out, file, std::io::SeekFrom::Start(0), &f.pretty)?;
        f.size = 0;
    } else if f.kind == sys::Kind::Regular && st.size == f.size && f.mtime == st.mtime {
        return Ok(());
    }
    let want_header = fl.print_headers && i != *prev;
    let pretty = f.pretty.clone();
    let file = f.file.as_mut().expect("開いている");
    let header = want_header.then_some(pretty.as_os_str());
    let bytes_read = out.dump(file, Limit::ToEof, &pretty, header)?;
    f.size += bytes_read;
    if bytes_read > 0 {
        *prev = i;
        out.flush()?;
    }
    Ok(())
}

/// inotify で追従する。ポーリングに切り替えるべき場合は `Ok(())` を返す。
/// 終了する場合は `Err(Fatal::Exit(..))` を返す。
pub fn tail_forever_inotify(
    out: &mut Out,
    ino: &Inotify,
    specs: &mut [FileSpec],
    fl: &Follow,
) -> Result<(), Fatal> {
    let n_files = specs.len();
    let mut wd_to_spec: HashMap<i32, usize> = HashMap::new();
    let mut found_watchable_file = false;
    let mut tailed_but_unwatchable = false;
    let mut found_unwatchable_dir = false;
    let mut no_inotify_resources = false;
    let mut writer_is_dead = false;

    let mut file_mask = libc::IN_MODIFY;
    if fl.mode == FollowMode::Name {
        file_mask |= libc::IN_ATTRIB | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF;
    }

    for (i, f) in specs.iter_mut().enumerate() {
        if f.ignore {
            continue;
        }
        let name = f.name.as_bytes().to_vec();
        f.wd = -1;
        if fl.mode == FollowMode::Name {
            let dirlen = dir_len(&name);
            f.basename_start = last_component(&name);
            let dir: &[u8] = if dirlen > 0 { &name[..dirlen] } else { b"." };
            // 同じディレクトリを何度加えても同じ監視記述子が返る
            let (pwd, err) = ino.add_watch(
                dir,
                libc::IN_CREATE
                    | libc::IN_DELETE
                    | libc::IN_MOVED_TO
                    | libc::IN_ATTRIB
                    | libc::IN_DELETE_SELF,
            );
            f.parent_wd = pwd;
            if pwd < 0 {
                let e = err.expect("失敗した");
                if e.raw_os_error() != Some(libc::ENOSPC) {
                    let msg = format!(
                        "cannot watch parent directory of {}: {}",
                        out.quoteaf(&f.name),
                        io_error_message(&e)
                    );
                    out.error(msg)?;
                } else {
                    out.error("inotify resources exhausted")?;
                }
                found_unwatchable_dir = true;
                break;
            }
        }
        let (wd, err) = ino.add_watch(&name, file_mask);
        f.wd = wd;
        if wd < 0 {
            let e = err.expect("失敗した");
            if f.file.is_some() {
                tailed_but_unwatchable = true;
            }
            if is_resource_error(&e) {
                no_inotify_resources = true;
                out.error("inotify resources exhausted")?;
                break;
            } else if e.raw_os_error() != Some(f.errnum) {
                let msg = format!(
                    "cannot watch {}: {}",
                    out.quoteaf(&f.name),
                    io_error_message(&e)
                );
                out.error(msg)?;
            }
            continue;
        }
        // 同じ監視記述子が既にあれば加えない (GNU の hash_insert と同じ)
        wd_to_spec.entry(wd).or_insert(i);
        found_watchable_file = true;
    }

    if no_inotify_resources
        || found_unwatchable_dir
        || (fl.mode == FollowMode::Descriptor && tailed_but_unwatchable)
    {
        return Ok(());
    }
    if fl.mode == FollowMode::Descriptor && !found_watchable_file {
        return Err(Fatal::Exit(1));
    }

    let mut prev = n_files - 1;

    // 監視を始める前に現れたファイルやデータを調べる
    for i in 0..n_files {
        if specs[i].ignore {
            continue;
        }
        if fl.mode == FollowMode::Name {
            follow::recheck(out, &mut specs[i], false, fl)?;
        } else if specs[i].file.is_some() {
            // 出力した後に置き換えられていたら、監視の対象が違うのでポーリングで元の記述子を追う
            let f = &specs[i];
            if let Ok(st) = sys::stat_path(f.path()) {
                if f.dev != st.dev || f.ino != st.ino {
                    out.error(format!("{} was replaced", out.quoteaf(&f.pretty)))?;
                    return Ok(());
                }
            }
        }
        check_fspec(out, specs, i, &mut prev, fl)?;
    }

    let mut buf = vec![0u8; 64 * 1024];
    let mut pending: std::collections::VecDeque<Event> = std::collections::VecDeque::new();
    loop {
        // 名前で追従していて --retry が無く、最後のファイルが消えた場合
        if fl.mode == FollowMode::Name && !fl.reopen && wd_to_spec.is_empty() {
            out.error("no files remaining")?;
            return Err(Fatal::Exit(1));
        }

        let ev = match pending.pop_front() {
            Some(ev) => ev,
            None => {
                wait_for_events(out, ino, fl, &mut writer_is_dead)?;
                let len = loop {
                    // SAFETY: 有効な記述子と書き込み可能なバッファを渡す。
                    let r = unsafe {
                        libc::read(
                            ino.fd.as_raw_fd(),
                            buf.as_mut_ptr().cast::<libc::c_void>(),
                            buf.len(),
                        )
                    };
                    if r < 0 {
                        let e = io::Error::last_os_error();
                        if e.kind() == io::ErrorKind::Interrupted {
                            continue;
                        }
                        let msg = format!("error reading inotify event: {}", io_error_message(&e));
                        out.error(msg)?;
                        return Err(Fatal::Exit(1));
                    }
                    break r as usize;
                };
                if len == 0 {
                    out.error("error reading inotify event")?;
                    return Err(Fatal::Exit(1));
                }
                pending.extend(parse_events(&buf[..len]));
                continue;
            }
        };

        // 監視しているファイルを含むディレクトリが消えた: ポーリングに切り替える
        if ev.mask & libc::IN_DELETE_SELF != 0
            && ev.len == 0
            && specs.iter().any(|f| f.parent_wd == ev.wd)
        {
            out.error("directory containing watched file was removed")?;
            return Ok(());
        }

        let idx = if ev.len > 0 {
            // 監視しているディレクトリ内の名前に関するイベント
            let Some(j) = specs.iter().position(|f| {
                f.parent_wd == ev.wd && f.name.as_bytes()[f.basename_start..] == ev.name[..]
            }) else {
                continue;
            };
            let deleting = ev.mask & libc::IN_DELETE != 0;
            let mut new_wd = -1;
            if !deleting {
                // 同じ inode なら既存の監視記述子が返る
                let (wd, err) = ino.add_watch(specs[j].name.as_bytes(), file_mask);
                new_wd = wd;
                if wd < 0 {
                    let e = err.expect("失敗した");
                    if is_resource_error(&e) {
                        out.error("inotify resources exhausted")?;
                        return Ok(());
                    }
                    // 壊れたシンボリックリンク等では ENOENT になる
                    let msg = format!(
                        "cannot watch {}: {}",
                        out.quoteaf(&specs[j].name),
                        io_error_message(&e)
                    );
                    out.error(msg)?;
                }
            }
            // 属性だけが変わった場合は偽になる
            let new_watch = !deleting && (specs[j].wd < 0 || new_wd != specs[j].wd);
            if new_watch {
                if specs[j].wd >= 0 {
                    ino.rm_watch(specs[j].wd);
                    hash_remove(&mut wd_to_spec, specs[j].wd);
                }
                specs[j].wd = new_wd;
                if new_wd == -1 {
                    continue;
                }
                // 移動されたファイルは移動元の監視記述子のままなので、対応表から外す
                if let Some(p) = hash_remove(&mut wd_to_spec, new_wd) {
                    if p != j {
                        if fl.mode == FollowMode::Name {
                            follow::recheck(out, &mut specs[p], false, fl)?;
                        }
                        specs[p].wd = -1;
                        if specs[p].file.is_some() {
                            specs[p].close();
                            specs[p].errnum = libc::EBADF;
                        }
                    }
                }
                wd_to_spec.entry(new_wd).or_insert(j);
            }
            if fl.mode == FollowMode::Name {
                follow::recheck(out, &mut specs[j], false, fl)?;
            }
            Some(j)
        } else {
            wd_to_spec.get(&ev.wd).copied()
        };
        let Some(i) = idx else {
            continue;
        };

        if ev.mask & (libc::IN_ATTRIB | libc::IN_DELETE | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF)
            != 0
        {
            // IN_MOVE_SELF (名前の付け替えで上書きされた) では、まだ監視対象の名前の
            // 一部かもしれないので監視を残す
            if ev.mask & libc::IN_DELETE_SELF != 0 {
                ino.rm_watch(specs[i].wd);
                hash_remove(&mut wd_to_spec, specs[i].wd);
            }
            // unlink でも st_nlink が減るので IN_ATTRIB が来る
            follow::recheck(out, &mut specs[i], false, fl)?;
            continue;
        }
        check_fspec(out, specs, i, &mut prev, fl)?;
    }
}

/// 対応表から監視記述子 `wd` を取り除き、対応していた添字を返す (GNU の `hash_remove`)。
fn hash_remove(map: &mut HashMap<i32, usize>, wd: i32) -> Option<usize> {
    map.remove(&wd)
}

/// inotify のイベントを待つ。`--pid` の場合は `-s` の間隔でプロセスの終了を調べる。
/// 出力先のパイプの読み手が終了したら `Err(Fatal::BrokenPipe)`。
fn wait_for_events(
    out: &mut Out,
    ino: &Inotify,
    fl: &Follow,
    writer_is_dead: &mut bool,
) -> Result<(), Fatal> {
    loop {
        let mut delay: libc::c_int = -1;
        if fl.pid != 0 {
            if *writer_is_dead {
                return Err(Fatal::Exit(0));
            }
            *writer_is_dead = sys::process_is_dead(fl.pid);
            if *writer_is_dead || fl.sleep_interval <= 0.0 {
                delay = 0;
            } else if fl.sleep_interval < f64::from(libc::c_int::MAX / 1000 - 1) {
                // ceil (sleep_interval * 1000)
                delay = (fl.sleep_interval * 1000.0).ceil() as libc::c_int;
            }
        }
        let mut pfd = [
            libc::pollfd {
                fd: ino.fd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: out.file().as_raw_fd(),
                events: 0,
                revents: 0,
            },
        ];
        let nfds = if fl.monitor_output { 2 } else { 1 };
        // SAFETY: 長さ nfds 以上の pollfd 配列を渡す。
        let r = unsafe { libc::poll(pfd.as_mut_ptr(), nfds, delay) };
        if r == 0 {
            continue;
        }
        if r < 0 {
            let e = io::Error::last_os_error();
            let msg = format!(
                "error waiting for inotify and output events: {}",
                io_error_message(&e)
            );
            out.error(msg)?;
            return Err(Fatal::Exit(1));
        }
        if pfd[1].revents != 0 {
            return Err(Fatal::BrokenPipe);
        }
        return Ok(());
    }
}

/// inotify を使えない条件か (GNU の main の判定)。
pub fn must_poll(specs: &[FileSpec], ok: bool, fl: &Follow) -> bool {
    let tailable_stdin = specs.iter().any(|f| !f.ignore && f.is_stdin());
    let any_remote = specs.iter().any(|f| f.file.is_some() && f.remote);
    let any_non_remote = specs.iter().any(|f| f.file.is_some() && !f.remote);
    let any_symlinks = specs.iter().any(|f| sys::is_symlink(f.path()));
    let any_non_regular_fifo = specs
        .iter()
        .any(|f| f.file.is_some() && f.kind != sys::Kind::Regular && f.kind != sys::Kind::Fifo);
    tailable_stdin
        || any_remote
        || !any_non_remote
        || any_symlinks
        || any_non_regular_fifo
        || (!ok && fl.mode == FollowMode::Descriptor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn components() {
        assert_eq!(last_component(b"a"), 0);
        assert_eq!(last_component(b"x/y/z"), 4);
        assert_eq!(last_component(b"/a"), 1);
        assert_eq!(last_component(b"a/b/"), 2);
        assert_eq!(dir_len(b"a"), 0);
        assert_eq!(dir_len(b"x/y/z"), 3);
        assert_eq!(dir_len(b"x//y"), 1);
        assert_eq!(dir_len(b"/a"), 1);
        assert_eq!(dir_len(b"//a"), 1);
    }

    #[test]
    fn parse_event_buffer() {
        let mut buf = Vec::new();
        for (wd, mask, name) in [(1i32, 2u32, &b""[..]), (3, 4, b"abc")] {
            let len = if name.is_empty() { 0 } else { 16 };
            buf.extend_from_slice(&wd.to_ne_bytes());
            buf.extend_from_slice(&mask.to_ne_bytes());
            buf.extend_from_slice(&0u32.to_ne_bytes());
            buf.extend_from_slice(&(len as u32).to_ne_bytes());
            let mut padded = name.to_vec();
            padded.resize(len, 0);
            buf.extend_from_slice(&padded);
        }
        let evs = parse_events(&buf);
        assert_eq!(evs.len(), 2);
        assert_eq!((evs[0].wd, evs[0].mask, evs[0].len), (1, 2, 0));
        assert_eq!(
            (evs[1].wd, evs[1].name.as_slice(), evs[1].len),
            (3, &b"abc"[..], 16)
        );
    }
}
