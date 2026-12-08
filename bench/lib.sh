# shellcheck shell=bash
# bench/*.sh で共通の設定と関数。source して使う。
#
# 環境変数:
#   BENCH_DATA     入力データの置き場所 (必須。リポジトリの外に置く。中を指定すると止める)
#   FSH_BIN        fast-shell の実行ファイルの場所 (既定: <repo>/target/release)
#   GNU_BIN        GNU coreutils の場所 (既定: /usr/bin)
#   GNU_SRC_BIN    上流の GNU coreutils 9.4 をビルドした src/ (kill・uptime・hostname・uname・arch・df に
#                  使う。/usr/bin の kill・uptime・hostname は procps・net-tools のもの、uname・arch・df は
#                  Ubuntu のパッチで出力が違うため)。未設定ならこれらのケースは飛ばす。
#   BENCH_TMPFS    tmpfs の上の作業場所 (OPTS の tmpfs。既定: /dev/shm/fsh-bench-w。消して作り直すので、
#                  名前は fsh-bench で始めること)
#   BENCH_LOCK     計測を排他するロックファイル (既定: /tmp/fast-shell-bench.lock)
#   BENCH_RESULTS  計測結果 (hyperfine の JSON) の置き場所 (既定: $BENCH_DATA/results)

BENCH_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO_DIR=$(cd "$BENCH_DIR/.." && pwd)
D=${BENCH_DATA:?BENCH_DATA にデータの置き場所を指定してください}
D=$(realpath -m "$D")
if [[ $D/ == "$(realpath "$REPO_DIR")/"* ]]; then
	echo "bench: BENCH_DATA ($D) がリポジトリの中にあります。リポジトリの外を指定してください" >&2
	exit 1
