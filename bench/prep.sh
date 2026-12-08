#!/usr/bin/env bash
# hyperfine の --prepare から呼ぶ、各回の前の状態づくり。作業場所は $D/w。
#
#   prep.sh clean            w を空にする
#   prep.sh one              w に空のファイル a・one を作る
#   prep.sh copy SRC         w を空にし、$D/SRC を w/SRC に複写する
#   prep.sh files N          w/files に空のファイル N 個、空の w/dst を作る
#   prep.sh dirs N           w/d に空のディレクトリ N 個を作る
#   prep.sh deep N           w/x/x/.../x (N 階層) を作る
#   prep.sh sync             書き戻しを済ませる
#
# どのコマンドも、作業場所がディスクの上 (BENCH_WORK が空) なら最後に sync する。
set -euo pipefail
cd "${D:?}"
cmd=$1
shift

# w を作り直す。BENCH_WORK があれば、そこ (tmpfs) へのシンボリックリンクにする
newwork() {
	rm -rf w
	if [[ -n ${BENCH_WORK:-} ]]; then
		if [[ $(basename "$BENCH_WORK") != fsh-bench* || $BENCH_WORK != /* ]]; then
			echo "prep.sh: BENCH_WORK ($BENCH_WORK) の名前が想定と違うので消しません" >&2
			exit 1
		fi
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
# ディスクの上の作業場所では、前の回の削除や作成の書き戻しを済ませてから計測する
[[ -z ${BENCH_WORK:-} ]] && sync
exit 0
