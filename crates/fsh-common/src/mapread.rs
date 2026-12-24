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
//! - ファイルシステムが `RWF_NOWAIT` に対応していない (`EOPNOTSUPP`)。`/proc`・`/sys` のほか、tmpfs も
//!   当たる。overlayfs も対応していないが、次の節のとおり別に扱う。
//! - 写像か、その全体の読み込み (`MADV_POPULATE_READ`。Linux 5.14 以降) に失敗した。
//! - SIGBUS がブロックされている (最初に写像しようとしたスレッドのマスクを 1 度だけ調べる)。
//!
//! # overlayfs
//!
//! overlayfs (Docker のコンテナの中の普通のファイル) では、下の層のファイルを読み取り用に開いた後で他の
//! プロセスが書き換えると、上の層への複製 (copy-up) が起きる。その後、開いてあった記述子の `read` は
//! 新しい内容を返すが、`mmap` は複製の前のファイルを写像して古い内容を返す (カーネルの文書の overlayfs の
//! "Non-standard behavior")。大きさが同じ書き換えなら切り詰めの検査にも掛からない。渡された記述子が
//! いつ開かれたかも、どちらの層のファイルかも分からない。
//!
//! そこで overlayfs では、塊ごとに `/proc/self/fd` から同じファイルを開き直し、その記述子を写像する。
//! 開く前に終わった書き込みは、開いた後の写像から必ず見えるので、塊の内容は「開き直した時点より後に
//! `read` で読んだもの」になる。開き直した後に copy-up が起きれば、その塊には開き直した時点の内容が残るが、
//! これはその時点で塊の全体を `read` した場合と同じ結果で、次の塊からは新しい内容になる。この議論は、
//! どのファイルシステムにも要る「書き込みが終わった後に開けば新しい内容が見える」ことだけに基づき、
//! copy-up の検出にも、カーネルの版ごとの実装にも頼らない。
//!
//! 開き直せなければ (`/proc` が無い、別のユーザーから渡されて権限が無いなど) `read` で読む。
//!
//! POSIX のロック (`fcntl` の `F_SETLK`) は、プロセスが同じファイルの記述子をどれか 1 つでも閉じると
//! すべて外れる。ロックを取ってから `exec wc -l <&3` のように起動された場合に、開き直した記述子を閉じて
//! ロックを外さないよう、ファイルに何かのロックが掛かっていれば、開き直さずに `read` で読む
//! (`has_no_locks`)。利用するコマンドは自分ではロックを取らないので、最初に 1 回だけ調べる。`flock` と
//! OFD のロックは、開いたもの (open file description) ごとなので影響を受けない。
//!
//! ページキャッシュに載っているかは `mincore` だけで、塊の全体を調べる。両端だけでは、上の層が tmpfs の
//! 穴あきのファイルで、`MADV_POPULATE_READ` が穴に実際のページを割り当ててしまう (`read` では割り当て
//! ない)。`mincore` は、所有者でも書き込みもできないファイルでは常に「ある」と答えるので、その場合も
//! `read` で読む (`mincore_is_truthful`)。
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

