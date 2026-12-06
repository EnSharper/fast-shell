# false

何もせず、失敗の終了コード (1) で終了する。GNU coreutils 9.4 の `false` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `--help`, `--version` | ヘルプ・バージョンの表示 (GNU と同じく終了コードは 1) |

- GNU と同じく、引数が `--help` か `--version` の **1 つだけ**のときに限りそれを解釈する。
  それ以外の引数 (`--he` のような省略形、`--help x` のような 2 つ以上の引数、不正なオプション) はすべて無視する。
- `--help` / `--version` の書き込みに失敗した場合は、GNU (`close_stdout`) と同じく
  `false: write error: ...` を表示する (`false --version >/dev/full`、`false --help >&-`。終了コードはどちらでも 1)。

## 高速化の方法

実行時間はほぼ起動時間だけなので、起動処理を減らしている (`true`・`yes`・`basename`・`dirname`・`sleep` も同じ)。

- **`#![no_main]`**: Rust の標準の起動処理 (`lang_start`) を省き、C の `main` を直接定義する。
  標準の起動処理は、標準入出力が開いているかの確認 (`poll`、閉じていれば `/dev/null` を開く)、
  SIGPIPE の無視、スタックあふれの検出の準備 (`sigaltstack`・`mmap`・`mprotect`・`sigaction`) などを行い、
  システムコールが約 20 回増える (Linux x86-64 で 64 回 → 43 回。GNU は 31 回)。
  ただし fsh-common の起動前の初期化 (`fsh_common::stdfds`。閉じていた標準入出力を記録して
  逆向きの `/dev/null` で埋める) は `#![no_main]` でも走るため、`poll` が 1 回増える。
  引数は `std::env::args_os()` で取れる (glibc では `.init_array`、macOS は `_NSGetArgv`、
  Windows は `GetCommandLineW` から得るため、標準の起動処理を経なくてよい)。それ以外の Unix
  (musl の Linux 等) では引数を受け取れないため、`compile_error!` でビルドを止める。
  SIGPIPE は他のコマンドと同じく自分で無視する (`fsh_common::signal::ignore_sigpipe`。`true`・`false` は
  `--help` / `--version` を書くときだけ)。
- 引数が 1 つでなければ引数の文字列を取り出さずに (メモリを確保せずに) 終了する。

### 計測結果

hyperfine (`-N`、3000 回) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `false` | 1.1 ms ± 0.4 | 1.2 ms ± 0.3 |

差はばらつきの範囲内だが、平均では 0.1 ms ほど遅い。残りの差は Rust の実行ファイルが
`libgcc_s.so` を動的にリンクすることによる (GNU は `libc.so` だけ)。glibc を静的にリンクする
(`-C target-feature=+crt-static`) と GNU より 0.1 ms ほど速くなるが、ワークスペース全体のビルド設定の変更になるため、
ここでは行っていない。

## GNU との差異

- **SIGPIPE**: 出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 1 で静かに終了する。
- **ヘルプ・バージョン**: 文面は独自 (`false (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
