#!/usr/bin/env bash
# 確認用のスクリプトは単一引用符で囲んで各シェルに渡す
# shellcheck disable=SC2016
# 展開したポータブル版の起動スクリプト (activate / activate.fish) を確認する。
#
#   dist/test/smoke.sh <展開したフォルダ>
#
# bash (と、入っていれば zsh・fish) で、有効化で bin/ が PATH の先頭に来て
# `cat --version` が fast-shell になること、二重に有効化しても PATH が重複しないこと、
# 子シェルで別のフォルダを有効にすると入れ替わること、無効化で PATH・プロンプトが
# 元に戻ることを確認する。リリース用ワークフローから使う。
# 空白・記号を含むパスでも動くことを確かめるため、フォルダのパスはスクリプトに埋め込まず
# 環境変数 (FSH_ROOT 等) で渡す。
set -euo pipefail

if [ $# -ne 1 ]; then
    echo "usage: $0 <extracted-dir>" >&2
    exit 2
fi
root=$(CDPATH='' cd -P -- "$1" && pwd -P)
export FSH_ROOT=$root
# 子シェルで別のフォルダ (別のバージョン) を有効にする確認用の複製 (名前に空白・記号を含める)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export FSH_OTHER="$tmp/other ver & \$(x) 'q'"
cp -R "$root" "$FSH_OTHER"
FSH_OTHER=$(CDPATH='' cd -P -- "$FSH_OTHER" && pwd -P)

fail=0
run() {
    local shell=$1 script=$2
    echo "--- $shell"
    if "$shell" -c "$script"; then
        echo "ok: $shell"
    else
        echo "FAILED: $shell" >&2
        fail=1
    fi
}

# bash と zsh で共通の確認 (sh の構文で書く)
posix_check='
set -e
die() { echo "error: $*" >&2; exit 1; }
PS1="orig> "
before_path=$PATH
. "$FSH_ROOT/activate"
# Git Bash では .exe が付かないことがある
case $(command -v cat) in
    "$FSH_ROOT/bin/cat" | "$FSH_ROOT/bin/cat.exe") ;;
    *) die "cat is $(command -v cat)" ;;
esac
cat --version | head -n 1 | grep -q "(fast-shell)" || die "cat --version: $(cat --version)"
[ "$FAST_SHELL_HOME" = "$FSH_ROOT" ] || die "FAST_SHELL_HOME=$FAST_SHELL_HOME"
[ "$PS1" = "(fast-shell) orig> " ] || die "PS1=$PS1"
[ "$PATH" = "$FSH_ROOT/bin:$before_path" ] || die "PATH=$PATH"
# 二重に有効化しても重複しない
. "$FSH_ROOT/activate"
[ "$PATH" = "$FSH_ROOT/bin:$before_path" ] || die "PATH after second activate=$PATH"
[ "$PS1" = "(fast-shell) orig> " ] || die "PS1 after second activate=$PS1"
# 子シェルでも有効 (PATH が引き継がれる)。子で有効化し直しても重複せず、
# 別のフォルダで有効にすると元のフォルダの bin は取り除かれる (値は環境変数で渡す)
export FSH_BEFORE_PATH="$before_path"
__SHELL__ -c ". \"\$FSH_ROOT/activate\" && [ \"\$PATH\" = \"\$FSH_ROOT/bin:\$FSH_BEFORE_PATH\" ]" || die "child shell"
__SHELL__ -c ". \"\$FSH_OTHER/activate\" && [ \"\$PATH\" = \"\$FSH_OTHER/bin:\$FSH_BEFORE_PATH\" ] && [ \"\$FAST_SHELL_HOME\" = \"\$FSH_OTHER\" ]" || die "child shell (other version)"
# venv の activate と同じ呼び方では無効にならない
deactivate nondestructive
[ "$PATH" = "$FSH_ROOT/bin:$before_path" ] || die "deactivate nondestructive changed PATH"
deactivate
[ "$PATH" = "$before_path" ] || die "PATH after deactivate=$PATH"
[ "$PS1" = "orig> " ] || die "PS1 after deactivate=$PS1"
[ -z "${FAST_SHELL_HOME:-}" ] || die "FAST_SHELL_HOME remains"
! command -v fast-shell-deactivate >/dev/null 2>&1 || die "fast-shell-deactivate remains"
! command -v deactivate >/dev/null 2>&1 || die "deactivate remains"
if command -v cat >/dev/null 2>&1; then
    ! cat --version 2>/dev/null | grep -q "(fast-shell)" || die "cat is still fast-shell"
