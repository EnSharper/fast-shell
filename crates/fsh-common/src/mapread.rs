//! ファイルの終わりまでを塊に分けて処理に渡す読み込み。ページキャッシュに載った大きい通常ファイルは
//! `mmap` で読む (x86・x86_64 の glibc の Linux だけ。他では常に `read`)。
//!
//! 行数や CRC のように計算が軽い処理では、`read` によるカーネルからのコピーが時間の大半を占める。
//! 写像すればコピーが無くなる。利用者は [`for_each_chunk`] を呼ぶだけでよく、結果・エラー・終了後の
//! ファイル位置は `read` を繰り返したときと同じになる。
//!
//! aarch64 を対象にしないのは、写像したデータを読むのに要る先読み ([`crate::bytes::prefetch_ahead`]) が
//! x86 にしか無く、速さも計測していないため。
//!
//! # 写像を使う条件
//!
//! 最初の 1 回は必ず `read` で読む。バッファが一杯になり、残りが 1 MiB 以上ある通常ファイル
//! だけを写像する。バッファより小さいファイルでは、`read` だけの場合とシステムコールも変わらない。
//! 次の場合は `read` のまま続ける。
//!
//! - 塊がページキャッシュに載っていない。`mmap` の先読みは `read` より遅いため。`mincore` と、塊の両端の
//!   1 バイトを `preadv2` の `RWF_NOWAIT` で読むことで確かめる。
//! - ファイルシステムが `RWF_NOWAIT` に対応していない (`EOPNOTSUPP`)。`/proc`・`/sys` のほか、tmpfs と
//!   overlayfs (Docker のコンテナの中の普通のファイル) も当たる。
//! - 写像か、その全体の読み込み (`MADV_POPULATE_READ`。Linux 5.14 以降) に失敗した。
//! - SIGBUS がブロックされている (最初に写像しようとしたスレッドのマスクを 1 度だけ調べる)。
//!
//! # ファイル位置の共有
//!
//! `(wc -l & wc -l) < f` のように、同じファイル位置を共有するプロセスが同時に読んでも、`read` と同じく
//! 同じ部分を重ねて読まない。塊を読む前に `lseek` の `SEEK_CUR` で位置を塊の長さだけ進め、返った位置から
//! 自分が読む範囲を決める (Linux では、記述子を共有する通常ファイルの `lseek` と `read` は、位置の更新まで
//! 互いに排他される)。確保した範囲は、写像できなければ `pread` で読み、終わりを越えた分は位置を戻す。
//!
//! 同時に読んでいる途中でファイルが伸びたり切り詰められたりした場合や、I/O エラーになった場合は、戻した
//! 位置と他のプロセスの範囲が食い違い、一部を読み落としたり重ねて読んだりすることがありうる。
//!
//! # 読んでいる途中の切り詰めと I/O エラー
//!
//! 写像したファイルが切り詰められたり、ページを読めなかったりすると、触れたときに SIGBUS が届く。
//! 何もしなければプロセスが終了するので、次のように `read` と同じ結果にする。
//!
//! 1. SIGBUS のハンドラが、障害の起きたページから写像の末尾までをゼロのページに置き換え、印を付けて戻る。
//! 2. 塊の処理を終えたら、印と、ファイルが塊の末尾より短くなっていないかを確かめる (末尾を含むページの
//!    途中で切り詰められた場合は SIGBUS にならず、切り詰めた後ろがゼロに見える)。
//! 3. どちらかに当たれば、呼び出し側の状態を塊の処理前の複製に戻し、塊の先頭から `pread` で読み直す。
//!    以後は `read` で読む。`pread` が I/O エラーになれば、そこで終わってエラーを返す (続きの `read` に
//!    見つけさせると、他のプロセスが位置を進めていたときに別の所を読んで成功してしまう)。
//!
//! 切り詰めの直後に、確かめる前に元の長さまで書き直された場合は検出できず、切り詰めた部分をゼロとして
//! 処理することがある (SIGBUS も起きていない場合)。`read` でも、書き換えの途中を読めば同じ範囲の内容になる。

use std::fs::File;
use std::io;

use crate::safeio::safe_read;

/// 写像で読んでよいか。
///
/// 写像が速いのは、計算が軽くコピーが律速の処理だけ。計算が律速の処理では、データをメモリーから
/// 直接読む分の待ちが増えるだけなので [`Mapping::Never`] を選ぶ。どちらにするかは計測して決める
/// (計算が中くらいの処理では [`crate::bytes::prefetch_ahead`] による先読みも要る)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mapping {
    /// 条件が合えば写像で読む (モジュールの説明を参照)。
    Allowed,
    /// 常に `read` で読む。
    Never,
}

