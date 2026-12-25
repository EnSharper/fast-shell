//! カーネル内でのデータ転送 (Linux の `copy_file_range` / `splice` / `sendfile`)。
//!
//! ユーザー空間のバッファを経由せずに入力から出力へコピーする。
//! 使えない組み合わせやエラーの場合は [`Outcome::Fallback`] を返すので、
//! 呼び出し側は通常の read/write で残りを処理する。エラーを read/write で
//! 改めて発生させることで、読み込みと書き込みのどちらのエラーかを正しく報告できる。
//!
//! Linux 以外では常に [`Outcome::Fallback`] を返す。
//!
//! [`copy_limited`] は転送するバイト数に上限を付けた版 (`head -c N` 等)。
//! [`copy_limited_interruptible`] はさらに、シグナルで割り込まれたら (EINTR)
//! その場で呼び出し側に戻る版 (シグナルを SA_RESTART なしで捕まえる `dd` 等)。
//!
//! # ファイルの位置の共有
//!
//! 継承した標準入出力の位置 (オフセット) は、他のプロセスと共有していることがある
//! (`{ a | cat & b; } > log 2>&1` など)。`read`・`write` は位置をロックしたまま読み書きするが、
//! `splice`・`sendfile`・`copy_file_range` は、始めに読んだ位置から転送して (パイプのデータや空きも、
//! 位置を読んだ後に待つ)、終わってから位置を書き戻す。ロックはしないので、その間に他のプロセスが
//! 書いたデータを上書きして消したり、他のプロセスが読んだデータを重ねて読んだりする。
//!
//! 共有しているかは調べられないため、標準入出力 (記述子 0〜2) は共有しうるものとして扱う。自分で開いた
//! ファイルは 3 以上になる ([`crate::stdfds`])。
//!
//! - 共有しうる出力が通常ファイルかブロックデバイスなら、[`Outcome::Fallback`] を返す。書く範囲を
//!   先に `lseek` で確保する方法は、途中で終了したときに書いていない範囲が残るので使わない。
//! - 共有しうる入力が通常ファイルかブロックデバイスなら、出力がパイプの場合だけカーネル内でコピーする
//!   ([`copy_shared_file_to_pipe`])。読む範囲を先に `lseek` で確保し (`SEEK_CUR` は `read` と同じロックを
//!   取る)、位置を明示して転送する。それ以外の出力と [`copy_limited_interruptible`] では
//!   [`Outcome::Fallback`] を返す。

use std::fs::File;
#[cfg(target_os = "linux")]
use std::fs::{FileType, Metadata};

#[cfg(target_os = "linux")]
use crate::pipegrow;
#[cfg(target_os = "linux")]
use crate::pipespin::PipeSpin;

/// [`copy`] / [`copy_limited`] の結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// 入力の終わりまで (または [`copy_limited`] の上限まで) コピーした。
    Done,
    /// カーネル内でのコピーができない (またはエラーになった)。
    /// それまでに転送した分のファイル位置は進んでいるので、続きを read/write で処理する。
    Fallback,
    /// 出力先のパイプの読み手が終了した (EPIPE)。
    BrokenPipe,
    /// 読み込みに失敗した (値は errno)。位置は失敗したところより後ろに進んでいて、改めて読んでも同じ
    /// エラーにならないことがあるので、このエラーを報告すること。
    ReadFailed(i32),
    /// EPIPE 以外の理由で書き込みに失敗した (値は errno)。[`Outcome::ReadFailed`] と同じく、このエラーを
    /// 報告すること。
    WriteFailed(i32),
}

/// [`copy_limited_interruptible`] の結果。
///
/// [`Outcome`] に値を足すと既存の利用者の `match` が網羅でなくなるため、別の型で包む。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interruptible {
    /// [`copy_limited`] と同じ結果で終わった。
    Finished(Outcome),
    /// シグナルで割り込まれた (EINTR か、転送後に `pending()` が真だった)。
    /// 転送済みの分のファイル位置は進んでいる。
    /// 呼び出し側はシグナルを処理してから、残りについて再度呼び出せばよい。
    Interrupted,
}

/// `input` の現在位置から終わりまでを `output` にコピーする。
///
/// 両方が通常ファイルなら `copy_file_range`、どちらかがパイプなら `splice`、
/// 入力が通常ファイルならそれ以外の出力 (`/dev/null`、ソケット等) に `sendfile` を使う。
/// `splice` を使うときは、両端の既定の容量のパイプを広げる ([`crate::pipegrow`])。
///
/// パイプへの `splice` は、入力の次のデータを待つ間もパイプをロックしたままにするので、待つことの
/// ある入力 (端末・ソケット等) では、コピー済みのデータを読み手が読めなくなる。そのため、パイプ
/// 以外からパイプへは、大きさのある通常ファイルなど、待たない入力 (`never_waits`) だけを `splice` で
/// コピーし、他は [`Outcome::Fallback`] を返す。パイプ同士なら、カーネルはロックを放して待つ。
///
/// 出力がメッセージ単位のソケット (`SOCK_DGRAM` 等) の場合も [`Outcome::Fallback`] を返す。
/// 標準出力が通常ファイルの場合も同じ (モジュールの説明の「ファイルの位置の共有」を参照)。
///
/// ソケットは `poll` で待ってからでも `splice` しない。入力の終わりでない 0 バイト (TCP の緊急データの
/// 位置、長さ 0 のデータグラム) を区別できず、パイプの空きに入らないデータグラムの残りが捨てられ、
/// 受信の時間切れ (`SO_RCVTIMEO`) や接続の切断のエラーを read と同じように受け取れないため。
#[cfg(target_os = "linux")]
pub fn copy(input: &File, output: &File) -> Outcome {
    copy_limited(input, output, u64::MAX).0
}

/// [`copy`] と同じだが、出力の位置を共有しうる場合 (モジュールの説明を参照) も、通常ファイル同士なら
/// `copy_file_range` でコピーする。
///
/// 同じ位置を使う他の書き手が同時に書くとデータが失われるが、GNU の `cat` も同じ方法でコピーするので、
/// `cat` だけがこれを使う。
///
/// 入力のメタデータと出力の種類は、`cat` が入力と出力が同じファイルかを調べるときに得たものを受け取る
/// (小さいファイルを多数コピーするときに、ファイルごとに調べ直さない)。
#[cfg(target_os = "linux")]
pub fn copy_like_gnu_cat(
    (input, in_meta): (&File, &Metadata),
    (output, out_type): (&File, FileType),
) -> Outcome {
    let result = transfer(
        (input, in_meta),
        (output, out_type),
        u64::MAX,
        true,
        true,
        || false,
    );
    match result.0 {
        Interruptible::Finished(outcome) => outcome,
        // restart = true では Interrupted を返さない
        Interruptible::Interrupted => unreachable!("EINTR is retried"),
    }
}