use crate::pipegrow::PipeGrow;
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
    // パイプから大きな読み込みが続いたら、容量を広げる
    let mut grow = PipeGrow::default();
    loop {
        let space = buf.len() - carry;
        let n = match safe_read(file, &mut buf[carry..]) {
            Ok(n) => n,
            Err(e) => {
                f(state, &buf[..carry], true);
                return (bytes, Err(e));
            }
        };
        grow.after_read(file, n);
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

#[cfg(test)]
thread_local! {
    /// 単体テストで、どのファイルも overlayfs にあるものとして (塊ごとに開き直して) 写像する。
    static AS_OVERLAY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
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
    use std::fs::{File, Metadata};
    use std::io::{self, Seek, SeekFrom};
    use std::ops::Range;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt};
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
    /// エラーが無ければ、残りは呼び出し側が `read` で読む。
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
        let mut file: &File = file;
        let Ok(mut pos) = file.stream_position() else {
            return (0, Ok(()));
        };
        if size.saturating_sub(pos) < MIN_MAPPED {
            return (0, Ok(()));
        }
        let Some(region) = Region::acquire() else {
            return (0, Ok(()));
        };
        let Some(source) = Source::new(file, &meta, &region) else {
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
            if process_mapped(&source, &region, start..end, buf, carry, state, f).is_some() {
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

    /// 写像するファイルと、その写像のしかた。
    struct Source<'a> {
        file: &'a File,
        /// overlayfs のファイルなら、その装置番号と inode 番号。塊ごとに開き直して写像する。
        overlay: Option<(u64, u64)>,
    }

    impl<'a> Source<'a> {
        /// 写像してよいファイルでなければ `None`。
        fn new(file: &'a File, meta: &Metadata, region: &Region) -> Option<Source<'a>> {
            // `RWF_NOWAIT` が使えるかでは見分けない (overlayfs が対応しても、古い内容の写像を使わないように)
            let overlay = is_overlay(file)?;
            #[cfg(test)]
            let overlay = overlay || super::AS_OVERLAY.get();
            // 開き直した記述子を閉じる前に調べる
            if overlay && !has_no_locks(file) {
                return None;
            }
            // 単体テストでは、写像の経路を必ず通す (process_mapped の `cached` と同じ)
            if overlay && !cfg!(test) && !region.mincore_is_truthful(file, meta.len()) {
                return None;
            }
            Some(Source {
                file,
                overlay: overlay.then(|| (meta.dev(), meta.ino())),
            })
        }

        /// `offset` (ページの倍数) から `len` バイト (1 以上) を写像する。
        ///
        /// overlayfs では、写像が今の内容になるように開き直したものを写像する (モジュールの説明を参照)。
        /// 開いた記述子は写像した後は要らないので、すぐに閉じる。
        fn map<'r>(&self, region: &'r Region, offset: u64, len: usize) -> Option<Mapping<'r>> {
            match self.overlay {
                None => region.map(self.file, offset, len),
                Some(id) => region.map(&reopen(self.file, id)?, offset, len),
            }
        }

        /// `range` を写した `map` がページキャッシュに載っているか。
        ///
        /// overlayfs では全体を、他では両端だけを調べる (モジュールの説明を参照)。
        fn is_cached(&self, map: &Mapping<'_>, range: &Range<u64>) -> bool {
            match self.overlay {
                // `mincore` を先に調べる (`can_read_now` は、穴のように待たずに読めるページを載せてしまう)
                None => {
                    map.is_resident_from(map.len - 1)
                        && can_read_now(self.file, range.start)
                        && can_read_now(self.file, range.end - 1)
                }
                Some(_) => map.is_resident_from(0),
            }
        }
    }

    /// `file` が overlayfs にあるか。分からなければ `None`。
    fn is_overlay(file: &File) -> Option<bool> {
        // SAFETY: 整数だけの構造体なので、全ビット 0 は正しい値。
        let mut st: libc::statfs64 = unsafe { std::mem::zeroed() };
        // SAFETY: fd は `file` が所有し、`st` は書き込める有効な構造体。
        let r = unsafe { libc::fstatfs64(file.as_raw_fd(), &mut st) };
        (r == 0).then_some(st.f_type == libc::OVERLAYFS_SUPER_MAGIC)
    }

    /// `file` にロック (POSIX・OFD) が掛かっていないか。分からなければ偽。
    ///
    /// 自分のプロセスの POSIX のロックは `F_GETLK` では分からない (競合しないため)。`F_OFD_GETLK` は、開いた
    /// ものを持ち主として調べるので、自分のプロセスのものも競合として返る。他のプロセスのロックも返るが、
    /// 区別せずに `read` で読む。
    pub(super) fn has_no_locks(file: &File) -> bool {
        // glibc の `fcntl` は、32 ビットでの F_OFD_GETLK の構造体の扱いが版によって違うため、直接呼ぶ
        #[cfg(target_arch = "x86")]
        const SYS_FCNTL: libc::c_long = libc::SYS_fcntl64;
        #[cfg(target_arch = "x86_64")]
        const SYS_FCNTL: libc::c_long = libc::SYS_fcntl;
        // SAFETY: 整数だけの構造体なので、全ビット 0 は正しい値 (先頭から終わりまでの全体を表す)。
        let mut lock: libc::flock64 = unsafe { std::mem::zeroed() };
        lock.l_type = libc::F_WRLCK as libc::c_short;
        lock.l_whence = libc::SEEK_SET as libc::c_short;
        // SAFETY: fd は `file` が所有し、`lock` は書き込める有効な構造体。調べるだけで、ロックは変えない。
        let r = unsafe {
            libc::syscall(
                SYS_FCNTL,
                file.as_raw_fd(),
                libc::F_OFD_GETLK,
                ptr::from_mut(&mut lock),
            )
        };
        r == 0 && lock.l_type == libc::F_UNLCK as libc::c_short
    }

    /// `file` と同じファイルを、読み込み用に新しく開く。同じもの (`id` は装置番号と inode 番号) を開けた
    /// と確かめられなければ `None`。
    ///
    /// 名前ではなく記述子からたどるので、削除や改名の後でも同じファイルになる。確かめるのは、`/proc` に
    /// 別のものが置かれていた場合のため。
    pub(super) fn reopen(file: &File, id: (u64, u64)) -> Option<File> {
        let new = File::options()
            .read(true)
            // `/proc` に置かれた別のものが FIFO や端末でも、待ったり制御端末にしたりしない
            .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
            .open(format!("/proc/self/fd/{}", file.as_raw_fd()))
            .ok()?;
        let meta = new.metadata().ok()?;
        (meta.is_file() && (meta.dev(), meta.ino()) == id).then_some(new)
    }

    /// 確保した `range` を写像して `f` に渡す。渡せなければ `None` を返し、`state`・`buf`・`carry` を
    /// 元のままにする。
    fn process_mapped<S, F>(
        source: &Source<'_>,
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
        let map = source.map(region, map_start, (range.end - map_start) as usize)?;
        let cached = source.is_cached(&map, &range);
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
        let shrunk = source.file.metadata().map_or(true, |m| m.len() < range.end);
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
    /// [`Mapping::is_resident_from`] だけでは分からないファイルのために調べる。
    fn can_read_now(file: &File, offset: u64) -> bool {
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
    pub(super) struct Region {
        page: usize,
    }

    impl Region {
        /// 必要ならハンドラを登録する (プロセスで 1 回だけ)。他のスレッドが使っているか、SIGBUS を
        /// 扱えなければ `None`。
        pub(super) fn acquire() -> Option<Region> {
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

    impl Region {
        /// `file` (長さは `size`) の写像について、`mincore` が本当のことを答えるか。
        ///
        /// ファイルの終わりより後ろはページキャッシュに載りえないので、それを「ある」と答えるかどうかで
        /// 見分ける。権限の条件をここで再現せずに済み、常に「ある」と答える環境も除ける。間違えても
        /// 遅くなるだけで、結果は変わらない。
        pub(super) fn mincore_is_truthful(&self, file: &File, size: u64) -> bool {
            size.checked_next_multiple_of(self.page as u64)
                .and_then(|end| self.map(file, end, self.page))
                .is_some_and(|map| !map.is_resident_from(0))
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
        /// `from` バイト目 (写像の長さより小さいこと) を含むページから最後までが、すべてページキャッシュに
        /// あるか (読み込みは起こさない)。
        ///
        /// 所有者でなく書き込みもできないファイルでは、カーネルは常に「ある」と答える
        /// ([`Region::mincore_is_truthful`])。
        fn is_resident_from(&self, from: usize) -> bool {
            assert!(from < self.len, "写像の外のページ");
            let from = from & !(self.region.page - 1);
            let len = self.len - from;
            let mut resident = vec![0u8; len.div_ceil(self.region.page)];
            // SAFETY: `from` から `len` バイトは写像の中のページの先頭からで、結果は 1 ページにつき 1 バイト
            // だけ書かれる。
            let r = unsafe {
                libc::mincore(
                    self.addr.add(from).cast_mut().cast(),
                    len,
                    resident.as_mut_ptr(),
                )
            };
            r == 0 && resident.iter().all(|r| r & 1 != 0)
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
    /// 別のスレッドでブロックしたりしている場合は守れない (利用するコマンドはどれもマスクを変えず、写像を
    /// 使う間は 1 スレッドで動く。cksum 系が複数のスレッドで計算するときは、どのスレッドも `read` で読む)。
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
            let p = libc::mmap64(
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

    /// `test` を、普通のファイルとしてと、overlayfs のファイルと同じ (塊ごとに開き直す) 経路とで行う。
    fn both_sources(test: impl Fn()) {
        let _serial = serial();
        for overlay in [false, true] {
            AS_OVERLAY.set(overlay);
            test();
        }
        AS_OVERLAY.set(false);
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
        both_sources(|| {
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
        });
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
        both_sources(|| {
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
        });
    }

    /// 1 度切り詰められた後も、次のファイルでは写像を使える。
    #[test]
    fn maps_again_after_truncation() {
        both_sources(|| {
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
        });
    }

    /// 位置を共有する複製が写像の途中で読んでも、同じ部分を重ねて渡さず、取りこぼしもしない。
    #[test]
    fn shared_position_is_not_read_twice() {
        both_sources(|| {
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
        });
    }

    /// 確保した範囲で起きた I/O エラーは、続きの `read` が成功する場合でも必ず返す。
    #[cfg(all(
        target_os = "linux",
        target_env = "gnu",
        any(target_arch = "x86", target_arch = "x86_64")
    ))]
    #[test]
    fn error_in_claimed_range_is_reported() {
        both_sources(|| {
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
        });
    }

    #[test]
    fn appended_while_mapped() {
        both_sources(|| {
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
        });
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

    #[cfg(all(
        target_os = "linux",
        target_env = "gnu",
        any(target_arch = "x86", target_arch = "x86_64")
    ))]
    mod overlay {
        use super::*;
        use std::ffi::CString;
        use std::fs;
        use std::os::fd::{AsRawFd, FromRawFd};
        use std::os::unix::fs::MetadataExt;
        use std::path::Path;

        fn id(file: &File) -> (u64, u64) {
            let meta = file.metadata().unwrap();
            (meta.dev(), meta.ino())
        }

        #[test]
        fn reopen_follows_the_descriptor() {
            let temp = Temp::new("reopen", b"old");
            let other = Temp::new("reopen-other", b"new");
            let file = temp.open();
            let first = id(&file);
            // 同じ名前の別のファイルに置き換わっても、開いてあるファイルを開き直す
            fs::rename(&other.0, &temp.0).unwrap();
            let again = mapped::reopen(&file, first).unwrap();
            assert_eq!(id(&again), first);
            assert_eq!(io::read_to_string(again).unwrap(), "old");
            // 期待したファイルでなければ使わない
            assert!(mapped::reopen(&file, id(&temp.open())).is_none());
        }

        /// `file` の全体に、このプロセスの POSIX のロックを掛ける。
        fn lock(file: &File, kind: libc::c_int) {
            // SAFETY: 整数だけの構造体なので、全ビット 0 は正しい値。
            let mut lock: libc::flock = unsafe { std::mem::zeroed() };
            lock.l_type = kind as libc::c_short;
            // SAFETY: fd は `file` が所有し、`lock` は有効な構造体。
            let r = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETLK, &lock) };
            assert_eq!(r, 0, "{}", io::Error::last_os_error());
        }

        /// `path` を開いてロックを掛け、読んでいる間も、読み終えた後もロックが残ることを確かめる。
        /// (`exec` で起動された場合と同じく、ロックの持ち主は読むプロセス自身になる)
        fn assert_keeps_locks(path: &Path, expected: &[u8]) {
            for kind in [libc::F_RDLCK, libc::F_WRLCK] {
                let mut file = File::options()
                    .read(true)
                    .write(kind == libc::F_WRLCK)
                    .open(path)
                    .unwrap();
                assert!(mapped::has_no_locks(&file));
                lock(&file, kind);
                assert!(!mapped::has_no_locks(&file));
                let fd = file.as_raw_fd();
                let mut buf = vec![0; BUF];
                let mut out = Vec::new();
                let (_, result) = for_each_chunk(
                    &mut file,
                    &mut buf,
                    Mapping::Allowed,
                    &mut out,
                    |out, d, _| {
                        assert!(is_locked(fd), "読んでいる途中でロックが外れた");
                        out.extend_from_slice(d);
                        d.len()
                    },
                );
                result.unwrap();
                assert!(is_locked(fd), "ロックが外れた");
                assert!(out == expected);
            }
        }

        /// `fd` のファイルにロックが掛かっているか。別に開くと、閉じたときに外れてしまうので `fd` で調べる。
        fn is_locked(fd: std::os::fd::RawFd) -> bool {
            // SAFETY: `fd` は呼び出し側が開いている。ManuallyDrop なので閉じない。
            let file = std::mem::ManuallyDrop::new(unsafe { File::from_raw_fd(fd) });
            !mapped::has_no_locks(&file)
        }

        #[test]
        fn posix_locks_survive() {
            both_sources(|| {
                let data = pattern(3 * MIB);
                let temp = Temp::new("lock", &data);
                assert_keeps_locks(&temp.0, &data);
            });
        }

        #[test]
        fn posix_locks_survive_on_overlayfs() {
            let _serial = serial();
            let data = pattern(3 * MIB);
            with_overlay(
                "locks",
                |lower| fs::write(lower.join("lower"), &data).unwrap(),
                |mnt| {
                    fs::write(mnt.join("upper"), &data).unwrap();
                    for name in ["lower", "upper"] {
                        assert_keeps_locks(&mnt.join(name), &data);
                    }
                },
            );
        }

        #[test]
        fn mincore_is_trusted_on_own_file() {
            if !maps() {
                return;
            }
            let _serial = serial();
            for len in [4096, 5000] {
                let temp = Temp::new("mincore", &pattern(len));
                let region = mapped::Region::acquire().unwrap();
                assert!(region.mincore_is_truthful(&temp.open(), len as u64));
                // 載っているページを「無い」とは答えないので、これは常に偽になる
                assert!(!region.mincore_is_truthful(&temp.open(), 0));
            }
        }

        /// 下の層を `prepare` で用意し、今のスレッドだけの名前空間に overlayfs をマウントして `test` を
        /// 呼ぶ (引数はそれぞれのディレクトリ)。マウントはスレッドが終わると消える。
        ///
        /// root でないなどでマウントできない環境では、省いたことを表示して戻る (成功した扱いになる)。
        /// 環境変数 `FSH_REQUIRE_OVERLAY` が `1` なら失敗にする (CI の x86_64 Linux のジョブが root で動かす)。
        #[expect(
            clippy::disallowed_macros,
            reason = "テストの出力なので、書き込みの失敗を記録しなくてよい"
        )]
        fn with_overlay(name: &str, prepare: impl FnOnce(&Path), test: impl FnOnce(&Path) + Send) {
            let dir =
                std::env::temp_dir().join(format!("fsh-overlay-{}-{name}", std::process::id()));
            let sub = |n: &str| dir.join(n);
            for n in ["lower", "upper", "work", "mnt"] {
                fs::create_dir_all(sub(n)).unwrap();
            }
            prepare(&sub("lower"));
            let options = format!(
                "lowerdir={},upperdir={},workdir={}",
                sub("lower").display(),
                sub("upper").display(),
                sub("work").display()
            );
            let result = std::thread::scope(|s| {
                s.spawn(|| mount(&sub("mnt"), &options).map(|()| test(&sub("mnt"))))
                    .join()
            });
            let _ = fs::remove_dir_all(&dir);
            let required = std::env::var_os("FSH_REQUIRE_OVERLAY").is_some_and(|x| x == "1");
            match result {
                Ok(Ok(())) => assert!(
                    maps() || !required,
                    "FSH_REQUIRE_OVERLAY=1 だが、この環境では写像を使えない"
                ),
                Ok(Err(e)) if required => {
                    panic!("FSH_REQUIRE_OVERLAY=1 だが、overlayfs をマウントできない ({name}): {e}")
                }
                Ok(Err(e)) => eprintln!("省略: overlayfs をマウントできない ({name}): {e}"),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }

        fn mount(target: &Path, options: &str) -> io::Result<()> {
            let check = |r| {
                if r == 0 {
                    Ok(())
                } else {
                    Err(io::Error::last_os_error())
                }
            };
            let target = CString::new(target.to_str().unwrap()).unwrap();
            let options = CString::new(options).unwrap();
            // SAFETY: 渡すのは呼び出しの間有効な C 文字列か NULL だけ。名前空間を分けるのは今のスレッド
            // だけで、`/` を MS_PRIVATE にしてからマウントするので、外には影響しない。
            unsafe {
                check(libc::unshare(libc::CLONE_NEWNS))?;
                check(libc::mount(
                    std::ptr::null(),
                    c"/".as_ptr(),
                    std::ptr::null(),
                    libc::MS_REC | libc::MS_PRIVATE,
                    std::ptr::null(),
                ))?;
                check(libc::mount(
                    c"overlay".as_ptr(),
                    target.as_ptr(),
                    c"overlay".as_ptr(),
                    0,
                    options.as_ptr().cast(),
                ))
            }
        }

        /// 開いてあるファイルを他が書き換える操作。
        #[derive(Clone, Copy, Debug)]
        enum Change {
            /// 同じ大きさのまま全体を書き換える。
            Overwrite,
            /// 全体を書き換えて伸ばす。
            Grow,
            /// 全体を書き換えて切り詰める。
            Shrink,
            /// 全体を書き換えてから削除する。
            Unlink,
            /// 全体を書き換えてから改名する。
            Rename,
            /// 別のファイルを同じ名前に改名して置き換える (開いてあるファイルは変わらない)。
            Replace,
        }

        const LEN: usize = 3 * MIB + 99;

        /// `change` を行い、開いてあるファイルの新しい内容を返す。
        fn apply(change: Change, path: &Path, old: &[u8], new: &[u8]) -> Vec<u8> {
            let write = |data: &[u8]| {
                let mut f = File::options().write(true).open(path).unwrap();
                f.write_all(data).unwrap();
                f
            };
            match change {
                Change::Overwrite => drop(write(new)),
                Change::Grow => {
                    let grown = [new, new].concat();
                    write(&grown);
                    return grown;
                }
                Change::Shrink => {
                    write(new).set_len((2 * MIB + 5) as u64).unwrap();
                    return new[..2 * MIB + 5].to_vec();
                }
                Change::Unlink => {
                    write(new);
                    fs::remove_file(path).unwrap();
                }
                Change::Rename => {
                    write(new);
                    fs::rename(path, path.with_extension("renamed")).unwrap();
                }
                Change::Replace => {
                    let other = path.with_extension("other");
                    fs::write(&other, new).unwrap();
                    fs::rename(&other, path).unwrap();
                    return old.to_vec();
                }
            }
            new.to_vec()
        }

        /// 下の層・上の層のファイルを、開いた後・塊を処理している途中のどこで書き換えても、`read` で
        /// 起こりうる結果になる。
        #[test]
        fn changes_after_open_are_seen() {
            let _serial = serial();
            let old = pattern(LEN);
            let new: Vec<u8> = old.iter().map(|b| !b).collect();
            use Change::{Grow, Overwrite, Rename, Replace, Shrink, Unlink};
            let mut cases = Vec::new();
            for layer in ["lower", "upper"] {
                for change in [Overwrite, Grow, Shrink, Unlink, Rename, Replace] {
                    // `None` は読み始める前、`Some(i)` は i 番目の写像した塊を処理する直前
                    for when in [None, Some(0), Some(1)] {
                        cases.push((layer, change, when, format!("{layer}-{}", cases.len())));
                    }
                }
            }
            let write_layer = |layer: &str, dir: &Path| {
                for (_, _, _, name) in cases.iter().filter(|c| c.0 == layer) {
                    fs::write(dir.join(name), &old).unwrap();
                }
            };
            with_overlay(
                "changes",
                |lower| write_layer("lower", lower),
                |mnt| {
                    write_layer("upper", mnt);
                    for (layer, change, when, name) in &cases {
                        let context = format!("{layer} {change:?} {when:?}");
                        let path = mnt.join(name);
                        let mut file = File::open(&path).unwrap();
                        let mut now = when.is_none().then(|| apply(*change, &path, &old, &new));
                        let (out, mapped) = collect(&mut file, Mapping::Allowed, 0, |i| {
                            if *when == Some(i) {
                                now = Some(apply(*change, &path, &old, &new));
                            }
                        });
                        if !maps() {
                            continue;
                        }
                        assert!(mapped > when.unwrap_or(0), "{context}");
                        let now = now.unwrap();
                        // 書き換えた時に処理していた塊には、前後のどちらの内容があってもよい
                        let (seen, doing) = match when {
                            None => (0, 0),
                            Some(i) => (BUF + i * MIB, BUF + (i + 1) * MIB),
                        };
                        assert_eq!(out.len(), now.len(), "{context}");
                        assert!(out[..seen] == old[..seen], "{context}: 処理済みの塊");
                        let doing = doing.min(out.len());
                        let during = &out[seen..doing];
                        assert!(
                            during == &old[seen..doing] || during == &now[seen..doing],
                            "{context}: 処理中の塊"
                        );
                        assert!(out[doing..] == now[doing..], "{context}: 後の塊が古い");
                    }
                },
            );
        }
    }
}