/// `file` の現在位置から終わりまでを読み、塊ごとに `f` に渡す。読んだバイト数と、途中で起きた
/// エラーを返す (エラーの前に読めた分は `f` に渡してある)。
///
/// `f(state, data, eof)` は処理したバイト数を返す。塊の末尾で文字が切れている場合などは、その手前
/// までを処理済みとして返せば、残りは次の塊の先頭で改めて渡される。
///
/// - `eof` が真になるのは最後の 1 回だけで、`data` は残りの分 (空のこともある)。すべて処理すること。
///   エラーで終わる場合も同じく最後に 1 回呼ぶ。
/// - 残す分は `buf` より短くすること (進めなくなる)。
///
/// 塊の結果を捨てて読み直すことがあるため、`f` は `state` 以外の状態を変えてはならない。`state` は
/// 写像した塊ごとに複製する (1 MiB に 1 回なので、ハッシュの状態程度なら費用は無視できる)。
///
/// `data` は写像したファイルそのものの場合があり、処理の途中で他のプロセスが内容を変えうる。
/// `f` は、同じ位置を 2 度読んで値が違っても範囲外のアクセスなどが起きないようにする
/// (添字には検査を通すか、`u8` を 256 要素の表に使う。検査済みの `str` を作らない)。
///
/// # Panics
///
/// `buf` が空の場合。
pub fn for_each_chunk<S, F>(
    file: &mut File,
    buf: &mut [u8],
    mapping: Mapping,
    state: &mut S,
    mut f: F,
) -> (u64, io::Result<()>)
where
    S: Clone,
    F: FnMut(&mut S, &[u8], bool) -> usize,
{
    assert!(!buf.is_empty(), "読み込みのバッファが空");
    let mut carry = 0;
    let mut bytes = 0u64;
    let mut try_map = mapped::SUPPORTED && mapping == Mapping::Allowed;
    loop {
        let space = buf.len() - carry;
        let n = match safe_read(file, &mut buf[carry..]) {
            Ok(n) => n,
            Err(e) => {
                f(state, &buf[..carry], true);
                return (bytes, Err(e));
            }
        };
        bytes += n as u64;
        let avail = carry + n;
        let used = f(state, &buf[..avail], n == 0);
        if n == 0 {
            return (bytes, Ok(()));
        }
        buf.copy_within(used..avail, 0);
        carry = avail - used;
        debug_assert!(carry < buf.len(), "f が塊を処理しなかった");
        if n == space && std::mem::take(&mut try_map) {
            let (n, result) = mapped::run(file, buf, &mut carry, state, &mut f);
            bytes += n;
            if let Err(e) = result {
                f(state, &buf[..carry], true);
                return (bytes, Err(e));
            }
        }
    }
}

/// 写像に対応していないターゲット用 (`SUPPORTED` が偽なので呼ばれない)。
#[cfg(not(all(
    target_os = "linux",
    target_env = "gnu",
    any(target_arch = "x86", target_arch = "x86_64")
)))]
mod mapped {
    use std::fs::File;
    use std::io;

    pub(super) const SUPPORTED: bool = false;
    #[cfg(test)]
    pub(super) const MIN_MAPPED: u64 = u64::MAX;

    pub(super) fn run<S, F>(
        _: &mut File,
        _: &mut [u8],
        _: &mut usize,
        _: &mut S,
        _: &mut F,
    ) -> (u64, io::Result<()>) {
        (0, Ok(()))
    }
}

#[cfg(all(
    target_os = "linux",
    target_env = "gnu",
    any(target_arch = "x86", target_arch = "x86_64")
))]
mod mapped {
    use std::fs::File;
    use std::io::{self, Seek, SeekFrom};
    use std::ops::Range;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::FileExt;
    use std::ptr;
    use std::sync::atomic::{compiler_fence, AtomicBool, AtomicUsize, Ordering};
    use std::sync::OnceLock;

    /// このターゲットで写像を使うか。
    pub(super) const SUPPORTED: bool = true;

    /// 残りがこれ以上ある通常ファイルだけを写像する。
    pub(super) const MIN_MAPPED: u64 = 1024 * 1024;

    /// 1 回に写像する大きさ。
    ///
    /// 計測では 512 KiB 以上でほぼ同じ速さになり、256 KiB 以下では遅くなった。大きくしても速く
    /// ならず、32 ビットのアドレス空間と、切り詰められたときに読み直す量が増えるだけになる。
    const CHUNK: u64 = 1024 * 1024;

    /// 写像して読むのをやめ、残りを `read` に任せる長さ。
    const MIN_TAIL: u64 = 256 * 1024;

    /// 繰り越した分につなげて渡す長さ (写像した塊の先頭から複写する)。
    const BRIDGE: usize = 4096;

