#!/usr/bin/env bash
# hyperfine で GNU 版と fast-shell 版を比べる。先に bench/check.sh で出力の一致を確かめておくこと。
#
#   BENCH_DATA=... GNU_SRC_BIN=... bench/run.sh [COMMAND...]
#
# ケースごとに $BENCH_RESULTS/ID.json (hyperfine の --export-json) と ID.meta を書く。
# 計測は /tmp/fast-shell-bench.lock で排他する (ほかの計測と同時に走らせない)。
# 表は bench/report.py で作る。
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=bench/lib.sh
. "$here/lib.sh"
# shellcheck source=bench/cases.sh
. "$here/cases.sh"

unset BENCH_WORK
mkdir -p "$BENCH_RESULTS"
trap 'stop_pty' EXIT
cd "$D"
start_pty

# 計測の環境
{
	echo "date: $(date -u '+%Y-%m-%d %H:%M UTC')"
	echo "cpu: $(lscpu | sed -n 's/^Model name: *//p')"
	echo "cpus: $(nproc)"
	echo "mem: $(free -g | awk '/^Mem:/ {print $2 " GiB"}')"
	echo "kernel: $(uname -sr)"
	echo "os: $(. /etc/os-release && echo "$PRETTY_NAME")"
	echo "gnu: $("$GNU_BIN/sort" --version | head -n 1)"
	echo "hyperfine: $(hyperfine --version)"
	echo "rustc: $(rustc --version 2>/dev/null || echo unknown)"
	echo "python3: $(python3 --version)"
	echo "fsh: $("$FSH_BIN/true" --version | head -n 1)"
	echo "commit: $(git -C "$REPO_DIR" rev-parse --short HEAD 2>/dev/null || echo unknown)"
	echo "fs: $(df -T "$D" | awk 'NR == 2 {print $2}')"
} > "$BENCH_RESULTS/env.txt"

# 表に載せる形のコマンド行 ({{name}}・{{gnu:name}}・{{fsh:name}} → name)
display_cmd() {
	local s=$1 name
	while [[ $s =~ \{\{([^}]+)\}\} ]]; do
		name=${BASH_REMATCH[1]}
		s=${s//"{{$name}}"/${name#*:}}
	done
	printf '%s' "$s"
}

# 実装を固定したコマンド (パイプの読み手) の注記: 「読み手は GNU の head」など
display_note() {
	local s=$1 name notes=()
	while [[ $s =~ \{\{([^}]+)\}\} ]]; do
		name=${BASH_REMATCH[1]}
		case $name in
		gnu:*) notes+=("読み手は GNU の ${name#gnu:}") ;;
		fsh:*) notes+=("読み手は fast-shell の ${name#fsh:}") ;;
		esac
		s=${s//"{{$name}}"/}
	done
	local out="" n
	for n in "${notes[@]}"; do out+=${out:+、}$n; done
	printf '%s' "$out"
}

for i in "${!C_CMD[@]}"; do
	selected "$i" "$@" || continue
	case_enabled "$i" || continue
	id=$(case_id "$i")
	opts=${C_OPTS[$i]}
	args=(--style basic --export-json "$BENCH_RESULTS/$id.json" --output=pipe)
	if opt_get "$opts" N >/dev/null; then
		args+=(-N --warmup 50)
		if [[ -n ${C_PREP[$i]} ]]; then runs=300; else runs=1000; fi
	else
		args+=(--warmup 2)
		runs=
	fi
	# hyperfine 2.0 は既定でシェルを使わない。パイプ・展開・ワイルドカードを含むケースだけシェル (sh) で
	# 実行する (シェルの起動時間は hyperfine が差し引く)
	if ! opt_get "$opts" N >/dev/null && [[ ${C_LINE[$i]} == *['|$*<>']* ]]; then
		args+=(--shell=default)
	fi
	if r=$(opt_get "$opts" runs); then runs=$r; fi
	# 既定では hyperfine に任せる (10 回以上、かつ 3 秒以上になるまで)
	if [[ -n $runs ]]; then args+=(--runs "$runs"); else args+=(--min-runs 10); fi
	input=$(opt_get "$opts" in) && args+=(--input "$input")
	opt_get "$opts" i >/dev/null && args+=(-i)
	[[ -n ${C_PREP[$i]} ]] && args+=(--prepare "${C_PREP[$i]}")
	args+=(-n GNU "$(expand_cmd gnu "${C_LINE[$i]}")" -n fast-shell "$(expand_cmd fsh "${C_LINE[$i]}")")
	wrap=()
	opt_get "$opts" unshare >/dev/null && wrap=(unshare -m -u)
	mapfile -t envs < <(case_env "$i")
	{
		printf 'cmd\t%s\n' "${C_CMD[$i]}"
		printf 'cat\t%s\n' "${C_CAT[$i]}"
		printf 'line\t%s\n' "$(display_cmd "${C_LINE[$i]}")"
		printf 'note\t%s\n' "$(display_note "${C_LINE[$i]}")"
		printf 'opts\t%s\n' "$opts"
		printf 'env\t%s\n' "${envs[*]}"
	} > "$BENCH_RESULTS/$id.meta"
	echo "=== $id: $(display_cmd "${C_LINE[$i]}") [${envs[*]}]"
	flock "$BENCH_LOCK" env "${envs[@]}" "${wrap[@]}" hyperfine "${args[@]}" 2>&1 |
		grep -E '^(Benchmark|  Time|.*faster|.*±)' || :
done
rm -rf "$D/w" "$BENCH_TMPFS"
