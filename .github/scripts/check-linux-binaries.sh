#!/usr/bin/env bash
# glibc の Linux 向けの実行ファイルを検査する。
#
#   .github/scripts/check-linux-binaries.sh <ディレクトリ>
#
# <ディレクトリ> (target/<target>/debug や release) の直下の実行ファイルをすべて調べ、次のいずれかに
# 当たれば失敗する。共有ライブラリ (*.so) は除く (libstdbuf は fsh-common に依存しないため、std に
# リンクする debug では libgcc_s に依存する。release の libstdbuf は no_std)。
#
# 1. NEEDED に libgcc_s.so がある。
#    fast-shell は巻き戻しの関数を libgcc_eh.a から静的にリンクし、libgcc_s.so を読み込まない
#    (libgcc_s.so のコンストラクタが cpuid を実行し、VM では起動が 0.1 ms ほど遅くなるため。
#    crates/fsh-common/src/lib.rs を参照)。この仕組みはリンクの順序に依存するので、rustc などの
#    更新で効かなくなっていないかを確かめる。
# 2. 要求する glibc の版 (.gnu.version_r の GLIBC_x.y。WEAK の印の無いもの) の最大が MAX_GLIBC (既定 2.34) を超える。
#    docs/install.md の対応環境 (glibc 2.34 以降) を守るため。GCC 12 以降の libgcc_eh.a は
#    _dl_find_object (GLIBC_2.35) を参照するので、GCC 11 でリンクする必要がある (ci.yml・release.yml)。
# 3. 32 ビットの実行ファイルが、大きさ・i ノード番号・時刻が 32 ビットの版の関数 (NARROW) を参照している。
#    libc クレートの `stat`・`open`・`lseek` などは 32 ビットの glibc では LFS でない版に結び付き、2 GiB 以上の
#    ファイルなどで EOVERFLOW になる。`utimensat`・`localtime_r` などは `time_t` が 32 ビットの版に結び付き、
#    2038 年より後の時刻を扱えない。`fsh_common::time64` の関数か、libc クレートの `lseek64` などを使う。
#    問題が無いと分かっている参照は ALLOWED に理由と共に書く。
#
#    `stat64`・`lstat64`・`fstat64`・`clock_gettime` (大きさは 64 ビットだが、時刻が 32 ビットの版) は、std が
#    `statx`・`__clock_gettime64` を使えないときの代わりとして参照するので、ここでは調べられない。
#    fast-shell のコードでは `fsh_common::time64` の `stat`・`lstat`・`fstat`・`clock_gettime` を使うこと。
#    次のものも、std が参照するか、参照だけでは問題かどうかが分からないので調べない。
#    - `clock_nanosleep`: std の `thread::sleep` が使う (今からの時間なので 2038 年の問題は無い)。
#      日時を指定して待つときは使わないこと。
#    - `fcntl`: std が全コマンドで使う (`F_GETFD`・`F_DUPFD_CLOEXEC` など)。ロックの範囲
#      (`struct flock`) は大きさが 32 ビットの版になるので、渡さないこと。
#    - `ioctl`・`prctl`: 引数の型が要求の種類で決まる。
#
# 実行ファイルを読めない (readelf が失敗する) 場合も失敗にする (検査をすり抜けないように)。
set -euo pipefail

dir=${1:?usage: $0 <dir>}
max_glibc=${MAX_GLIBC:-2.34}

# 32 ビットの版 (大きさ・i ノード番号)
NARROW="open openat creat stat lstat fstat fstatat __xstat __lxstat __fxstat __fxstatat
    statfs fstatfs statvfs fstatvfs lseek truncate ftruncate fallocate lockf
    posix_fadvise posix_fallocate pread pwrite preadv pwritev preadv2 pwritev2 sendfile mmap
    readdir readdir_r scandir alphasort versionsort getdirentries glob globfree ftw nftw
    fts_open fts_read fts_children fts_set fts_close
    fopen freopen fseeko ftello fgetpos fsetpos tmpfile mkstemp mkostemp mkstemps mkostemps
    getrlimit setrlimit prlimit"
# 32 ビットの版 (時刻)
NARROW+=" fstatat64 utimensat futimens utime utimes futimes lutimes futimesat
    time localtime localtime_r gmtime gmtime_r mktime timegm timelocal ctime ctime_r difftime
    clock_getres clock_settime gettimeofday settimeofday timer_settime timer_gettime
    timerfd_settime timerfd_gettime setitimer getitimer getrusage wait3 wait4
    nanosleep select pselect ppoll pthread_cond_timedwait pthread_mutex_timedlock
    pthread_rwlock_timedrdlock pthread_rwlock_timedwrlock sem_timedwait sigtimedwait recvmmsg
    mq_timedreceive mq_timedsend adjtime"