    /// 現在位置から、写像で読める所まで `f` に渡す。新たに読んだバイト数 (その分だけ位置を進める) と、
    /// 読み直しで起きたエラーを返す。
    ///
    /// `buf[..*carry]` は前の読み込みから繰り越した分で、続きとつなげて渡す。戻るときも同じ形で残す。
    /// エラーが無ければ、残りは
    /// 呼び出し側が `read` で読む。
    pub(super) fn run<S, F>(
        file: &mut File,
        buf: &mut [u8],
        carry: &mut usize,
        state: &mut S,
        f: &mut F,
    ) -> (u64, io::Result<()>)
    where
        S: Clone,
        F: FnMut(&mut S, &[u8], bool) -> usize,
    {
        let Ok(Some(meta)) = crate::regular_file_metadata(file) else {
            return (0, Ok(()));
        };
        let size = meta.len();
        let Ok(mut pos) = file.stream_position() else {
            return (0, Ok(()));
        };
        if size.saturating_sub(pos) < MIN_MAPPED {
            return (0, Ok(()));
        }
        let Some(region) = Region::acquire() else {
            return (0, Ok(()));
        };
        let mut bytes = 0u64;
        while size.saturating_sub(pos) >= MIN_TAIL {
            // 次の塊からはページの境界で始まるように、最初の塊を短くする
            let len = (CHUNK - pos % region.page as u64).min(size - pos);
            // 先に位置を進めて範囲を確保する。位置を共有する他のプロセスが間に読んでいれば、
            // `start` は `pos` より後ろになる
            let Ok(end) = file.seek(SeekFrom::Current(len as i64)) else {
                break;
            };
            let start = end - len;
            if process_mapped(file, &region, start..end, buf, carry, state, f).is_some() {
                bytes += len;
                pos = end;
                continue;
            }
            let (done, result) = process_read(file, start..end, buf, carry, state, f);
            bytes += done;
            if done < len {
                // 終わりを越えて確保した分と、エラーで読めなかった分を返す。他のプロセスが後ろを確保して
                // いても、それぞれが自分の分だけを戻すので、最後は終わりの位置に揃う。位置が負には
                // ならないので失敗しない
                let _ = file.seek(SeekFrom::Current(-((len - done) as i64)));
            }
            return (bytes, result);
        }
        (bytes, Ok(()))
    }

    /// 確保した `range` を写像して `f` に渡す。渡せなければ `None` を返し、`state`・`buf`・`carry` を
    /// 元のままにする。
    fn process_mapped<S, F>(
        file: &File,
        region: &Region,
        range: Range<u64>,
        buf: &mut [u8],
        carry: &mut usize,
        state: &mut S,
        f: &mut F,
    ) -> Option<()>
    where
        S: Clone,
        F: FnMut(&mut S, &[u8], bool) -> usize,
    {
        let map_start = range.start - range.start % region.page as u64;
        // CHUNK と 1 ページの和以下なので usize に収まる
        let map = region.map(file, map_start, (range.end - map_start) as usize)?;
        // `mincore` を先に調べる (is_cached は、穴のように待たずに読めるページを載せてしまう)
        let cached = map.last_page_resident()
            && is_cached(file, range.start)
            && is_cached(file, range.end - 1);
        // 単体テストでは、ファイルシステムやキャッシュの状態によらず写像の経路を通す
        if !(cached || cfg!(test)) || !map.populate() {
            return None;
        }
        #[cfg(test)]
        if BROKEN.get().is_some_and(|b| range.contains(&b)) {
            return None;
        }
        let saved_state = state.clone();
        let saved_carry = buf[..*carry].to_vec();
        // SAFETY: スライスはこの関数の中だけで使い、`map` はその間生きている。`map` は範囲の全体を写像して
        // いる (ファイルが短くなっても、SIGBUS のハンドラがゼロのページに置き換えるので読める)。
        // `&[u8]` は「借用中に中身が変わらない」ことを前提にするが、他のプロセスがファイルを
        // 書き換えればこの前提は破れ、Rust の規則の上では未定義動作になる。防ぐ手段は無いため、
        // 変わっても害が無いことで補う。渡す先 (wc・sum・cksum の処理) は、読んだ値を範囲の検査
        // 無しの添字・長さに使わず (`u8` で引く 256 要素の表を除く)、`str` も作らないので、
        // 起きるのは結果が書き換えの前後の混ざった値になることだけで、`read` の途中で書き換え
        // られた場合と同じ範囲に収まる。
        let data = unsafe { map.bytes((range.start - map_start) as usize) };
        feed(data, buf, carry, state, f);
        // `data` を読み終えてから印を確かめる (コンパイラに順序を入れ替えさせない)
        compiler_fence(Ordering::SeqCst);
        let shrunk = file.metadata().map_or(true, |m| m.len() < range.end);
        if shrunk || map.faulted() {
            *state = saved_state;
            *carry = saved_carry.len();
            buf[..*carry].copy_from_slice(&saved_carry);
            return None;
        }
        Some(())
    }

