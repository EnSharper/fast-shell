#!/usr/bin/env bash
# hyperfine の --prepare から呼ぶ、各回の前の状態づくり。作業場所は $D/w。
#
#   prep.sh clean            w を空にする
#   prep.sh one              w に空のファイル a・one を作る
#   prep.sh copy SRC         w を空にし、$D/SRC を w/SRC に複写する
#   prep.sh files N          w/files に空のファイル N 個、空の w/dst を作る
#   prep.sh dirs N           w/d に空のディレクトリ N 個を作る
#   prep.sh deep N           w/x/x/.../x (N 階層) を作る
#   prep.sh sync             書き戻しを済ませる (大きなファイルを書く計測の前)
set -euo pipefail
cd "${D:?}"
cmd=$1
shift

# w を作り直す。BENCH_WORK があれば、そこ (tmpfs) へのシンボリックリンクにする
newwork() {
	rm -rf w
	if [[ -n ${BENCH_WORK:-} ]]; then
		rm -rf "$BENCH_WORK"
		mkdir -p "$BENCH_WORK"
		ln -s "$BENCH_WORK" w
	else
		mkdir w
	fi
}
case $cmd in
clean)
	newwork
	;;
one)
	newwork
	: > w/a
	: > w/one
	;;
copy)
	newwork
	/usr/bin/cp -r "$1" w/
	sync
	;;
files)
	newwork
	mkdir -p w/files w/dst
	(cd w/files && seq -f 'f%05g' "$1" | xargs -r touch)
	;;
dirs)
	newwork
	mkdir -p w/d
	(cd w/d && seq "$1" | xargs mkdir)
	;;
deep)
	newwork
	p=w$(printf '/x%.0s' $(seq "$1"))
	mkdir -p "$p"
	;;
sync)
	sync
	;;
*)
	echo "prep.sh: unknown command: $cmd" >&2
	exit 1
	;;
esac