fi
FSH_BIN=${FSH_BIN:-$REPO_DIR/target/release}
GNU_BIN=${GNU_BIN:-/usr/bin}
GNU_SRC_BIN=${GNU_SRC_BIN:-}
BENCH_RESULTS=${BENCH_RESULTS:-$D/results}
BENCH_TMPFS=${BENCH_TMPFS:-/dev/shm/fsh-bench-w}
if [[ $(basename "$BENCH_TMPFS") != fsh-bench* || $BENCH_TMPFS != /* ]]; then
	echo "bench: BENCH_TMPFS ($BENCH_TMPFS) は fsh-bench で始まる名前の絶対パスにしてください" >&2
	exit 1
fi
BENCH_LOCK=${BENCH_LOCK:-/tmp/fast-shell-bench.lock}
PREP="$BENCH_DIR/prep.sh"
export D PREP BENCH_TMPFS

# 上流のビルドを使うコマンド
GNU_SRC_CMDS=" kill uptime hostname uname arch df "

# 実装 (gnu / fsh) ごとの実行ファイルのパス
resolve() {
	local impl=$1 name=$2
	if [[ $impl == fsh ]]; then
		[[ $name == "[" ]] && name=lbracket
		printf '%s/%s' "$FSH_BIN" "$name"
	elif [[ $GNU_SRC_CMDS == *" $name "* ]]; then
		printf '%s/%s' "$GNU_SRC_BIN" "$name"
	elif [[ ! -e $GNU_BIN/$name && -e /usr/sbin/$name ]]; then
		# Ubuntu は chroot を /usr/sbin に置く
		printf '/usr/sbin/%s' "$name"
	else
		printf '%s/%s' "$GNU_BIN" "$name"
	fi
}

# コマンド行の {{name}} を実行ファイルのパスに置き換える。{{fsh:name}}・{{gnu:name}} は
# 計測する側によらず、その実装に置き換える (パイプの読み手を両者で共通にする場合など)
expand_cmd() {
	local impl=$1 s=$2 name
	while [[ $s =~ \{\{([^}]+)\}\} ]]; do
		name=${BASH_REMATCH[1]}
		case $name in
		fsh:* | gnu:*) s=${s//"{{$name}}"/$(resolve "${name%%:*}" "${name#*:}")} ;;
		*) s=${s//"{{$name}}"/$(resolve "$impl" "$name")} ;;
		esac
	done
	printf '%s' "$s"
}

# ケースの一覧 (bench/cases.sh の c の呼び出しで埋まる)
C_CMD=() C_CAT=() C_OPTS=() C_LINE=() C_PREP=() C_POST=()

# c CMD CATEGORY OPTS COMMANDLINE [PREPARE] [POST]
#   CATEGORY: text | file | hash | info | misc
#   OPTS (空白区切り):
#     N          hyperfine -N (シェルを使わない。起動時間の計測)
#     utf8       LC_ALL=C.UTF-8 (既定は LC_ALL=C)
#     in=FILE    標準入力に FILE を与える
#     env=V=X    環境変数を足す
#     runs=K     回数 (既定: N なら 1000 (PREPARE があれば 300)、それ以外は 10 回以上かつ 3 秒以上)
#     i          終了コードが 0 でなくても続ける
#     unshare    unshare -m -u の中で実行する。マウント・ホスト名の名前空間を分けるだけで、ファイルの変更
#                (chown 等) は分けない。状態を変えうる操作 (chroot・chown・chgrp) を、万一マウントや
#                ホスト名に触れても外に及ばない場所で行うための用心 (ファイルは作業用のデータだけを変える)
#     tmpfs      作業場所 w を tmpfs ($BENCH_TMPFS) へのシンボリックリンクにする (ディスクの揺れを除く)
#     sorted     出力の一致を、行を並べ替えて確かめる
#     fuzzy      出力の一致を、数字を 0 に置き換えて確かめる (時刻・負荷が入る出力)
#     grepv=RE   出力の一致の確認で RE に合う行を除く
#     nocheck    出力の一致を確かめない (乱数の名前など。理由を cases.sh に書く)
#     known      出力の違いが README に書いてある既知の差異による (理由を cases.sh に書く)
#   PREPARE: 各回の前に実行するシェルのコマンド (hyperfine --prepare)
#   POST:    出力の一致の確認でだけ、コマンドの後に実行して出力に足す (作ったファイルの確認)
c() {
	C_CMD+=("$1") C_CAT+=("$2") C_OPTS+=("$3") C_LINE+=("$4") C_PREP+=("${5:-}") C_POST+=("${6:-}")
}

# OPTS から値を取り出す: opt_get OPTS KEY → 値 (無ければ空で 1 を返す)
opt_get() {
	local o
	for o in $1; do
		if [[ $o == "$2" ]]; then
			printf '1'
			return 0
		elif [[ $o == "$2="* ]]; then
			printf '%s' "${o#"$2"=}"
			return 0
		fi
	done
	return 1
}

case_id() {
	printf '%03d-%s' "$1" "${C_CMD[$1]}"
}

# ケースを実行してよいか (上流のビルドが無い場合は飛ばす)
case_enabled() {
	local name=${C_CMD[$1]}
	if [[ $GNU_SRC_CMDS == *" $name "* && -z $GNU_SRC_BIN ]]; then
		return 1
	fi
	return 0
}

# ケースの環境変数 (env の引数の形)
case_env() {
	local i=$1 opts=${C_OPTS[$1]} o
	if opt_get "$opts" utf8 >/dev/null; then
		printf '%s\n' LC_ALL=C.UTF-8
	else
		printf '%s\n' LC_ALL=C
	fi
	for o in $opts; do
		[[ $o == env=* ]] && printf '%s\n' "${o#env=}"
	done
	if opt_get "$opts" tmpfs >/dev/null; then
		printf 'BENCH_WORK=%s\n' "$BENCH_TMPFS"
	fi
	: "$i"
}

# 擬似端末 (stty 用)。$D/pty に端末の名前へのシンボリックリンクを作り、保持するプロセスを動かす
PTY_PID=
start_pty() {
	rm -f "$D/pty" "$D/pty.ready"
	python3 -c '
import os, sys, time
m, s = os.openpty()
os.symlink(os.ttyname(s), sys.argv[1])
open(sys.argv[1] + ".ready", "w").close()
time.sleep(86400)
' "$D/pty" &
	PTY_PID=$!
	local n=0
	while [[ ! -e $D/pty.ready ]]; do
		if ((++n > 200)) || ! kill -0 "$PTY_PID" 2>/dev/null; then
			echo "bench: 擬似端末を作れませんでした" >&2
			exit 1
		fi
		sleep 0.05
	done
}

stop_pty() {
	[[ -n $PTY_PID ]] && kill "$PTY_PID" 2>/dev/null
	rm -f "$D/pty" "$D/pty.ready"
	PTY_PID=
}

# 引数で絞り込み (コマンド名かケースの ID。無ければすべて)
selected() {
	local name=${C_CMD[$1]} id a
	id=$(case_id "$1")
	shift
	(($# == 0)) && return 0
	for a in "$@"; do
		[[ $a == "$name" || $a == "$id" ]] && return 0
	done
	return 1
}