    /// `buf[..*carry]` に続くデータとして `data` を `f` に渡し、残った分を `buf` に繰り越す。
    fn feed<S, F>(data: &[u8], buf: &mut [u8], carry: &mut usize, state: &mut S, f: &mut F)
    where
        F: FnMut(&mut S, &[u8], bool) -> usize,
    {
        let mut rest = data;
        // 繰り越した分は `data` の先頭を複写してつなげる
        while *carry > 0 && !rest.is_empty() {
            let n = rest.len().min(BRIDGE).min(buf.len() - *carry);
            let avail = *carry + n;
            buf[*carry..avail].copy_from_slice(&rest[..n]);
            let used = f(state, &buf[..avail], false);
            if used >= *carry {
                // 残りはすべて `data` の中にある
                rest = &rest[used - *carry..];
                *carry = 0;
            } else {
                rest = &rest[n..];
                buf.copy_within(used..avail, 0);
                *carry = avail - used;
                assert!(*carry < buf.len(), "f が塊を処理しなかった");
            }
        }
        if !rest.is_empty() {
            let used = f(state, rest, false);
            let tail = &rest[used..];
            assert!(tail.len() < buf.len(), "f が塊を処理しなかった");
            buf[..tail.len()].copy_from_slice(tail);
            *carry = tail.len();
        }
    }

