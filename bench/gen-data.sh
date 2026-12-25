#!/usr/bin/env bash
# ベンチマークの入力データを作る。
#
#   BENCH_DATA=/path/to/data bench/gen-data.sh [STEP...]
#
# STEP (gen.py の text・sort・uniq・tsv・join・numbers・binary・trees・utmp・decimal・short・
# log・files16k・version・merge・japanese・blanks・zeros) を指定すると、gen.py はそのステップのデータだけを作り直す
# (乱数の列はステップごとに独立なので、全体を作ったときと同じになる)。
# 派生するデータ (下の「derived」以降) は、STEP の指定によらず毎回すべて作り直す。
# short・log・files16k を足す前に作ったデータに STEP を指定するときは、この 3 つを先に作っておく
# (short-sorted.txt を作るのに short.txt が要るため。例: gen-data.sh short log files16k)。
#
# データ (約 4.1 GiB) はリポジトリの外に置くこと (中なら止める)。計測と同じく root で作る
# (chcon で文脈を付けるため)。派生するデータ (base64 で符号化したもの等) は GNU 版 (/usr/bin) で作る。
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=bench/lib.sh
. "$here/lib.sh"

mkdir -p "$D"
cd "$D"
python3 "$here/gen.py" "$D" "$@"

echo "gen: derived"
/usr/bin/expand tsv.txt > tsv-exp.txt
/usr/bin/base64 rand-256m.bin > rand-256m.b64
/usr/bin/base32 rand-256m.bin > rand-256m.b32
/usr/bin/basenc --base16 rand-64m.bin > rand-64m.b16
LC_ALL=C /usr/bin/numfmt --to=si < nums.txt > si.txt
LC_ALL=C /usr/bin/sort short.txt > short-sorted.txt
# readlink・realpath・pathchk 用の名前の一覧 (シンボリックリンクを含む実在のパス)
find /usr -print0 > list0
# 起動時間の計測で使う小さなファイル
printf 'a\nb\nc\n' > small3.txt
: > empty
# chcon 用に、あらかじめ文脈を付けた木
rm -rf ctree
/usr/bin/cp -r tree ctree
/usr/bin/chcon -R u:r:t:s0 ctree 2>/dev/null || echo "gen: chcon is not available (skip)"
echo "gen: done ($(du -sh "$D" | cut -f1))"
