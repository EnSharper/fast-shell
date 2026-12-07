# libstdbuf

[stdbuf](../stdbuf/README.md) が `LD_PRELOAD` (macOS は `DYLD_INSERT_LIBRARIES`) で COMMAND に読み込ませる共有ライブラリ。
GNU coreutils 9.4 の `libstdbuf.c` の移植。コマンドではないので、単独では使わない。

- ビルドすると `libstdbuf.so` (macOS は `libstdbuf.dylib`) が stdbuf と同じディレクトリ (`target/<profile>/`) にできる。
  stdbuf はまずそのディレクトリを探すので、配布するときは stdbuf と同じディレクトリ (または `../libexec/fast-shell/`) に置く。
- 読み込まれると初期化関数 (ELF は `.init_array`、Apple は `__DATA,__mod_init_func`) が環境変数 `_STDBUF_E`・`_STDBUF_I`・`_STDBUF_O` を
  この順に読み、libc の `setvbuf` で `stderr`・`stdin`・`stdout` のバッファリングを変える。値の意味は GNU と同じ。
  - `0` で始まる: バッファリングしない (`_IONBF`)。`L` で始まる: 行ごと (`_IOLBF`)。
  - それ以外: `strtoumax` (10 進数) で読んだバイト数の、`malloc` したバッファで全体をバッファリングする (`_IOFBF`)。
    0 か後ろに余りがあれば `invalid buffering mode MODE for STREAM`、確保できなければ
    `failed to allocate a N byte stdio buffer`、`setvbuf` に失敗すれば `could not set buffering of STREAM to mode MODE`
    を標準エラーに表示して、そのストリームは変えない (GNU と同じ文面)。
- 任意のプログラムに読み込まれるため libc の関数だけを使い、何もエクスポートしない。release ビルド (`panic = "abort"`) では
  `no_std` で約 5.5 KB、依存は `libc.so` だけ (std にリンクすると約 270 KB になり `libgcc_s.so` にも依存する)。
  debug ビルド (`panic = "unwind"`) は安定版の Rust では `no_std` にできないので std にリンクする (使わない)。
- Unix 以外では何もしない空のライブラリになる (Windows は stdbuf が対応していない)。

## GNU との差異

- GNU 版 (`/usr/libexec/coreutils/libstdbuf.so`) と、`_STDBUF_*` の各値 (19 通り × 3 ストリーム) で、
  子プロセスの出力・エラー表示・`read`/`write` の回数が一致することを確かめている。差異は無い。
