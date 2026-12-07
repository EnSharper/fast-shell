#!/usr/bin/env bash
# ポータブル版のアーカイブを作る (リリース用ワークフローとローカルでの再現に使う)。
#
#   dist/package.sh <target> [<出力先ディレクトリ>]
#
# 事前に `cargo build --release --locked --workspace --target <target>` でビルドしておく。
# リポジトリのルートで実行する。出力先 (既定は target/dist) に次のものを作る。
#
#   fast-shell-<version>-<target>/             展開後と同じ構成のディレクトリ
#     bin/                                     各コマンド (cat, head, ...。Windows は .exe)
#     libexec/fast-shell/                      stdbuf が読み込ませる libstdbuf.so (macOS は .dylib。Windows には無い)
#     activate, activate.fish                  bash / zsh / fish 用 (Windows は activate のみ。Git Bash 用)
#     fast-shell.cmd, fast-shell.ps1           Windows のみ
#     README.txt, LICENSE
#   fast-shell-<version>-<target>.tar.gz       Unix (Windows は .zip)
#
# 収録するコマンドは crates/ の下で src/main.rs を持つクレート (ディレクトリ名 = 実行ファイル名) で、
# コマンドを追加してもこのスクリプトや起動スクリプトの修正は要らない。
# 例外として、1 つのクレートから作る 2 つ目以降のコマンド (crates/uname の `arch`) と、Cargo の bin 名に
# 使えない名前のコマンド (`[`。別名でビルドし名前を付け替える) は、下の extra_bins で収録する。
set -euo pipefail

if [ $# -lt 1 ] || [ $# -gt 2 ]; then
    echo "usage: $0 <target> [<out-dir>]" >&2
    exit 2
fi
target=$1
out=${2:-target/dist}

if [ ! -f Cargo.toml ] || [ ! -d dist ]; then
    echo "$0: run from the repository root" >&2
    exit 2
fi

# [workspace.package] の version (Cargo.toml で最初に現れる version)
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
if [ -z "$version" ]; then
    echo "$0: version not found in Cargo.toml" >&2
    exit 1
fi

case $target in
    *-windows-*) windows=1 exe=.exe ;;
    *) windows=0 exe= ;;
esac

name=fast-shell-$version-$target
stage=$out/$name
release_dir=target/$target/release

rm -rf "$stage"
mkdir -p "$stage/bin"

count=0
for main in crates/*/src/main.rs; do
    crate=${main#crates/}
    crate=${crate%%/*}
    bin=$release_dir/$crate$exe
    if [ ! -f "$bin" ]; then
        echo "$0: $bin not found (run cargo build --release --target $target first)" >&2
        exit 1
    fi
    cp "$bin" "$stage/bin/"
    count=$((count + 1))
done
# ディレクトリ名と異なる名前のコマンド (`<ビルドした bin 名>:<収録する名前>`)。
# `arch` は crates/uname の 2 つ目の bin (GNU と同じく uname と同じソースから作る)。
# macOS には収録しない: Apple の /usr/bin/arch は `arch -x86_64 zsh` のように Rosetta でアーキテクチャを
# 指定して起動する用途で広く使われ、activate で bin/ が PATH の先頭に入ると上書きして壊してしまう
# (GNU 自身も arch を既定ではインストールしない。m4/cu-progs.m4 の no_install_progs_default)。
# `[` は crates/test の lbracket としてビルドする (Cargo の bin 名はクレート名と同じく識別子に限られる)。
# Windows には収録しない: PowerShell では `[` が型の構文になりコマンドとして呼べず、名前がワイルドカードとして
# 解釈されるため起動スクリプト (fast-shell.ps1 の Get-Alias -Name 等) とも衝突する。cmd.exe でも使い道が無い。
extra_bins=()
case $target in
    *-apple-*) ;;
    *) extra_bins+=('arch:arch') ;;
esac
if [ "$windows" = 0 ]; then
    extra_bins+=('lbracket:[')
fi
for pair in ${extra_bins[@]+"${extra_bins[@]}"}; do
    bin=$release_dir/${pair%%:*}$exe
    if [ ! -f "$bin" ]; then
        echo "$0: $bin not found (run cargo build --release --target $target first)" >&2
        exit 1
    fi
    cp "$bin" "$stage/bin/${pair#*:}$exe"
done

# stdbuf が COMMAND に読み込ませる共有ライブラリ (stdbuf は ../libexec/fast-shell/ も探す)
case $target in
    *-windows-*) ;;
    *)
        case $target in
            *-apple-*) lib=libstdbuf.dylib ;;
            *) lib=libstdbuf.so ;;
        esac
        if [ ! -f "$release_dir/$lib" ]; then
            echo "$0: $release_dir/$lib not found (run cargo build --release --target $target first)" >&2
            exit 1
        fi
        mkdir -p "$stage/libexec/fast-shell"
        cp "$release_dir/$lib" "$stage/libexec/fast-shell/"
        ;;
esac

if [ "$count" -eq 0 ]; then
    echo "$0: no commands found under crates/" >&2
    exit 1
fi

cp dist/activate "$stage/"
if [ "$windows" = 1 ]; then
    cp dist/fast-shell.cmd dist/fast-shell.ps1 "$stage/"
else
    cp dist/activate.fish "$stage/"
    chmod 755 "$stage"/bin/*
fi
chmod 644 "$stage/activate"
sed "s/@VERSION@/$version/g; s/@TARGET@/$target/g" dist/README.txt >"$stage/README.txt"
cp LICENSE "$stage/"

# アーカイブ (ディレクトリごと格納し、展開すると fast-shell-<version>-<target>/ ができる)
if [ "$windows" = 1 ]; then
    archive=$name.zip
    rm -f "$out/$archive"
    if command -v 7z >/dev/null 2>&1; then
        (cd "$out" && 7z a -tzip -bso0 -bsp0 "$archive" "$name")
    else
        (cd "$out" && zip -qr "$archive" "$name")
    fi
else
    archive=$name.tar.gz
    # 所有者はビルドした環境の uid/gid ではなく root (0) として格納する
    if tar --version 2>/dev/null | grep -q 'GNU tar'; then
        owner=(--owner=0 --group=0 --numeric-owner)
    else
        owner=(--uid 0 --gid 0) # bsdtar (macOS)
    fi
    # macOS の tar が拡張属性を ._* として格納しないようにする
    (cd "$out" && COPYFILE_DISABLE=1 tar "${owner[@]}" -czf "$archive" "$name")
fi

echo "$out/$archive"
