# vdir

ディレクトリの内容を一覧表示する。GNU coreutils 9.4 の `vdir` と互換。

GNU と同じく `ls` と同じ実装 (`crates/ls` のライブラリ) を使い、既定の表示だけが異なる: 出力先が端末か
どうかによらず、詳細表示 (`-l`) と `escape` の引用 (`-b`) を既定にする。オプション・実装・計測結果・GNU との差異は
[crates/ls/README.md](../ls/README.md) を参照。
