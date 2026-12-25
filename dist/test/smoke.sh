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
# ":" (PATH の区切り) を含むフォルダは断る。Git Bash では実際の名前にならないので試さない
case $(uname -s) in
    MINGW* | MSYS*) FSH_COLON= ;;
    *)
        FSH_COLON="$tmp/co:lon"
        cp -R "$root" "$FSH_COLON"
        ;;
esac
export FSH_COLON
# bin の無いフォルダも断る
FSH_NOBIN="$tmp/nobin"
mkdir "$FSH_NOBIN"
cp "$root/activate" "$FSH_NOBIN/"
# (Windows 版には activate.fish が無い)
if [ -e "$root/activate.fish" ]; then cp "$root/activate.fish" "$FSH_NOBIN/"; fi
export FSH_NOBIN
# 非 ASCII の文字と制御文字を含むフォルダ (zsh の %x は、これらを別の形で表示する)。
# 制御文字は Windows の名前に使えず、Git Bash には zsh も無いので試さない
case $(uname -s) in
    MINGW* | MSYS*) FSH_NONASCII= ;;
    *)
        FSH_NONASCII="$tmp/日本 é"$'\e[31m'
        cp -R "$root" "$FSH_NONASCII"
        FSH_NONASCII=$(CDPATH='' cd -P -- "$FSH_NONASCII" && pwd -P)
        ;;
esac
export FSH_NONASCII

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
# ":" を含むフォルダと bin の無いフォルダは断り、何も変えない (有効化済みならそのまま使える)
for refused in "$FSH_NOBIN" ${FSH_COLON:+"$FSH_COLON"}; do
    if . "$refused/activate" 2>/dev/null; then die "not refused: $refused"; fi
    [ "$PATH" = "$before_path" ] || die "PATH after a refused folder=$PATH"
    [ -z "${FAST_SHELL_HOME:-}" ] || die "FAST_SHELL_HOME is set by a refused folder"
    ! command -v _fast_shell_path_without >/dev/null 2>&1 || die "a function remains after a refused folder"
    . "$FSH_ROOT/activate"
    if . "$refused/activate" 2>/dev/null; then die "not refused when enabled: $refused"; fi
    [ "$PATH" = "$FSH_ROOT/bin:$before_path" ] || die "a refused folder changed the enabled PATH=$PATH"
    [ "$FAST_SHELL_HOME" = "$FSH_ROOT" ] || die "a refused folder changed FAST_SHELL_HOME=$FAST_SHELL_HOME"
    [ "$PS1" = "(fast-shell) orig> " ] || die "a refused folder changed PS1=$PS1"
    fast-shell-deactivate
    [ "$PATH" = "$before_path" ] || die "PATH after a refused folder and fast-shell-deactivate=$PATH"
done
# 非 ASCII の文字などを含むフォルダでも、ロケールに関わらず有効になる
[ -z "$FSH_NONASCII" ] || LC_ALL=C __SHELL__ -c ". \"\$FSH_NONASCII/activate\" && [ \"\$FAST_SHELL_HOME\" = \"\$FSH_NONASCII\" ]" || die "non-ASCII folder in the C locale"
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
for refused in $FSH_NOBIN $FSH_COLON
    test -n "$refused"; or continue
    source $refused/activate.fish 2>/dev/null; and die "not refused: $refused"
    test (string join : $PATH) = (string join : $before_path); or die "PATH after a refused folder"
    set -q FAST_SHELL_HOME; and die "FAST_SHELL_HOME is set by a refused folder"
    source $FSH_ROOT/activate.fish
    source $refused/activate.fish 2>/dev/null; and die "not refused when enabled: $refused"
    test (string join : $PATH) = (string join : $FSH_ROOT/bin $before_path); or die "a refused folder changed the enabled PATH"
    test "$FAST_SHELL_HOME" = $FSH_ROOT; or die "a refused folder changed FAST_SHELL_HOME"
    test (fish_prompt) = "(fast-shell) orig> "; or die "a refused folder changed the prompt"
    fast-shell-deactivate
    test (string join : $PATH) = (string join : $before_path); or die "PATH after a refused folder and fast-shell-deactivate"
