#!/usr/bin/env bash
# glibc の Linux 向けの実行ファイルを検査する。
#
#   .github/scripts/check-linux-binaries.sh <ディレクトリ>
#
# <ディレクトリ> (target/<target>/debug や release) の直下の実行ファイルをすべて調べ、次のどちらかに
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
#
# 実行ファイルを読めない (readelf が失敗する) 場合も失敗にする (検査をすり抜けないように)。
set -euo pipefail

dir=${1:?usage: $0 <dir>}
max_glibc=${MAX_GLIBC:-2.34}
# 一時的に除外する組 (実行ファイル 版 シンボル)。
#
# install (--strip)・sort (--compress-program)・split (--filter) は std の Command::spawn で子を起動し、
# std は pidfd_spawnp・pidfd_getpid (GLIBC_2.39) を弱い参照で使う。シンボルは弱いが、.gnu.version_r の
# GLIBC_2.39 の項目に WEAK の印が無いため、glibc 2.39 未満では起動できない可能性がある (v0.1.0-alpha.2
# からある問題で、起動時間の変更とは関係ない)。別の課題で直すまで、この 3 本のこの版・このシンボルに
# 限って除外する。それ以外のシンボルや版が上限を超えれば失敗にする。libgcc_s の検査は除外しない。
# 利用者向けには docs/install.md の既知の問題に書いている (直したら、そこと一緒にこの一覧を消す)。
EXEMPT=(
    "install 2.39 pidfd_getpid pidfd_spawnp"
    "sort 2.39 pidfd_getpid pidfd_spawnp"
    "split 2.39 pidfd_getpid pidfd_spawnp"
)

# is_exempt <実行ファイルの名前> <版> <シンボル (空白区切り)>:
# 版が一致し、シンボルがすべて除外の一覧に含まれていれば真
is_exempt() {
    local name=$1 ver=$2 syms=$3 entry sym
    local -a e
    # シンボルが分からない (空の) ときは除外しない
    [[ -n $syms ]] || return 1
    for entry in "${EXEMPT[@]}"; do
        read -r -a e <<<"$entry"
        [[ ${e[0]} == "$name" && ${e[1]} == "$ver" ]] || continue
        for sym in $syms; do
            [[ " ${e[*]:2} " == *" $sym "* ]] || return 1
        done
        return 0
    done
    return 1
}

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
        if is_exempt "$(basename "$f")" "$ver" "$syms"; then
            echo "::warning::$f が glibc $ver を要求している (${syms% })。一時的に除外している (このスクリプトの EXEMPT を参照)"
            continue
        fi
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