/// `input` の現在位置から最大 `limit` バイトを `output` にコピーする。
///
/// 方式の選び方は [`copy`] と同じ。戻り値は結果と転送したバイト数。
/// 入力から読み進めるのは転送した分だけなので、パイプから読む場合も
/// `limit` を超えて消費することはない。
///
/// - [`Outcome::Done`] … `limit` バイトを転送したか、入力の終わりに達した。ただし最初の
///   呼び出しで 0 バイトだった場合は、空のファイルとは限らない (procfs 等) ため、確認のため
///   `Fallback` を返す。
/// - [`Outcome::Fallback`] … カーネル内でコピーできない。転送済みの分を除いた残り
///   (`limit - 転送したバイト数`) を read/write で処理すること。`Fallback` は、現在の位置から
///   read/write で続ければよいことだけを意味する (それまでに転送した分は有効)。
/// - [`Outcome::BrokenPipe`] … 出力先のパイプの読み手が終了した。
///
/// `limit` が 0 なら何もせず `(Done, 0)` を返す。
///
/// シグナルで割り込まれた (EINTR) 場合は再試行する。
#[cfg(target_os = "linux")]
pub fn copy_limited(input: &File, output: &File, limit: u64) -> (Outcome, u64) {
    match transfer_files(input, output, limit, true, || false) {
        (Interruptible::Finished(outcome), n) => (outcome, n),
        // restart = true では Interrupted を返さない
        (Interruptible::Interrupted, _) => unreachable!("EINTR is retried"),
    }
}

/// [`copy_limited`] と同じだが、シグナルを受けたらその場で呼び出し側に戻る。
///
/// SA_RESTART なしでシグナルを捕まえるコマンド (`dd` の SIGUSR1・SIGINT 等) が、
/// 読み手の遅い・止まったパイプへの `splice` などの間に届いたシグナルをすぐに
/// 処理できるようにする。戻り値の 2 つ目はこの呼び出しで転送したバイト数。
///
/// `pending` は「処理すべきシグナルが届いているか」を返す関数 (シグナルハンドラーが
/// 立てるフラグを読む等)。次の 2 つの場合に [`Interruptible::Interrupted`] を返す。
///
/// - システムコールが EINTR で失敗した (ブロック中にシグナルが届いた)。
/// - システムコールが転送して戻った後で `pending()` が真だった (転送中にシグナルが
///   届き、ハンドラーは実行されたが EINTR にはならなかった)。この確認は転送するたびに
///   行い、`limit` に達した場合も `Finished(Done)` より先に行う。
///
/// 1 回のシステムコールで転送する量は、`splice` ではパイプの容量 (広げられれば 256 KiB、
/// 既定 64 KiB) まで、`copy_file_range`・`sendfile` では 16 MiB までに抑える。そのため
/// シグナルに気づくのが遅れるのは、最大でこの量を転送する間になる。ただし、`pending()`
/// を確かめた後 (`splice` では呼び出しの直前にも確かめる)、システムコールがブロックし始める
/// までの間にシグナルが届いた場合は EINTR にならないため、そのシステムコールが戻るまで
/// (読み手が止まっていれば読み手が再開するか終了するまで) 気づけない (GNU dd も read/write の
/// 直前に確かめるので同じ種類の隙間があるが、その広さは同じとは限らない)。呼び出す前に届いたシグナルは、呼び出し側が確かめること。
///
/// - [`Interruptible::Finished`] … [`copy_limited`] と同じ規則の結果。
/// - [`Interruptible::Interrupted`] … 転送した分 (0 のこともある) のファイル位置は
///   進んでいるので、シグナルを処理してから `limit - 転送したバイト数` を上限に
///   再度呼び出せばよい (0 になっていれば続きは無い)。
///
/// 「最初の呼び出しで 0 バイトなら `Fallback`」の規則は呼び出しごとに判定する。
/// EINTR がそれより前に起きた場合 (何も転送しないうちに割り込まれた場合) は
/// `(Interrupted, 0)` を返し、`Fallback` にはしない。また、`Interrupted` の後の
/// 再呼び出しで入力の終わりに達して 0 バイトだった場合も、その呼び出しとしては
/// 最初の 0 バイトなので `(Finished(Fallback), 0)` になる (read/write で確かめれば
/// すぐに終わりと分かる)。
///
/// `limit` が 0 なら何もせず `(Finished(Done), 0)` を返す。
#[cfg(target_os = "linux")]
pub fn copy_limited_interruptible(
    input: &File,
    output: &File,
    limit: u64,
    pending: impl Fn() -> bool,
) -> (Interruptible, u64) {
    transfer_files(input, output, limit, false, pending)
}

/// 入力と出力の種類を調べてから [`transfer`] を呼ぶ。`limit` が 0 なら調べない。
#[cfg(target_os = "linux")]
fn transfer_files(
    input: &File,
    output: &File,
    limit: u64,
    restart: bool,
    pending: impl Fn() -> bool,
) -> (Interruptible, u64) {
    if limit == 0 {
        return (Interruptible::Finished(Outcome::Done), 0);
    }
    let (Ok(in_meta), Ok(out_meta)) = (input.metadata(), output.metadata()) else {
        return (Interruptible::Finished(Outcome::Fallback), 0);
    };
    let (input, output) = ((input, &in_meta), (output, out_meta.file_type()));
    transfer(input, output, limit, false, restart, pending)
}

