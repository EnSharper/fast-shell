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
    ver=$(sed -n 's/.*Name: GLIBC_\([0-9][0-9.]*\) *Flags: none.*/\1/p' <<<"$vers" | sort -V | tail -n 1)
    if [[ -n $ver && $(printf '%s\n%s\n' "$ver" "$max_glibc" | sort -V | tail -n 1) != "$max_glibc" ]]; then
        echo "::error::$f が glibc $ver を要求している (上限は $max_glibc。docs/install.md と crates/fsh-common/src/lib.rs を参照)"
        objdump -T "$f" | grep "GLIBC_$ver" | sed 's/^/    /' || true
        bad=1
    fi
done
echo "$n 個の実行ファイルを調べた (glibc の上限 $max_glibc)"
if [[ $n -eq 0 ]]; then
    echo "::error::$dir に実行ファイルが無い"
    exit 1
fi
exit "$bad"
