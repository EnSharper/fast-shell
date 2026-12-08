#!/usr/bin/env bash
# 各ケースで、GNU 版と fast-shell 版の出力 (標準出力・終了コード・POST の出力) が一致するかを確かめる。
#
#   BENCH_DATA=... GNU_SRC_BIN=... bench/check.sh [COMMAND...]
#
# 結果は $BENCH_RESULTS/check.tsv (ID・結果) に書く。結果は次のどれか。
#   ok        一致した
#   FAIL      GNU 版が 0 以外で終了した (OPTS に i が無いケース)
#   DIFF      標準出力・終了コード・POST の出力のどれかが違う
#   ok-stderr 標準出力などは一致し、標準エラー出力 (プログラム名を除く) だけが違う
#   known-diff 違うが、README に書いてある既知の差異による (cases.sh の理由を参照)
#   nocheck   確かめない (cases.sh の理由を参照)
set -uo pipefail

here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=bench/lib.sh
. "$here/lib.sh"
# shellcheck source=bench/cases.sh
. "$here/cases.sh"

unset BENCH_WORK
mkdir -p "$BENCH_RESULTS"
out="$BENCH_RESULTS/check.tsv"
tmp=$(mktemp -d)
trap 'stop_pty; rm -rf "$tmp"' EXIT
cd "$D" || exit 1
start_pty

# 1 つの実装で実行し、比べる内容を標準出力に出す (標準エラー出力は $tmp/err.IMPL)
run_impl() {
	local i=$1 impl=$2 opts=${C_OPTS[$1]} line prep post input re
	line=$(expand_cmd "$impl" "${C_LINE[$i]}")
	prep=${C_PREP[$i]}
	post=${C_POST[$i]}
	input=$(opt_get "$opts" in) || input=/dev/null
	local -a envs wrap=()
	mapfile -t envs < <(case_env "$i")
	opt_get "$opts" unshare >/dev/null && wrap=(unshare -m -u)
	[[ -n $prep ]] && env "${envs[@]}" bash -c "$prep"
	{
		env "${envs[@]}" "${wrap[@]}" bash -c "$line" < "$input" 2> "$tmp/err.$impl"
		echo "$?" > "$tmp/exit.$impl"
		echo "exit=$(< "$tmp/exit.$impl")"
	} | if re=$(opt_get "$opts" grepv); then
		grep -av -- "$re"
	elif opt_get "$opts" sorted >/dev/null; then
		LC_ALL=C sort
	elif opt_get "$opts" fuzzy >/dev/null; then
		tr 0-9 0
	else
		cat
	fi | md5sum
	if [[ -n $post ]]; then
		echo "--- post"
		bash -c "$post" 2>&1
	fi
	# 標準エラー出力のプログラム名の前のパスを取り除く (fast-shell はパスを付けない。各 README の
	# 「GNU との差異」を参照)
	local err d
	err=$(< "$tmp/err.$impl")
	for d in "$FSH_BIN" "$GNU_BIN" /usr/sbin ${GNU_SRC_BIN:+"$GNU_SRC_BIN"}; do
		err=${err//"$d/"/}
	done
	printf '%s\n' "$err" > "$tmp/err.$impl"
}

: > "$out"
for i in "${!C_CMD[@]}"; do
	selected "$i" "$@" || continue
	id=$(case_id "$i")
	if ! case_enabled "$i"; then
		printf '%s\tskip\n' "$id" | tee -a "$out"
		continue
	fi
	if opt_get "${C_OPTS[$i]}" nocheck >/dev/null; then
		run_impl "$i" gnu > /dev/null
		run_impl "$i" fsh > /dev/null
		printf '%s\tnocheck\n' "$id" | tee -a "$out"
		continue
	fi
	run_impl "$i" gnu > "$tmp/gnu"
	run_impl "$i" fsh > "$tmp/fsh"
	if [[ $(< "$tmp/exit.gnu") != 0 ]] && ! opt_get "${C_OPTS[$i]}" i >/dev/null; then
		status=FAIL
		cat "$tmp/err.gnu" >&2
	elif ! cmp -s "$tmp/gnu" "$tmp/fsh"; then
		status=DIFF
		opt_get "${C_OPTS[$i]}" known >/dev/null && status=known-diff
		diff "$tmp/gnu" "$tmp/fsh" | head -20 >&2
	elif ! cmp -s "$tmp/err.gnu" "$tmp/err.fsh"; then
		status=ok-stderr
		diff "$tmp/err.gnu" "$tmp/err.fsh" | head -10 >&2
	else
		status=ok
	fi
	printf '%s\t%s\n' "$id" "$status" | tee -a "$out"
done
rm -rf "$D/w" "$BENCH_TMPFS"