/// [`copy`] / [`copy_limited`] / [`copy_limited_interruptible`] の本体。
///
/// `range_when_shared` は [`copy_like_gnu_cat`] を参照。
/// `restart` が真なら EINTR を再試行し、`pending` は呼ばない。偽なら EINTR のときと、
/// 転送後の `pending()` が真のときに [`Interruptible::Interrupted`] を返す。
#[cfg(target_os = "linux")]
fn transfer(
    (input, in_meta): (&File, &Metadata),
    (output, out_type): (&File, FileType),
    limit: u64,
    range_when_shared: bool,
    restart: bool,
    pending: impl Fn() -> bool,
) -> (Interruptible, u64) {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::FileTypeExt;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Method {
        CopyFileRange,
        Splice,
        Sendfile,
    }

    let in_type = in_meta.file_type();
    // メッセージ単位のソケットは、送れない大きさになると送ったはずの分も失われることがあり、区切りも変わる
    if out_type.is_socket() && !is_stream_socket(output) {
        return (Interruptible::Finished(Outcome::Fallback), 0);
    }
    // 位置を共有しうる出力には、位置をロックする write で書く
    if (out_type.is_file() || out_type.is_block_device())
        && may_share_offset(output)
        && !(range_when_shared && in_type.is_file() && out_type.is_file())
    {
        // 呼び出し側の read/write でも、入力のパイプは広げておく方が速い
        if in_type.is_fifo() && limit > pipegrow::DEFAULT_PIPE_SIZE as u64 {
            pipegrow::grow(input, pipegrow::GROWN_PIPE_SIZE);
        }
        return (Interruptible::Finished(Outcome::Fallback), 0);
    }
    // 位置を共有しうる入力 (モジュールの説明を参照)
    if (in_type.is_file() || in_type.is_block_device())
        && may_share_offset(input)
        && !(range_when_shared && out_type.is_file())
    {
        // EAGAIN で止まると確保した範囲が残るので、O_NONBLOCK の出力では使わない
        if !restart || !out_type.is_fifo() || !in_type.is_file() || is_nonblocking(output) {
            return (Interruptible::Finished(Outcome::Fallback), 0);
        }
        if limit > pipegrow::DEFAULT_PIPE_SIZE as u64 {
            pipegrow::grow(output, pipegrow::GROWN_PIPE_SIZE);
        }
        let (outcome, copied) = copy_shared_file_to_pipe(input, output, limit);
        return (Interruptible::Finished(outcome), copied);
    }
    let method = if in_type.is_file() && out_type.is_file() {
        Method::CopyFileRange
    } else if in_type.is_fifo() || (out_type.is_fifo() && never_waits(in_meta)) {
        Method::Splice
    } else if out_type.is_fifo() {
        return (Interruptible::Finished(Outcome::Fallback), 0);
    } else if in_type.is_file() {
        Method::Sendfile
    } else {
        return (Interruptible::Finished(Outcome::Fallback), 0);
    };

    // パイプの既定の容量 (64 KiB) で足りる量なら広げない (fcntl の呼び出しを省く)
    if method == Method::Splice && limit > pipegrow::DEFAULT_PIPE_SIZE as u64 {
        // パイプの容量 (既定 64 KiB) が 1 回の splice で転送できる量の上限になるため、
        // 拡張して呼び出し回数を減らす
        for (file, is_fifo) in [(input, in_type.is_fifo()), (output, out_type.is_fifo())] {
            if is_fifo {
                pipegrow::grow(file, pipegrow::GROWN_PIPE_SIZE);
            }
        }
    }
    // 1 回の呼び出しで転送する最大のバイト数 (32bit でも ssize_t に収まる)
    const CHUNK: usize = 1 << 30;
    // シグナルを待つ場合は、気づくまでの遅れを抑えるため 1 回の量を小さくする
    const INTERRUPTIBLE_CHUNK: usize = 16 << 20;
    let chunk = if restart { CHUNK } else { INTERRUPTIBLE_CHUNK };
    let (fd_in, fd_out) = (input.as_raw_fd(), output.as_raw_fd());
    let mut copied: u64 = 0;
    let mut spin = PipeSpin::default();
    loop {
        let remaining = limit - copied;
        if remaining == 0 {
            return (Interruptible::Finished(Outcome::Done), copied);
        }
        let len = usize::try_from(remaining).map_or(chunk, |r| r.min(chunk));
        let null = std::ptr::null_mut();
        // SAFETY: 2 つの記述子は呼び出し中に有効で、オフセットに NULL を渡すので
        // ユーザー空間のメモリには触れない。
        let n = unsafe {
            match method {
                Method::CopyFileRange => libc::copy_file_range(fd_in, null, fd_out, null, len, 0),
                Method::Splice => {
                    let n = spin.run(
                        len,
                        || !restart && pending(),
                        |flags| libc::splice(fd_in, null, fd_out, null, len, flags),
                    );
                    match n {
                        Some(n) => n,
                        None => return (Interruptible::Interrupted, copied),
                    }
                }
                Method::Sendfile => libc::sendfile64(fd_out, fd_in, null, len),
            }
        };
        match n {
            // 正の値は len 以下 (32bit でも isize に収まる) なので u64 にそのまま変換できる
            n if n > 0 => {
                copied += n as u64;
                if !restart && pending() {
                    return (Interruptible::Interrupted, copied);
                }
            }
            // 最初の呼び出しで 0 なら空のファイルとは限らない (procfs 等は 0 を返す) ため
            // read/write で確かめる (GNU cat と同じ)
            0 => {
                // 入力のパイプは、データが残っていても 0 になることがある (パイプの中のページの元の
                // ファイルが切り詰められた場合など)。その場合も read で確かめる
                let outcome = if copied > 0 && !(in_type.is_fifo() && has_data(input)) {
                    Outcome::Done
                } else {
                    Outcome::Fallback
                };
                return (Interruptible::Finished(outcome), copied);
            }
            _ => match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::EINTR) if restart => {}
                Some(libc::EINTR) => return (Interruptible::Interrupted, copied),
                Some(libc::EPIPE) => return (Interruptible::Finished(Outcome::BrokenPipe), copied),
                _ => return (Interruptible::Finished(Outcome::Fallback), copied),
            },
        }
    }
}

/// 位置を他のプロセスと共有しうるか (モジュールの説明を参照)。
#[cfg(target_os = "linux")]
fn may_share_offset(file: &File) -> bool {
    use std::os::fd::AsRawFd;
    file.as_raw_fd() <= libc::STDERR_FILENO
}