    /// 確保した `range` を `pread` で読んで `f` に渡し、読んだバイト数と起きたエラーを返す。終わりに達したら
    /// そこでやめる。
    fn process_read<S, F>(
        file: &File,
        range: Range<u64>,
        buf: &mut [u8],
        carry: &mut usize,
        state: &mut S,
        f: &mut F,
    ) -> (u64, io::Result<()>)
    where
        F: FnMut(&mut S, &[u8], bool) -> usize,
    {
        let mut at = range.start;
        while at < range.end {
            // CHUNK 以下なので usize に収まる
            let space = (buf.len() - *carry).min((range.end - at) as usize);
            let n = match pread(file, &mut buf[*carry..*carry + space], at) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return (at - range.start, Err(e)),
            };
            at += n as u64;
            let avail = *carry + n;
            let used = f(state, &buf[..avail], false);
            buf.copy_within(used..avail, 0);
            *carry = avail - used;
            assert!(*carry < buf.len(), "f が塊を処理しなかった");
        }
        (at - range.start, Ok(()))
    }

    /// `pread` を 1 回行う。
    fn pread(file: &File, buf: &mut [u8], at: u64) -> io::Result<usize> {
        #[cfg(test)]
        if let Some(broken) = BROKEN.get() {
            if at == broken {
                return Err(io::Error::from_raw_os_error(libc::EIO));
            }
            let len = buf.len().min((broken - at.min(broken)) as usize);
            return file.read_at(&mut buf[..len], at);
        }
        file.read_at(buf, at)
    }

    #[cfg(test)]
    thread_local! {
        /// 単体テストで、この位置のバイトを読めなくする (写像と `pread` だけに効き、`read` は成功する)。
        pub(super) static BROKEN: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    }

    /// `offset` のバイトがページキャッシュにあり、待たずに読めるか。
    ///
    /// [`Mapping::last_page_resident`] だけでは分からないファイルのために調べる。
    fn is_cached(file: &File, offset: u64) -> bool {
        let Ok(offset) = libc::off64_t::try_from(offset) else {
            return false;
        };
        let mut byte = 0u8;
        let iov = libc::iovec {
            iov_base: ptr::from_mut(&mut byte).cast(),
            iov_len: 1,
        };
        // SAFETY: `iov` は 1 バイトの `byte` を指し、どちらも呼び出しの間生きている。
        let n = unsafe { libc::preadv64v2(file.as_raw_fd(), &iov, 1, offset, libc::RWF_NOWAIT) };
        n == 1
    }

    /// 今の写像の先頭 ([`LEN`] が 0 でない間だけ意味を持つ)。
    static START: AtomicUsize = AtomicUsize::new(0);
    /// 今の写像の長さ (ページ単位に切り上げたもの)。写像が無ければ 0。
    static LEN: AtomicUsize = AtomicUsize::new(0);
    /// 今の写像の一部をゼロのページに置き換えたか。
    static FAULTED: AtomicBool = AtomicBool::new(false);
    /// [`Region`] が存在するか (ハンドラが扱える写像は、プロセスに 1 つだけ)。
    static BUSY: AtomicBool = AtomicBool::new(false);
    /// ページの大きさ。ハンドラから参照する。
    static PAGE: AtomicUsize = AtomicUsize::new(0);
    /// ハンドラを登録する前の SIGBUS の扱い。
    static OLD: OnceLock<libc::sigaction> = OnceLock::new();

    /// SIGBUS から守られた写像を作る権利。同時に 1 つだけ存在する。
    struct Region {
        page: usize,
    }

    impl Region {
        /// 必要ならハンドラを登録する (プロセスで 1 回だけ)。他のスレッドが使っているか、SIGBUS を
        /// 扱えなければ `None`。
        fn acquire() -> Option<Region> {
            if BUSY.swap(true, Ordering::Acquire) {
                return None;
            }
            // 以後は `None` を返すときも drop で BUSY が戻る
            let mut region = Region { page: 0 };
            region.page = install()?;
            Some(region)
        }

        /// `file` の `offset` (ページの倍数) から `len` バイト (1 以上) を写像する。
        fn map(&self, file: &File, offset: u64, len: usize) -> Option<Mapping<'_>> {
            let offset = libc::off64_t::try_from(offset).ok()?;
            // SAFETY: 番地をカーネルに選ばせる新しい写像なので、既存のメモリには影響しない。
            // fd は `file` が所有している。
            let addr = unsafe {
                libc::mmap64(
                    ptr::null_mut(),
                    len,
                    libc::PROT_READ,
                    libc::MAP_PRIVATE,
                    file.as_raw_fd(),
                    offset,
                )
            };
            if addr == libc::MAP_FAILED {
                return None;
            }
            FAULTED.store(false, Ordering::Relaxed);
            START.store(addr as usize, Ordering::Relaxed);
            LEN.store(len.next_multiple_of(self.page), Ordering::Relaxed);
            // 登録が済んでから写像に触れる
            compiler_fence(Ordering::SeqCst);
            Some(Mapping {
                addr: addr.cast(),
                len,
                region: self,
            })
        }
    }

    impl Drop for Region {
        fn drop(&mut self) {
            BUSY.store(false, Ordering::Release);
        }
    }

    /// ファイルの写像。drop で解除する。
    struct Mapping<'a> {
        addr: *const u8,
        len: usize,
        region: &'a Region,
    }

    impl Mapping<'_> {
        /// 最後のページがページキャッシュにあるか (読み込みは起こさない)。
        ///
        /// 所有者でなく書き込みもできないファイルでは、カーネルは常に「ある」と答える。
        fn last_page_resident(&self) -> bool {
            let last = (self.len - 1) & !(self.region.page - 1);
            let mut resident = 0u8;
            // SAFETY: `last` は写像の中のページの先頭で、結果は 1 ページにつき 1 バイトだけ書かれる。
            let r = unsafe {
                libc::mincore(
                    self.addr.add(last).cast_mut().cast(),
                    self.len - last,
                    &mut resident,
                )
            };
            r == 0 && resident & 1 != 0
        }

        /// 全体を先に読み込んで写像し、できたかを返す。
        ///
        /// ページキャッシュが小さい単位 (folio) に分かれていると、触れるたびに起きる障害の費用で
        /// `read` より遅くなるため。`mmap` の `MAP_POPULATE` は使わない。I/O エラーになるファイルで、
        /// カーネル (6.18 で確認) がエラーを返さずに同じ読み込みを繰り返し、戻ってこなくなるため。
        /// `MADV_POPULATE_READ` はエラーを返す (5.14 より前のカーネルでは常に失敗する)。
        fn populate(&self) -> bool {
            // SAFETY: 自分の写像の範囲で、読み込みの障害を先に起こしておくだけ。
            unsafe {
                libc::madvise(
                    self.addr.cast_mut().cast(),
                    self.len,
                    libc::MADV_POPULATE_READ,
                ) == 0
            }
        }

        /// 写像の `from` バイト目以降。
        ///
        /// # Safety
        ///
        /// 返したスライスを使う間に、写像したファイルが書き換えられても問題が無いこと
        /// (`&[u8]` の前提は保証できない。[`process_mapped`] のコメントを参照)。
        unsafe fn bytes(&self, from: usize) -> &[u8] {
            // SAFETY: `addr` から `len` バイトは、`self` が生きている間は読めるように写像されている
            // (読めなくなったページはハンドラが置き換える)。中身が変わりうることは呼び出し側が引き受ける。
            let all = unsafe { std::slice::from_raw_parts(self.addr, self.len) };
            &all[from..]
        }

        /// 一部でも読めず、ゼロのページに置き換えたか。
        fn faulted(&self) -> bool {
            FAULTED.load(Ordering::Relaxed)
        }
    }

    impl Drop for Mapping<'_> {
        fn drop(&mut self) {
            // 解除した後の番地を、ハンドラが自分の写像と見なさないようにする
            compiler_fence(Ordering::SeqCst);
            LEN.store(0, Ordering::Relaxed);
            compiler_fence(Ordering::SeqCst);
            // SAFETY: `Region::map` が作った写像で、これを指すスライスは `self` の借用なので残っていない。
            unsafe { libc::munmap(self.addr.cast_mut().cast(), self.len) };
        }
    }

    /// SIGBUS のハンドラを登録し、ページの大きさを返す。使えなければ `None`。2 回目以降は最初の結果を返す。
    ///
    /// SIGBUS がブロックされているかは、最初に呼んだスレッドのマスクだけで判断する。後からブロックしたり、
    /// 別のスレッドでブロックしたりしている場合は守れない (利用するコマンドはどれも 1 スレッドで、
    /// マスクも変えない)。
    fn install() -> Option<usize> {
        static RESULT: OnceLock<Option<usize>> = OnceLock::new();
        *RESULT.get_or_init(|| {
            // SAFETY: 整数の設定値を返すだけの関数。
            let page = usize::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).ok()?;
            if !page.is_power_of_two() {
                return None;
            }
            PAGE.store(page, Ordering::Relaxed);
            // SAFETY: どの構造体も整数・ポインター・`Option` の関数ポインターだけで、全ビット 0 は正しい値。
            // 各関数には、その有効なポインターか、変更しないことを示す NULL を渡す。
            unsafe {
                // SIGBUS がブロックされていると、ハンドラは呼ばれずにプロセスが終了する。ブロックは
                // 起動した側の設定なので解除しない
                let mut mask: libc::sigset_t = std::mem::zeroed();
                if libc::pthread_sigmask(libc::SIG_SETMASK, ptr::null(), &mut mask) != 0
                    || libc::sigismember(&mask, libc::SIGBUS) != 0
                {
                    return None;
                }
                // 登録した直後に届いても元の扱いが分かるよう、先に記録する
                let mut old: libc::sigaction = std::mem::zeroed();
                if libc::sigaction(libc::SIGBUS, ptr::null(), &mut old) != 0 {
                    return None;
                }
                OLD.get_or_init(|| old);
                let mut act: libc::sigaction = std::mem::zeroed();
                let handler: extern "C" fn(libc::c_int, *mut libc::siginfo_t, *mut libc::c_void) =
                    on_sigbus;
                act.sa_sigaction = handler as libc::sighandler_t;
                act.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART;
                libc::sigemptyset(&mut act.sa_mask);
                if libc::sigaction(libc::SIGBUS, &act, ptr::null_mut()) != 0 {
                    return None;
                }
            }
            Some(page)
        })
    }

    /// SIGBUS のハンドラ。今の写像で起きた障害なら、そのページから末尾までをゼロのページに置き換えて
    /// 戻る (中断した読み込みがやり直される)。それ以外は、登録する前の扱いに任せる。
    ///
    /// 非同期シグナル安全な処理だけを行う (アトミック変数と、システムコールを呼ぶだけの libc の関数)。
    extern "C" fn on_sigbus(
        sig: libc::c_int,
        info: *mut libc::siginfo_t,
        _context: *mut libc::c_void,
    ) {
        // SAFETY: SA_SIGINFO で登録したので、カーネルが有効な siginfo_t を渡す。
        let code = unsafe { (*info).si_code };
        // メモリーの障害はカーネルが正の番号を付ける (kill などで送られたものは 0 以下)
        if code > 0 {
            // SAFETY: 同上。障害で届いた SIGBUS では si_addr が有効。
            let addr = unsafe { (*info).si_addr() } as usize;
            if replace_with_zeros(addr) {
                return;
            }
        }
        let Some(old) = OLD.get() else { return };
        if code <= 0 && old.sa_sigaction == libc::SIG_IGN {
            // 無視する設定で送られてきた。自分の写像を守るためにハンドラは残す
            return;
        }
        // SAFETY: `old` は `sigaction` で得た元の設定。障害なら、戻った後に同じ命令がもう一度
        // 障害を起こし、元の扱いになる。送られたものは自分に送り直す (ハンドラの実行中は
        // ブロックされていて、戻った後に届く)。
        unsafe {
            libc::sigaction(sig, old, ptr::null_mut());
            if code <= 0 {
                libc::raise(sig);
            }
        }
    }

    /// `addr` が今の写像の中なら、そのページから写像の末尾までをゼロのページに置き換える。
    fn replace_with_zeros(addr: usize) -> bool {
        let start = START.load(Ordering::Relaxed);
        let len = LEN.load(Ordering::Relaxed);
        if addr.wrapping_sub(start) >= len {
            return false;
        }
        let from = addr & !(PAGE.load(Ordering::Relaxed) - 1);
        // SAFETY: `from..start + len` は今の写像の中のページ (写像はページの倍数に切り上げた長さを
        // 占める) で、他のメモリには影響しない。読み込み専用の写像なので失われる書き込みも無い。
        // `mmap` が変えうる errno は、中断した処理のために元に戻す。
        unsafe {
            let errno = libc::__errno_location();
            let saved = *errno;
            let p = libc::mmap(
                from as *mut libc::c_void,
                start + len - from,
                libc::PROT_READ,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_FIXED,
                -1,
                0,
            );
            *errno = saved;
            if p == libc::MAP_FAILED {
                return false;
            }
        }
        FAULTED.store(true, Ordering::Relaxed);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Seek, SeekFrom, Write};
    use std::path::PathBuf;
    use std::sync::{Mutex, MutexGuard, PoisonError};

    const MIB: usize = 1024 * 1024;
    const BUF: usize = 64 * 1024;
    /// この環境で写像を使えるか (対応するターゲットでも、古いカーネルや qemu では使えない)。
    fn maps() -> bool {
        #[cfg(target_os = "linux")]
        {
            // SAFETY: 長さ 0 の範囲への助言。対応していれば何もせずに成功し、無ければ EINVAL になる。
            let populate =
                unsafe { libc::madvise(std::ptr::null_mut(), 0, libc::MADV_POPULATE_READ) } == 0;
            mapped::SUPPORTED && populate
        }
        #[cfg(not(target_os = "linux"))]
        mapped::SUPPORTED
    }

    /// 写像はプロセスで同時に 1 つなので、必ず写像の経路を通るようにテストを 1 つずつ実行する。
    fn serial() -> MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock().unwrap_or_else(PoisonError::into_inner)
    }

    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str, data: &[u8]) -> Temp {
            let path =
                std::env::temp_dir().join(format!("fsh-mapread-{}-{name}", std::process::id()));
            std::fs::write(&path, data).unwrap();
            Temp(path)
        }

        fn open(&self) -> File {
            File::open(&self.0).unwrap()
        }

        fn set_len(&self, len: usize) {
            let f = File::options().write(true).open(&self.0).unwrap();
            f.set_len(len as u64).unwrap();
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn pattern(len: usize) -> Vec<u8> {
        (0..len as u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
            .collect()
    }

    /// 終わりまで読み、渡されたデータをつないだものと、写像された塊の数を返す。バイト数と終了後の
    /// 位置も確かめる。`hook(n)` は `n` 番目 (0 から) の写像された塊を読む前に呼ぶ。
    fn collect(
        file: &mut File,
        mapping: Mapping,
        leave: usize,
        mut hook: impl FnMut(usize),
    ) -> (Vec<u8>, usize) {
        let start = file.stream_position().unwrap();
        let mut buf = vec![0; BUF];
        let mut out = Vec::new();
        let mut mapped = 0;
        let (bytes, result) =
            for_each_chunk(file, &mut buf, mapping, &mut out, |out, data, eof| {
                if data.len() > BUF {
                    hook(mapped);
                    mapped += 1;
                }
                let used = if eof {
                    data.len()
                } else {
                    data.len().saturating_sub(leave)
                };
                out.extend_from_slice(&data[..used]);
                used
            });
        result.unwrap();
        assert_eq!(bytes, out.len() as u64);
        assert_eq!(file.stream_position().unwrap(), start + bytes);
        (out, mapped)
    }

    #[test]
    fn same_as_read() {
        let _serial = serial();
        let data = pattern(3 * MIB + 12_345);
        for len in [
            0,
            1,
            BUF - 1,
            BUF,
            BUF + 1,
            MIB + BUF - 1,
            MIB + BUF,
            2 * MIB,
            3 * MIB,
            data.len(),
        ] {
            let temp = Temp::new("same", &data[..len]);
            for start in [0, 5, 4096, 4097, 70_000] {
                for leave in [0, 3] {
                    let mut file = temp.open();
                    file.seek(SeekFrom::Start(start as u64)).unwrap();
                    let (out, mapped) = collect(&mut file, Mapping::Allowed, leave, |_| {});
                    let expected = data[..len].get(start..).unwrap_or_default();
                    assert!(out == expected, "len={len} start={start} leave={leave}");
                    let remaining = len.saturating_sub(start + BUF);
                    let should_map = maps() && remaining as u64 >= mapped::MIN_MAPPED;
                    assert_eq!(mapped > 0, should_map, "len={len} start={start}");
                }
            }
        }
    }

    #[test]
    fn never_maps_when_told() {
        let data = pattern(2 * MIB);
        let temp = Temp::new("never", &data);
        let (out, mapped) = collect(&mut temp.open(), Mapping::Never, 0, |_| {});
        assert!(out == data);
        assert_eq!(mapped, 0);
    }

    /// 写像された塊を読む直前に切り詰めても、`read` と同じく短くなったファイルの結果になる。
    #[test]
    fn truncated_while_mapped() {
        let _serial = serial();
        let data = pattern(4 * MIB);
        // 塊の先頭、ページの途中、塊の最後のページの途中 (SIGBUS にならない)、前の塊の中
        for keep in [
            BUF + MIB,
            BUF + MIB + 100_001,
            BUF + 2 * MIB - 10,
            BUF + 5000,
            0,
        ] {
            let temp = Temp::new("trunc", &data);
            let (out, mapped) = collect(&mut temp.open(), Mapping::Allowed, 0, |n| {
                if n == 1 {
                    temp.set_len(keep);
                }
            });
            if maps() {
                assert!(mapped >= 2);
                // 切り詰める前に処理を終えた分 (最初の読み込みと 1 つ目の塊) は残る
                let expected = &data[..keep.max(BUF + MIB)];
                assert_eq!(out.len(), expected.len(), "keep={keep}");
                assert!(out == expected, "keep={keep}");
            }
        }
    }

    /// 1 度切り詰められた後も、次のファイルでは写像を使える。
    #[test]
    fn maps_again_after_truncation() {
        let _serial = serial();
        let data = pattern(2 * MIB);
        for _ in 0..3 {
            let temp = Temp::new("again", &data);
            let (out, _) = collect(&mut temp.open(), Mapping::Allowed, 0, |_| {
                temp.set_len(BUF + 1);
            });
            if maps() {
                assert!(out == data[..BUF + 1]);
            }
            let temp = Temp::new("again", &data);
            let (out, mapped) = collect(&mut temp.open(), Mapping::Allowed, 0, |_| {});
            assert!(out == data);
            assert_eq!(mapped > 0, maps());
        }
    }

    /// 位置を共有する複製が写像の途中で読んでも、同じ部分を重ねて渡さず、取りこぼしもしない。
    #[test]
    fn shared_position_is_not_read_twice() {
        let _serial = serial();
        let data = pattern(5 * MIB + 77);
        let temp = Temp::new("shared", &data);
        for (leave, other) in [(0, 10), (3, 4096), (3, 70_001), (0, 2 * MIB), (3, 5 * MIB)] {
            let mut file = temp.open();
            let mut shared = file.try_clone().unwrap();
            let mut buf = vec![0; BUF];
            let mut state = Vec::new();
            let mut others = vec![0; other];
            let mut taken = 0..0;
            let (bytes, result) = for_each_chunk(
                &mut file,
                &mut buf,
                Mapping::Allowed,
                &mut state,
                |out, d, eof| {
                    if d.len() > BUF && taken.is_empty() {
                        let n = crate::safeio::full_read(&mut shared, &mut others).0;
                        let end = shared.stream_position().unwrap() as usize;
                        taken = end - n..end;
                    }
                    let used = if eof {
                        d.len()
                    } else {
                        d.len() - leave.min(d.len())
                    };
                    out.extend_from_slice(&d[..used]);
                    used
                },
            );
            result.unwrap();
            assert_eq!(bytes, state.len() as u64);
            assert_eq!(file.stream_position().unwrap(), data.len() as u64);
            assert_eq!(!taken.is_empty(), maps());
            assert!(others[..taken.len()] == data[taken.clone()]);
            // 自分が受け取ったのは、他方が読んだ範囲を除いた全体
            let expected = [&data[..taken.start], &data[taken.end..]].concat();
            assert!(state == expected, "leave={leave} other={other}");
        }
    }

    /// 確保した範囲で起きた I/O エラーは、続きの `read` が成功する場合でも必ず返す。
    #[cfg(all(
        target_os = "linux",
        target_env = "gnu",
        any(target_arch = "x86", target_arch = "x86_64")
    ))]
    #[test]
    fn error_in_claimed_range_is_reported() {
        let _serial = serial();
        let data = pattern(4 * MIB);
        let temp = Temp::new("eio", &data);
        for (broken, leave) in [(BUF, 3), (BUF + 100_000, 0), (2 * MIB + 5, 3)] {
            let mut file = temp.open();
            let mut buf = vec![0; BUF];
            let mut state = (Vec::new(), 0);
            mapped::BROKEN.set(Some(broken as u64));
            let (bytes, result) = for_each_chunk(
                &mut file,
                &mut buf,
                Mapping::Allowed,
                &mut state,
                |(out, eofs), d, eof| {
                    *eofs += u32::from(eof);
                    let used = if eof {
                        d.len()
                    } else {
                        d.len().saturating_sub(leave)
                    };
                    out.extend_from_slice(&d[..used]);
                    used
                },
            );
            mapped::BROKEN.set(None);
            assert_eq!(result.unwrap_err().raw_os_error(), Some(libc::EIO));
            // エラーの手前までは、繰り越した分も含めて渡し終え、位置もそこで止まる
            assert_eq!(bytes, broken as u64);
            assert!(state.0 == data[..broken], "broken={broken}");
            assert_eq!(state.1, 1);
            assert_eq!(file.stream_position().unwrap(), broken as u64);
        }
    }

    #[test]
    fn appended_while_mapped() {
        let _serial = serial();
        let data = pattern(3 * MIB);
        let temp = Temp::new("append", &data);
        let extra = pattern(BUF + 7);
        let (out, mapped) = collect(&mut temp.open(), Mapping::Allowed, 0, |n| {
            if n == 0 {
                let mut f = File::options().append(true).open(&temp.0).unwrap();
                f.write_all(&extra).unwrap();
            }
        });
        if mapped > 0 {
            assert!(out == [data, extra].concat());
        }
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_inputs_report_read_error() {
        let mut buf = vec![0; BUF];
        let temp = Temp::new("wronly", &pattern(2 * MIB));
        let mut file = File::options().write(true).open(&temp.0).unwrap();
        let mut calls = 0;
        let (bytes, result) = for_each_chunk(
            &mut file,
            &mut buf,
            Mapping::Allowed,
            &mut calls,
            |c, d, eof| {
                assert!(eof);
                *c += 1;
                d.len()
            },
        );
        assert_eq!((bytes, calls), (0, 1));
        assert_eq!(result.unwrap_err().raw_os_error(), Some(libc::EBADF));
    }
}
