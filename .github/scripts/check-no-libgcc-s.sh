#!/usr/bin/env bash
# 実行ファイルの NEEDED に libgcc_s.so が無いことを確かめる (glibc の Linux 用)。
#
#   .github/scripts/check-no-libgcc-s.sh <ディレクトリ>
#
# <ディレクトリ> (target/<target>/debug や release) の直下の実行ファイルをすべて調べる。共有ライブラリ
# (*.so) は除く (libstdbuf は fsh-common に依存しないため、std にリンクする debug では libgcc_s に依存する)。
#
# fast-shell は巻き戻しの関数を libgcc_eh.a から静的にリンクし、libgcc_s.so を読み込まない
# (libgcc_s.so のコンストラクタが cpuid を実行し、VM では起動が 0.1 ms ほど遅くなるため。
# crates/fsh-common/src/lib.rs を参照)。この仕組みはリンクの順序に依存するので、rustc などの
# 更新で効かなくなっていないかをここで確かめる。
set -euo pipefail

dir=${1:?usage: $0 <dir>}
n=0
bad=0
for f in "$dir"/*; do
    [[ -f $f && -x $f && $f != *.so ]] || continue
    n=$((n + 1))
    if readelf -d "$f" | grep 'NEEDED.*libgcc_s' >/dev/null; then
        echo "::error::$f が libgcc_s.so に依存している (crates/fsh-common/src/lib.rs を参照)"
        bad=1
    fi
done
echo "$n 個の実行ファイルを調べた"
if [[ $n -eq 0 ]]; then
    echo "::error::$dir に実行ファイルが無い"
    exit 1
fi
exit "$bad"