/// 位置を共有しうる通常ファイル `input` を、パイプ `output` へ最大 `limit` バイト `splice` でコピーする。
///
/// 256 KiB 以下の範囲を `lseek` で確保してから転送する。確保した範囲は自分だけのものなので、必ず
/// 使い切る。途中で戻すと、後ろの範囲を確保した他の読み手がいる場合に、位置がずれて重複や欠けになる。
///
/// - `splice` が使えなければ、残りを `pread` と `write` で処理してから [`Outcome::Fallback`] を返す。
/// - 出力の読み手がいなくなった場合 (EPIPE) や、読み書きのエラーでは戻さない。読んだデータを
///   書けなかった場合と同じで、コマンドはどれもここでこの入力の処理を終える。途中で終了した場合も同じ。
/// - 範囲の途中で入力の終わりになったときだけ、使わなかった分を戻す ([`give_back`])。
#[cfg(target_os = "linux")]
fn copy_shared_file_to_pipe(input: &File, output: &File, limit: u64) -> (Outcome, u64) {
    use std::os::fd::AsRawFd;

    let mut spin = PipeSpin::default();
    let mut copied: u64 = 0;
    while copied < limit {
        let Some((mut offset, mut len)) = reserve(input, limit - copied) else {
            // 入力の終わりかどうかは、呼び出し側が read で確かめる
            return (Outcome::Fallback, copied);
        };
        while len > 0 {
            // SAFETY: 2 つの記述子は呼び出し中に有効。入力の位置には書き込める変数 (呼び出しで
            // 転送した分だけ進む) へのポインタを、出力には NULL を渡す。
            let call = |flags| unsafe {
                libc::splice(
                    input.as_raw_fd(),
                    &raw mut offset,
                    output.as_raw_fd(),
                    std::ptr::null_mut(),
                    len,
                    flags,
                )
            };
            // 確保した範囲を使い切るため、途中では戻らない (`None` にはならない)
            let Some(n) = spin.run(len, || false, call) else {
                continue;
            };
            if n > 0 {
                // 正の値は len 以下
                len -= n as usize;
                copied += n as u64;
                continue;
            }
            if n < 0 {
                match std::io::Error::last_os_error().raw_os_error() {
                    Some(libc::EINTR) => continue,
                    Some(libc::EPIPE) => return (Outcome::BrokenPipe, copied),
                    _ => {}
                }
                let (n, result) = copy_range(input, output, offset as u64, len);
                len -= n;
                copied += n as u64;
                if let Err(outcome) = result {
                    return (outcome, copied);
                }
            }
            // 残りは入力の終わりより後ろ
            if len > 0 {
                give_back(input, len);
            }
            return (Outcome::Fallback, copied);
        }
    }
    (Outcome::Done, copied)
}

/// 共有している位置を進めて、`limit` バイト以下の範囲を確保し、その先頭と長さを返す。
///
/// 位置を変えられないか、位置が入力の大きさに達していれば、何もせずに `None` を返す。
#[cfg(target_os = "linux")]
fn reserve(input: &File, limit: u64) -> Option<(libc::loff_t, usize)> {
    use std::io::{Seek, SeekFrom};
    // 途中で終了したときに、読まれずに飛ばされる最大の量になるので、read で読む量と同じにする
    const CHUNK: u64 = crate::IN_BUF_SIZE as u64;

    let mut input = input;
    let pos = input.stream_position().ok()?;
    let left = input.metadata().ok()?.len().saturating_sub(pos);
    // 範囲の終わりを CHUNK の倍数に揃え、入力の大きさを超えないようにする
    let len = (CHUNK - pos % CHUNK).min(left).min(limit);
    if len == 0 {
        return None;
    }
    // 調べた後に他の読み手が位置を進めていることがあるので、進めた後の位置から範囲を求める
    let end = input.seek(SeekFrom::Current(len as i64)).ok()?;
    Some(((end - len) as i64, len as usize))
}

/// 確保した範囲のうち、入力の終わりより後ろの `len` バイトを戻す。
///
/// 戻す分があるのは、確保する直前に他の読み手が位置を進めたか、入力が縮んだ場合だけ。このとき位置は入力の
/// 終わり以降にあり、read で読む他の読み手は 0 バイトを読んで位置を変えない。確保する他の読み手は、
/// 確保した分を同じように戻す。どちらも相対的に動かすので、入力が縮んでいなければ、順序によらず、全員が
/// 戻し終えると位置はちょうど入力の終わりになる。
///
/// 自分が入力の終わりに達する前に入力が伸びた場合、伸びた分も確保した範囲に入っていれば自分が読むので、
/// 位置は正しい。ずれるのは、入力の終わりを見てからここで戻すまでの間に、確保していた範囲を超えて入力が
/// 伸び、しかも他の読み手がその先を読んだ場合だけ。
#[cfg(target_os = "linux")]
fn give_back(input: &File, len: usize) {
    use std::io::{Seek, SeekFrom};
    let mut input = input;
    // 進めたときの lseek が成功しているので、戻す方も失敗しない
    let _ = input.seek(SeekFrom::Current(-(len as i64)));
}