# 問題が無いと分かっている参照 (<コマンド>:<関数>。`*` はすべてのコマンド)
ALLOWED=(
    # RLIMIT_NOFILE・RLIMIT_AS などの上限の目安を得るだけ。32 ビットに収まらない値は RLIM_INFINITY に
    # 丸められ (エラーにならない)、上限なしとして扱う (fsh_common::fts と sort)
    '*:getrlimit'
    # -k と DURATION のタイマーの長さ (今からの時間) を設定するだけで、日時は扱わない。2^31 秒 (68 年) を
    # 超える長さは切り詰める (crates/timeout/README.md に記載)
    'timeout:timer_settime'
)
n=0
bad=0
for f in "$dir"/*; do
    [[ -f $f && -x $f && $f != *.so ]] || continue
    n=$((n + 1))
    if ! dyn=$(readelf -d "$f" 2>&1); then
        echo "::error::$f を readelf で読めない: $dyn"
        bad=1
        continue
    fi
    if [[ $dyn == *'(NEEDED)'*'[libgcc_s'* ]]; then
        echo "::error::$f が libgcc_s.so に依存している (crates/fsh-common/src/lib.rs を参照)"
        bad=1
    fi
    # 32 ビットの版の関数への参照 (検査の 3)。版の付いた名前 (open@GLIBC_2.0) の @ より前を比べる
    if ! class=$(readelf -h "$f" 2>&1); then
        echo "::error::$f のヘッダーを readelf で読めない: $class"
        bad=1
        continue
    fi
    if [[ $class == *ELF32* ]]; then
        if ! dynsyms=$(nm -D --undefined-only "$f" 2>&1); then
            echo "::error::$f の動的シンボルを nm で読めない: $dynsyms"
            bad=1
            continue
        fi
        while read -r sym; do
            [[ " ${NARROW//$'\n'/ } " == *" $sym "* ]] || continue
            for a in "${ALLOWED[@]}"; do
                [[ $a == "*:$sym" || $a == "${f##*/}:$sym" ]] && continue 2
            done
            echo "::error::$f が 32 ビットの版の $sym を参照している (fsh_common::time64 の関数か、大きさが 64 ビットの版 (lseek64 など) を使う。crates/fsh-common/src/time64.rs を参照)"
            bad=1
        done < <(awk '{ sub(/@.*/, "", $NF); print $NF }' <<<"$dynsyms")
    fi
    # ld.so が起動時に確かめるのは .gnu.version_r (verneed) の版。WEAK の印がある項目は、版が無くても
    # 起動を止めない (glibc の elf/dl-version.c) ので除く
    if ! vers=$(readelf -V "$f" 2>&1); then
        echo "::error::$f の版の情報を readelf で読めない: $vers"
        bad=1
        continue
    fi
    # GLIBC の版の項目をすべて拾う。1 件も拾えなければ (readelf の出力の形が変わった等)、
    # 検査をすり抜けないよう失敗にする (glibc に動的にリンクした実行ファイルには必ずある)
    names=$(grep -E 'Name: GLIBC_[0-9]' <<<"$vers" || true)
    if [[ -z $names ]]; then
        echo "::error::$f の .gnu.version_r から GLIBC の版を読み取れない"
        bad=1
        continue
    fi
    # 上限を超える版 (WEAK の印の無いもの) をそれぞれ調べる
    while read -r ver; do
        [[ -n $ver ]] || continue
        [[ $(printf '%s\n%s\n' "$ver" "$max_glibc" | sort -V | tail -n 1) == "$max_glibc" ]] && continue
        # その版を要求するシンボル (objdump -T の最後の列)
        syms=$(objdump -T "$f" | grep -F "(GLIBC_$ver)" | awk '{print $NF}' | sort -u | tr '\n' ' ') || syms=""
        echo "::error::$f が glibc $ver を要求している: ${syms% } (上限は $max_glibc。docs/install.md と crates/fsh-common/src/lib.rs を参照)"
        bad=1
    done < <(grep -v 'Flags: WEAK' <<<"$names" | sed -n 's/.*Name: GLIBC_\([0-9][0-9.]*\).*/\1/p' | sort -uV)
done
echo "$n 個の実行ファイルを調べた (glibc の上限 $max_glibc)"
if [[ $n -eq 0 ]]; then
    echo "::error::$dir に実行ファイルが無い"
    exit 1
fi
exit "$bad"