fi
# 他の deactivate (venv 等) がある場合は上書きしない
deactivate() { echo other; }
. "$FSH_ROOT/activate"
[ "$(deactivate)" = other ] || die "deactivate was overwritten"
fast-shell-deactivate
[ "$(deactivate)" = other ] || die "deactivate was removed"
[ "$PATH" = "$before_path" ] || die "PATH after fast-shell-deactivate=$PATH"
# 実行した (source しなかった) 場合は失敗する
if __SHELL__ "$FSH_ROOT/activate" 2>/dev/null; then die "executing activate succeeded"; fi
'

# __SHELL__ は確認するシェル自身に置き換える
run_posix() {
    local shell=$1
    run "$shell" "${posix_check//__SHELL__/$shell}"
}

run_posix bash
# macOS の /bin/bash は 3.2 (PATH 上の bash は Homebrew の新しい版のことがある)
if [ "$(uname -s)" = Darwin ]; then
    run_posix /bin/bash
fi
if command -v zsh >/dev/null 2>&1; then
    run_posix zsh
else
    echo "skip: zsh not found"
fi

if command -v fish >/dev/null 2>&1; then
    run fish '
function die; echo "error: $argv" >&2; exit 1; end
function fish_prompt; echo -n "orig> "; end
set -l before_path $PATH
source $FSH_ROOT/activate.fish
test (command -v cat) = $FSH_ROOT/bin/cat; or die "cat is "(command -v cat)
cat --version | head -n 1 | string match -q "*(fast-shell)*"; or die "cat --version"
test "$FAST_SHELL_HOME" = $FSH_ROOT; or die "FAST_SHELL_HOME"
test (fish_prompt) = "(fast-shell) orig> "; or die "prompt: "(fish_prompt)
test (string join : $PATH) = (string join : $FSH_ROOT/bin $before_path); or die "PATH=$PATH"
source $FSH_ROOT/activate.fish
test (string join : $PATH) = (string join : $FSH_ROOT/bin $before_path); or die "PATH after second activate=$PATH"
test (fish_prompt) = "(fast-shell) orig> "; or die "prompt after second activate: "(fish_prompt)
set -gx FSH_BEFORE_PATH $before_path
fish -c "source \$FSH_ROOT/activate.fish; and test (string join : \$PATH) = (string join : \$FSH_ROOT/bin \$FSH_BEFORE_PATH)"; or die "child shell"
fish -c "source \$FSH_OTHER/activate.fish; and test (string join : \$PATH) = (string join : \$FSH_OTHER/bin \$FSH_BEFORE_PATH); and test \$FAST_SHELL_HOME = \$FSH_OTHER"; or die "child shell (other version)"
deactivate nondestructive
test (string join : $PATH) = (string join : $FSH_ROOT/bin $before_path); or die "deactivate nondestructive changed PATH"
deactivate
test (string join : $PATH) = (string join : $before_path); or die "PATH after deactivate=$PATH"
test (fish_prompt) = "orig> "; or die "prompt after deactivate: "(fish_prompt)
set -q FAST_SHELL_HOME; and die "FAST_SHELL_HOME remains"
functions -q fast-shell-deactivate; and die "fast-shell-deactivate remains"
functions -q deactivate; and die "deactivate remains"
function deactivate; echo other; end
source $FSH_ROOT/activate.fish
test (deactivate) = other; or die "deactivate was overwritten"
fast-shell-deactivate
test (deactivate) = other; or die "deactivate was removed"
test (string join : $PATH) = (string join : $before_path); or die "PATH after fast-shell-deactivate"
true
'
else
    echo "skip: fish not found"
fi

# stdbuf が同梱の libstdbuf を見つけて COMMAND に読み込ませること (Linux のみ。macOS は SIP で
# システムのプログラムには効かないため確かめない)
if [ "$(uname -s)" = Linux ]; then
    echo "--- stdbuf"
    # LD_PRELOAD は bin/../libexec/... の形になるので、同じファイルかで確かめる
    if out=$("$root/bin/stdbuf" -oL sh -c 'printf "%s\n%s" "$LD_PRELOAD" "$_STDBUF_O"') &&
        [ "$(printf '%s\n' "$out" | sed -n 2p)" = L ] &&
        [ "$(printf '%s\n' "$out" | sed -n 1p)" -ef "$root/libexec/fast-shell/libstdbuf.so" ]; then
        echo "ok: stdbuf"
    else
        echo "FAILED: stdbuf: ${out:-}" >&2
        fail=1
    fi
fi

exit "$fail"