/// `input` の `offset` から `len` バイトを、`pread` と `write` でパイプ `output` へコピーする。
///
/// 戻り値はコピーしたバイト数 (`len` より少なければ入力の終わり) と、エラー。
#[cfg(target_os = "linux")]
fn copy_range(
    input: &File,
    output: &File,
    offset: u64,
    len: usize,
) -> (usize, Result<(), Outcome>) {
    use std::io::{ErrorKind, Write};
    use std::os::unix::fs::FileExt;

    let errno = |e: &std::io::Error| e.raw_os_error().unwrap_or(libc::EIO);
    let mut buf = vec![0; len];
    let mut output = output;
    let mut copied = 0;
    while copied < len {
        let mut data = match input.read_at(&mut buf[..len - copied], offset + copied as u64) {
            Ok(0) => break,
            Ok(n) => &buf[..n],
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return (copied, Err(Outcome::ReadFailed(errno(&e)))),
        };
        while !data.is_empty() {
            match output.write(data) {
                Ok(n) => {
                    copied += n;
                    data = &data[n..];
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                // 他のプロセスが後から O_NONBLOCK にした場合
                Err(e) if e.kind() == ErrorKind::WouldBlock => wait_writable(output),
                Err(e) if e.kind() == ErrorKind::BrokenPipe => {
                    return (copied, Err(Outcome::BrokenPipe));
                }
                Err(e) => return (copied, Err(Outcome::WriteFailed(errno(&e)))),
            }
        }
    }
    (copied, Ok(()))
}

/// パイプに空きができる (か読み手がいなくなる) まで待つ。
#[cfg(target_os = "linux")]
fn wait_writable(pipe: &File) {
    use std::os::fd::AsRawFd;
    let mut fd = libc::pollfd {
        fd: pipe.as_raw_fd(),
        events: libc::POLLOUT,
        revents: 0,
    };
    // SAFETY: 要素数 1 の、書き込める pollfd を渡す。失敗しても呼び出し側が書き直すだけ。
    unsafe { libc::poll(&raw mut fd, 1, -1) };
}

/// `O_NONBLOCK` が設定されているか。
#[cfg(target_os = "linux")]
fn is_nonblocking(file: &File) -> bool {
    use std::os::fd::AsRawFd;
    // SAFETY: 有効な記述子に対する、ポインタを伴わない fcntl。
    let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
    flags != -1 && flags & libc::O_NONBLOCK != 0
}

/// パイプに読めるデータが残っているか。
#[cfg(target_os = "linux")]
fn has_data(pipe: &File) -> bool {
    use std::os::fd::AsRawFd;
    let mut n: libc::c_int = 0;
    // SAFETY: 有効な記述子と、書き込める c_int を渡す。
    let r = unsafe { libc::ioctl(pipe.as_raw_fd(), libc::FIONREAD as _, &raw mut n) };
    r == 0 && n > 0
}

/// ストリームのソケット (書き込みの区切りが相手に伝わらない) か。
#[cfg(target_os = "linux")]
fn is_stream_socket(file: &File) -> bool {
    use std::os::fd::AsRawFd;
    let mut kind: libc::c_int = 0;
    let mut len = size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: `kind` と `len` は書き込める変数で、`len` は `kind` の大きさ。
    let r = unsafe {
        libc::getsockopt(
            file.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_TYPE,
            (&raw mut kind).cast(),
            &mut len,
        )
    };
    r == 0 && kind == libc::SOCK_STREAM
}

/// 読み込みが次のデータの到着を待たないと分かっている (パイプ以外の) 入力か。
///
/// 大きさのある通常ファイル、ブロックデバイス、`/dev/zero`・`/dev/full`・`/dev/random`・`/dev/urandom`
/// (`/dev/random` が待つのは、起動直後の、まだ何も読めない間だけ)。
/// 大きさが 0 の通常ファイルには、読むと待つもの (tracefs の `trace_pipe` 等) があるので含めない。
/// 通常ファイルでも、FUSE や応答の無い NFS では読み込みが長く待つことがあるが、新しいデータの到着を
/// 待つわけではないので含める。
#[cfg(target_os = "linux")]
fn never_waits(meta: &Metadata) -> bool {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let file_type = meta.file_type();
    if file_type.is_char_device() {
        let dev = meta.rdev();
        // メモリーデバイス (メジャー番号 1) の zero・full・random・urandom
        return libc::major(dev) == 1 && matches!(libc::minor(dev), 5 | 7..=9);
    }
    (file_type.is_file() && meta.len() > 0) || file_type.is_block_device()
}

/// Linux 以外ではカーネル内コピーを使わない。
#[cfg(not(target_os = "linux"))]
pub fn copy(_input: &File, _output: &File) -> Outcome {
    Outcome::Fallback
}

/// Linux 以外ではカーネル内コピーを使わない (`limit` が 0 なら `(Done, 0)`)。
#[cfg(not(target_os = "linux"))]
pub fn copy_limited(_input: &File, _output: &File, limit: u64) -> (Outcome, u64) {
    if limit == 0 {
        (Outcome::Done, 0)
    } else {
        (Outcome::Fallback, 0)
    }
}

/// Linux 以外ではカーネル内コピーを使わない (`limit` が 0 なら `(Finished(Done), 0)`)。
#[cfg(not(target_os = "linux"))]
pub fn copy_limited_interruptible(
    input: &File,
    output: &File,
    limit: u64,
    _pending: impl Fn() -> bool,
) -> (Interruptible, u64) {
    let (outcome, n) = copy_limited(input, output, limit);
    (Interruptible::Finished(outcome), n)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::io::{Read, Seek, SeekFrom, Write};

    fn temp_file(name: &str, data: &[u8]) -> File {
        let path = std::env::temp_dir().join(format!("fsh-fastcopy-{}-{name}", std::process::id()));
        let mut f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .unwrap();
        let _ = std::fs::remove_file(&path);
        f.write_all(data).unwrap();
        f.seek(SeekFrom::Start(0)).unwrap();
        f
    }

    #[test]
    fn file_to_file_from_current_offset() {
        let data: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        let mut input = temp_file("in", &data);
        input.seek(SeekFrom::Start(10)).unwrap();
        let mut output = temp_file("out", b"");
        assert_eq!(copy(&input, &output), Outcome::Done);
        output.seek(SeekFrom::Start(0)).unwrap();
        let mut got = Vec::new();
        output.read_to_end(&mut got).unwrap();
        assert_eq!(got, &data[10..]);
    }

    /// パイプを作り (読み取り側, 書き込み側) を返す。
    fn pipe() -> (File, File) {
        use std::os::fd::FromRawFd;
        let mut fds = [0; 2];
        // SAFETY: 長さ 2 の配列を渡す。成功すれば 2 つの記述子の所有権を得る。
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        // SAFETY: pipe が返した有効な記述子で、他に所有者はいない。
        unsafe { (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])) }
    }

    /// 待つことのある入力からパイプへは `splice` を使わない。
    #[test]
    fn only_inputs_that_never_wait_are_spliced_to_pipes() {
        use std::os::fd::OwnedFd;
        let (_rd, wr) = pipe();
        for (path, spliced) in [
            ("/dev/zero", true),
            ("/dev/urandom", true),
            ("/dev/tty", false),
            ("/proc/self/stat", false),
        ] {
            let Ok(input) = File::open(path) else {
                continue;
            };
            let expected = if spliced {
                (Outcome::Done, 10)
            } else {
                (Outcome::Fallback, 0)
            };
            assert_eq!(copy_limited(&input, &wr, 10), expected, "{path}");
        }
        let (input, mut peer) = std::os::unix::net::UnixStream::pair().unwrap();
        peer.write_all(b"data").unwrap();
        let input = File::from(OwnedFd::from(input));
        assert_eq!(copy_limited(&input, &wr, 4), (Outcome::Fallback, 0));
    }

    #[test]
    fn file_to_pipe_and_pipe_to_file_with_splice() {
        let data: Vec<u8> = (0..300_000u32).map(|i| (i % 253) as u8).collect();
        let input = temp_file("splice-in", &data);
        let (mut rd, wr) = pipe();
        let reader = std::thread::spawn(move || {
            let mut got = Vec::new();
            rd.read_to_end(&mut got).unwrap();
            got
        });
        assert_eq!(copy(&input, &wr), Outcome::Done);
        drop(wr);
        assert_eq!(reader.join().unwrap(), data);

        let (rd, mut wr) = pipe();
        let writer = std::thread::spawn({
            let data = data.clone();
            move || wr.write_all(&data).unwrap()
        });
        let mut output = temp_file("splice-out", b"");
        assert_eq!(copy(&rd, &output), Outcome::Done);
        writer.join().unwrap();
        output.seek(SeekFrom::Start(0)).unwrap();
        let mut got = Vec::new();
        output.read_to_end(&mut got).unwrap();
        assert_eq!(got, data);
    }

    fn capacity(f: &File) -> usize {
        use std::os::fd::AsRawFd;
        // SAFETY: 有効な記述子に対する、ポインタを伴わない fcntl。
        let n = unsafe { libc::fcntl(f.as_raw_fd(), libc::F_GETPIPE_SZ) };
        usize::try_from(n).unwrap()
    }

    /// 既定の容量のパイプだけを広げる。足りる量のときと、`O_NONBLOCK` のパイプでは広げない。
    #[test]
    fn only_default_pipes_are_grown() {
        use std::os::fd::AsRawFd;
        const DEFAULT: usize = pipegrow::DEFAULT_PIPE_SIZE;
        if !fsh_testutil::pipes_can_grow(1 << 20) {
            return;
        }
        let input = temp_file("grow-in", b"x");
        let output = temp_file("grow-out", b"");
        // (F_SETPIPE_SZ、F_SETFL、転送の上限、転送後の容量)
        for (size, flags, limit, expected) in [
            (0, 0, u64::MAX, pipegrow::GROWN_PIPE_SIZE),
            (0, 0, DEFAULT as u64, DEFAULT),
            // 1 ページでは、入力の終わりを確かめる splice が読み手を待ってしまう
            (8192, 0, u64::MAX, 8192),
            (128 << 10, 0, u64::MAX, 128 << 10),
            (1 << 20, 0, u64::MAX, 1 << 20),
            (0, libc::O_NONBLOCK, u64::MAX, DEFAULT),
            (0, libc::O_DIRECT, u64::MAX, DEFAULT),
        ] {
            let (rd, wr) = pipe();
            // SAFETY: 有効な記述子に対する、ポインタを伴わない fcntl。
            unsafe {
                if size != 0 {
                    assert_eq!(libc::fcntl(wr.as_raw_fd(), libc::F_SETPIPE_SZ, size), size);
                }
                for f in [&rd, &wr] {
                    assert_eq!(libc::fcntl(f.as_raw_fd(), libc::F_SETFL, flags), 0);
                }
            }
            (&input).seek(SeekFrom::Start(0)).unwrap();
            assert_eq!(copy_limited(&input, &wr, limit).1, 1);
            assert_eq!(capacity(&rd), expected, "file to pipe {size} {flags:#o}");
            drop(wr);
            assert_eq!(copy_limited(&rd, &output, limit).1, 1);
            assert_eq!(capacity(&rd), expected, "pipe to file {size} {flags:#o}");
        }
    }

    /// 位置を共有しうる入力の範囲を確保してコピーし、使った分だけ位置を進める。
    #[test]
    fn shared_file_to_pipe() {
        let data: Vec<u8> = (0..600_000u32).map(|i| (i % 241) as u8).collect();
        for (start, limit, expected) in [
            (0, u64::MAX, (Outcome::Fallback, 600_000)),
            (5, 300_000, (Outcome::Done, 300_000)),
            (599_990, 11, (Outcome::Fallback, 10)),
            (600_000, 10, (Outcome::Fallback, 0)),
            // 入力の終わりより後ろの位置は変えない
            (700_000, 10, (Outcome::Fallback, 0)),
        ] {
            let mut input = temp_file("shared-in", &data);
            input.seek(SeekFrom::Start(start)).unwrap();
            let (mut rd, wr) = pipe();
            let reader = std::thread::spawn(move || {
                let mut got = Vec::new();
                rd.read_to_end(&mut got).unwrap();
                got
            });
            assert_eq!(copy_shared_file_to_pipe(&input, &wr, limit), expected);
            assert_eq!(input.stream_position().unwrap(), start + expected.1);
            drop(wr);
            let got = reader.join().unwrap();
            let start = data.len().min(start as usize);
            assert!(got == data[start..start + expected.1 as usize]);
        }
    }

    /// `splice` が使えない場合の `pread` と `write`。後から `O_NONBLOCK` になったパイプでも欠けない。
    #[test]
    fn copy_range_with_pread_and_write() {
        use std::os::fd::AsRawFd;
        let data: Vec<u8> = (0..300_000u32).map(|i| (i % 239) as u8).collect();
        let mut input = temp_file("range-in", &data);
        let (mut rd, wr) = pipe();
        // SAFETY: 有効な記述子に対する、ポインタを伴わない fcntl。
        let r = unsafe { libc::fcntl(wr.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) };
        assert_eq!(r, 0);
        let reader = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            let mut got = Vec::new();
            rd.read_to_end(&mut got).unwrap();
            got
        });
        // 入力の終わりで止まり、位置は変えない
        assert_eq!(copy_range(&input, &wr, 100, 400_000), (299_900, Ok(())));
        assert_eq!(input.stream_position().unwrap(), 0);
        drop(wr);
        assert!(reader.join().unwrap() == data[100..]);

        let (rd, wr) = pipe();
        drop(rd);
        let broken = Err(Outcome::BrokenPipe);
        assert_eq!(copy_range(&input, &wr, 0, 10), (0, broken));
        // 書き込み用の記述子からは読めない
        let read_error = Err(Outcome::ReadFailed(libc::EBADF));
        let output = File::options().write(true).open("/dev/null").unwrap();
        assert_eq!(copy_range(&output, &output, 0, 10), (0, read_error));
        let write_error = Err(Outcome::WriteFailed(libc::EBADF));
        let read_only = File::open("/dev/null").unwrap();
        assert_eq!(copy_range(&input, &read_only, 0, 10), (0, write_error));
    }

    #[test]
    fn closed_pipe_is_broken_pipe() {
        let input = temp_file("epipe-in", &[b'x'; 100_000]);
        let (rd, wr) = pipe();
        drop(rd);
        assert_eq!(copy(&input, &wr), Outcome::BrokenPipe);
    }

    #[test]
    fn file_to_dev_null_with_sendfile() {
        let mut input = temp_file("sendfile-in", &[b'y'; 100_000]);
        let null = std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/null")
            .unwrap();
        assert_eq!(copy(&input, &null), Outcome::Done);
        assert_eq!(input.stream_position().unwrap(), 100_000);
    }

    #[test]
    fn append_mode_output_falls_back_without_consuming_input() {
        let mut input = temp_file("append-in", b"hello");
        let path =
            std::env::temp_dir().join(format!("fsh-fastcopy-{}-append-out", std::process::id()));
        std::fs::write(&path, b"").unwrap();
        let output = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        let _ = std::fs::remove_file(&path);
        // copy_file_range は O_APPEND の出力先を受け付けない (EBADF)
        assert_eq!(copy(&input, &output), Outcome::Fallback);
        assert_eq!(input.stream_position().unwrap(), 0);
    }

    #[test]
    fn empty_input_falls_back() {
        let input = temp_file("empty-in", b"");
        let output = temp_file("empty-out", b"");
        assert_eq!(copy(&input, &output), Outcome::Fallback);
    }

    fn read_all(f: &mut File) -> Vec<u8> {
        f.seek(SeekFrom::Start(0)).unwrap();
        let mut got = Vec::new();
        f.read_to_end(&mut got).unwrap();
        got
    }

    #[test]
    fn limited_file_to_file_stops_at_limit() {
        let data: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        let mut input = temp_file("lim-in", &data);
        input.seek(SeekFrom::Start(5)).unwrap();
        let mut output = temp_file("lim-out", b"");
        assert_eq!(
            copy_limited(&input, &output, 12_345),
            (Outcome::Done, 12_345)
        );
        assert_eq!(input.stream_position().unwrap(), 5 + 12_345);
        assert_eq!(read_all(&mut output), &data[5..5 + 12_345]);
    }

    #[test]
    fn limited_beyond_eof_and_zero() {
        let data = [b'z'; 1000];
        let mut input = temp_file("lim-eof-in", &data);
        let mut output = temp_file("lim-eof-out", b"");
        assert_eq!(
            copy_limited(&input, &output, u64::MAX),
            (Outcome::Done, 1000)
        );
        assert_eq!(read_all(&mut output), data);
        assert_eq!(input.stream_position().unwrap(), 1000);
        // 上限 0 は何もしない
        input.seek(SeekFrom::Start(0)).unwrap();
        assert_eq!(copy_limited(&input, &output, 0), (Outcome::Done, 0));
        assert_eq!(input.stream_position().unwrap(), 0);
        // 空の入力は確かめるため Fallback
        let empty = temp_file("lim-empty", b"");
        assert_eq!(copy_limited(&empty, &output, 10), (Outcome::Fallback, 0));
    }

    #[test]
    fn limited_pipe_input_does_not_overconsume() {
        let (mut rd, mut wr) = pipe();
        wr.write_all(b"0123456789abcdef").unwrap();
        drop(wr);
        let mut output = temp_file("lim-pipe-out", b"");
        assert_eq!(copy_limited(&rd, &output, 10), (Outcome::Done, 10));
        assert_eq!(read_all(&mut output), b"0123456789");
        let mut rest = Vec::new();
        rd.read_to_end(&mut rest).unwrap();
        assert_eq!(rest, b"abcdef");
    }

    #[test]
    fn limited_file_to_pipe_large() {
        let data: Vec<u8> = (0..500_000u32).map(|i| (i % 241) as u8).collect();
        let input = temp_file("lim-splice-in", &data);
        let (mut rd, wr) = pipe();
        let reader = std::thread::spawn(move || {
            let mut got = Vec::new();
            rd.read_to_end(&mut got).unwrap();
            got
        });
        assert_eq!(copy_limited(&input, &wr, 300_001), (Outcome::Done, 300_001));
        drop(wr);
        assert_eq!(reader.join().unwrap(), &data[..300_001]);
    }

    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex, MutexGuard};
    use std::time::{Duration, Instant};

    /// SIGUSR1 を使うテストを直列にするロック (ハンドラーはプロセス全体で共有のため)。
    static SIGUSR1_LOCK: Mutex<()> = Mutex::new(());
    /// SIGUSR1 のハンドラーが立てるフラグ (dd のシグナルのフラグに相当)。
    static SIGNALED: AtomicBool = AtomicBool::new(false);

    extern "C" fn set_signaled(_: libc::c_int) {
        SIGNALED.store(true, Ordering::SeqCst);
    }

    /// SIGUSR1 に SA_RESTART なしのハンドラー (dd と同じ設定) を設定し、このスレッドの
    /// SIGUSR1 のブロックを解除する。破棄するときに元のハンドラーとマスクに戻す。
    struct Sigusr1Guard {
        old_action: libc::sigaction,
        old_mask: crate::signal::SigMask,
        _lock: MutexGuard<'static, ()>,
    }

    impl Sigusr1Guard {
        fn install() -> Sigusr1Guard {
            let lock = SIGUSR1_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            SIGNALED.store(false, Ordering::SeqCst);
            // 親が SIGUSR1 をブロックしたまま exec した場合でも届くようにする
            let old_mask = crate::signal::SigMask::current().unwrap();
            let mut mask = old_mask;
            mask.remove(libc::SIGUSR1);
            mask.set_current().unwrap();
            // SAFETY: sigaction 構造体はゼロ初期化が有効な値で、ハンドラーは
            // アトミック変数に書くだけ (async-signal-safe)。元の設定を old_action に受け取る。
            let old_action = unsafe {
                let mut sa: libc::sigaction = std::mem::zeroed();
                sa.sa_sigaction = set_signaled as extern "C" fn(libc::c_int) as libc::sighandler_t;
                sa.sa_flags = 0;
                libc::sigemptyset(&mut sa.sa_mask);
                let mut old: libc::sigaction = std::mem::zeroed();
                assert_eq!(libc::sigaction(libc::SIGUSR1, &sa, &mut old), 0);
                old
            };
            Sigusr1Guard {
                old_action,
                old_mask,
                _lock: lock,
            }
        }
    }

    impl Drop for Sigusr1Guard {
        fn drop(&mut self) {
            // SAFETY: install で受け取った元の設定に戻す。
            unsafe { libc::sigaction(libc::SIGUSR1, &self.old_action, std::ptr::null_mut()) };
            let _ = self.old_mask.set_current();
        }
    }

    fn signaled() -> bool {
        SIGNALED.load(Ordering::SeqCst)
    }

    #[test]
    fn interruptible_returns_on_eintr_and_resumes() {
        let _guard = Sigusr1Guard::install();
        let data: Vec<u8> = (0..4_000_000u32).map(|i| (i % 239) as u8).collect();
        let input = temp_file("eintr-in", &data);
        // 読み手が読まないパイプ: 容量を満たした後の splice はブロックする
        let (mut rd, wr) = pipe();
        let done = Arc::new(AtomicBool::new(false));
        // SAFETY: 引数を取らず、常に成功する。
        let target = unsafe { libc::pthread_self() };
        let killer = std::thread::spawn({
            let done = Arc::clone(&done);
            move || {
                while !done.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(20));
                    // SAFETY: target は join されるまで生きているテストのスレッド
                    // (done を立てるまで終わらない)。
                    unsafe { libc::pthread_kill(target, libc::SIGUSR1) };
                }
            }
        });
        let (outcome, first) = copy_limited_interruptible(&input, &wr, u64::MAX, signaled);
        done.store(true, Ordering::Release);
        killer.join().unwrap();
        assert_eq!(outcome, Interruptible::Interrupted);
        assert!(first > 0 && first < data.len() as u64, "first = {first}");
        let mut pos = &input;
        assert_eq!(pos.stream_position().unwrap(), first);

        // 読み手を動かして続きを転送すると、全体が欠けずに届く
        let reader = std::thread::spawn(move || {
            let mut got = Vec::new();
            rd.read_to_end(&mut got).unwrap();
            got
        });
        SIGNALED.store(false, Ordering::SeqCst);
        let (outcome, rest) = copy_limited_interruptible(&input, &wr, u64::MAX, signaled);
        drop(wr);
        assert_eq!(outcome, Interruptible::Finished(Outcome::Done));
        assert_eq!(first + rest, data.len() as u64);
        assert_eq!(reader.join().unwrap(), data);
    }

    /// 転送中 (ブロックしていない間) に届き、EINTR にならなかったシグナルにも、
    /// 次の転送の後で気づいて戻る。読み手が `pause` ごとに休む場合を調べる。
    ///
    /// 同じ入力を先頭から `limit` まで転送することを、シグナルを送り終えるまで繰り返す。
    /// `pending()` が真を返したのに `Finished` で戻ったら失敗にする。最後の `pending()` の
    /// 後から戻るまでの間 (スレッドが横取りされた場合など) にシグナルが届いて、フラグが
    /// 立ったまま `Finished` で戻るのは避けられないため、少数なら許す。
    fn check_signal_noticed_during_transfer(name: &str, pause: Duration) {
        const SIGNALS: u32 = 20;
        const LEN: usize = 8 << 20;
        let _guard = Sigusr1Guard::install();
        let mut input = temp_file(name, &vec![b'q'; LEN]);
        let (mut rd, wr) = pipe();
        let reader = std::thread::spawn(move || {
            let mut buf = vec![0; 64 << 10];
            let mut total = 0u64;
            loop {
                match rd.read(&mut buf).unwrap() {
                    0 => return total,
                    n => total += n as u64,
                }
                if !pause.is_zero() {
                    std::thread::sleep(pause);
                }
            }
        });
        // 1 つ送るごとに、テストのスレッドが処理するまで待ってから次を送る。
        // 戻り値は送ってから処理されるまでの最大の時間
        let handled = Arc::new(AtomicU32::new(0));
        // SAFETY: 引数を取らず、常に成功する。
        let target = unsafe { libc::pthread_self() };
        let killer = std::thread::spawn({
            let handled = Arc::clone(&handled);
            move || {
                let mut max_latency = Duration::ZERO;
                for i in 0..SIGNALS {
                    std::thread::sleep(Duration::from_millis(3 + u64::from(i % 7)));
                    let sent = Instant::now();
                    // SAFETY: target は join されるまで生きているテストのスレッド
                    // (handled が SIGNALS に達するまで転送のループを抜けない)。
                    unsafe { libc::pthread_kill(target, libc::SIGUSR1) };
                    while handled.load(Ordering::SeqCst) <= i {
                        if sent.elapsed() > Duration::from_secs(10) {
                            return None;
                        }
                        std::thread::sleep(Duration::from_micros(200));
                    }
                    max_latency = max_latency.max(sent.elapsed());
                }
                Some(max_latency)
            }
        });
        let mut total = 0u64;
        let mut late = 0u32;
        let mut after_last_check = 0u32;
        let seen = AtomicBool::new(false);
        let pending = || {
            let f = signaled();
            if f {
                seen.store(true, Ordering::SeqCst);
            }
            f
        };
        let mut remaining = 0u64;
        let deadline = Instant::now() + Duration::from_secs(30);
        while handled.load(Ordering::SeqCst) < SIGNALS && Instant::now() < deadline {
            if remaining == 0 {
                input.seek(SeekFrom::Start(0)).unwrap();
                remaining = LEN as u64;
            }
            seen.store(false, Ordering::SeqCst);
            let (outcome, n) = copy_limited_interruptible(&input, &wr, remaining, pending);
            total += n;
            remaining -= n;
            let flag = SIGNALED.swap(false, Ordering::SeqCst);
            match outcome {
                Interruptible::Interrupted => assert!(flag),
                Interruptible::Finished(outcome) => {
                    assert_eq!(outcome, Outcome::Done);
                    assert_eq!(remaining, 0);
                    if seen.load(Ordering::SeqCst) {
                        // pending() が真だったのに続けた
                        late += 1;
                    } else if flag {
                        after_last_check += 1;
                    }
                }
            }
            if flag {
                handled.fetch_add(1, Ordering::SeqCst);
            }
        }
        let max_latency = killer.join().unwrap().expect("signal not handled");
        drop(wr);
        assert_eq!(late, 0, "pending() was true but returned Finished");
        assert!(
            after_last_check * 4 <= SIGNALS,
            "signals noticed only after Finished: {after_last_check}"
        );
        assert_eq!(handled.load(Ordering::SeqCst), SIGNALS);
        assert_eq!(reader.join().unwrap(), total);
        // 1 回の splice (最大 256 KiB) の間に気づくはず。負荷に備えて余裕を持たせる
        assert!(max_latency < Duration::from_secs(2), "{max_latency:?}");
    }

    /// 転送中 (ブロックしていないとき) に処理されたシグナルを見落とさないことを確かめる。
    /// 転送後の `pending()` の確認が無い不具合は、主にこのテストで見つかる。
    #[test]
    fn interruptible_notices_signal_with_fast_reader() {
        check_signal_noticed_during_transfer("fast-in", Duration::ZERO);
    }

    /// ブロックと転送が入れ替わる場合も、シグナルに気づくまでの遅れが小さいことを確かめる。
    /// 転送のほとんどはブロック中のシグナルで EINTR になるため、転送後の確認の不具合は
    /// このテストでは見つけにくい (そちらは速い読み手のテストで確かめる)。
    #[test]
    fn interruptible_notices_signal_with_slow_reader() {
        check_signal_noticed_during_transfer("slow-in", Duration::from_millis(1));
    }

    #[test]
    fn interruptible_zero_limit_and_empty() {
        let input = temp_file("int-empty-in", b"");
        let output = temp_file("int-empty-out", b"");
        assert_eq!(
            copy_limited_interruptible(&input, &output, 0, || false),
            (Interruptible::Finished(Outcome::Done), 0)
        );
        assert_eq!(
            copy_limited_interruptible(&input, &output, 10, || false),
            (Interruptible::Finished(Outcome::Fallback), 0)
        );
    }
}