end
true
'
else
    echo "skip: fish not found"
fi

# stdbuf が同梱の libstdbuf を見つけて COMMAND に読み込ませ、その初期化関数が動くこと (Unix のみ)。
# macOS のシステムのプログラム (/bin/sh 等) は SIP で DYLD_* が取り除かれるので、同梱の true・printenv で確かめる。
case $(uname -s) in
    Linux) lib=libstdbuf.so preload=LD_PRELOAD seps=' :' ;;
    Darwin) lib=libstdbuf.dylib preload=DYLD_INSERT_LIBRARIES seps=':' ;;
    *) lib= ;;
esac
if [ -n "$lib" ]; then
    echo "--- stdbuf"
    stdbuf_ok=1
    stdbuf_fail() {
        echo "FAILED: stdbuf: $*" >&2
        stdbuf_ok=0
        fail=1
    }
    # 展開先のパスに区切り文字 (ld.so は空白と `:`、dyld は `:`) があれば、読み込ませずに 125 で終わる
    case $root in
        *["$seps"]*)
            code=0
            err=$(env -u "$preload" LC_ALL=C "$root/bin/stdbuf" -oL "$root/bin/true" 2>&1) || code=$?
            case $code:$err in
                "125:stdbuf: cannot preload "*) ;;
                *) stdbuf_fail "expected 'cannot preload' (125) for '$root': $code: $err" ;;
            esac
            ;;
    esac
    # 区切り文字の無いディレクトリに複製して、実際に読み込まれることを確かめる
    plain=$(mktemp -d)
    trap 'rm -rf "$tmp" "$plain"' EXIT
    mkdir -p "$plain/bin" "$plain/libexec"
    cp "$root/bin/stdbuf" "$root/bin/true" "$root/bin/printenv" "$plain/bin/"
    cp -R "$root/libexec/fast-shell" "$plain/libexec/"
    plain_lib=$plain/libexec/fast-shell/$lib
    # 初期化関数が _STDBUF_O を読んで、不正な値を報告する (同梱の true に直接読み込ませる)
    if ! err=$(env -u "$preload" _STDBUF_O=bad "$preload=$plain_lib" "$plain/bin/true" 2>&1) ||
        [ "$err" != "invalid buffering mode bad for stdout" ]; then
        stdbuf_fail "direct preload: ${err:-}"
    fi
    # stdbuf 経由でも読み込まれる (stdbuf は指定されていない _STDBUF_E をそのまま渡す)
    if ! err=$(env -u "$preload" _STDBUF_E=bad "$plain/bin/stdbuf" -oL "$plain/bin/true" 2>&1) ||
        [ "$err" != "invalid buffering mode bad for stderr" ]; then
        stdbuf_fail "via stdbuf: ${err:-}"
    fi
    # 値が設定され、読み込みでエラーが出ないこと。同じアーキテクチャで SIP の対象でもない同梱の
    # printenv で確かめる (i686 の stdbuf がシステムの 64 ビットの sh に読み込ませると wrong ELF class になる)。
    # LD_PRELOAD は bin/../libexec/... の形になるので、同じファイルかで確かめる
    errfile=$plain/err
    if out=$(env -u "$preload" "$plain/bin/stdbuf" -oL "$plain/bin/printenv" "$preload" _STDBUF_O 2>"$errfile") &&
        [ ! -s "$errfile" ] &&
        [ "$(printf '%s\n' "$out" | sed -n 2p)" = L ] &&
        [ "$(printf '%s\n' "$out" | sed -n 1p)" -ef "$plain_lib" ]; then
        :
    else
        stdbuf_fail "environment: ${out:-} $(cat "$errfile")"
    fi
    if [ "$stdbuf_ok" -eq 1 ]; then
        echo "ok: stdbuf"
    fi
fi

exit "$fail"
