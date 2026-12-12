# true

何もせず、成功の終了コード (0) で終了する。GNU coreutils 9.4 の `true` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `--help`, `--version` | ヘルプ・バージョンの表示 (終了コードは 0) |

- GNU と同じく、引数が `--help` か `--version` の **1 つだけ**のときに限りそれを解釈する。
  それ以外の引数 (`--he` のような省略形、`--help x` のような 2 つ以上の引数、不正なオプション) はすべて無視する。
- `--help` / `--version` の書き込みに失敗した場合は、GNU (`close_stdout`) と同じく
  `true: write error: ...` を表示して終了コード 1 で終了する (`true --version >/dev/full`、`true --help >&-`)。

## 高速化の方法

実行時間はほぼ起動時間だけなので、起動処理を減らしている (fast-shell のコマンドはすべて同じ方法を使う)。

- **`#![no_main]`**: Rust の標準の起動処理 (`lang_start`) を省き、C の `main` を直接定義する。
  標準の起動処理は、標準入出力が開いているかの確認 (`poll`、閉じていれば `/dev/null` を開く)、
  SIGPIPE の無視、スタックあふれの検出の準備 (`sigaltstack`・`mmap`・`mprotect`・`sigaction`) などを行い、
  システムコールが約 20 回増える (Linux x86-64 で 64 回 → 43 回。GNU は 31 回)。
  ただし fsh-common の起動前の初期化 (`fsh_common::stdfds`。閉じていた標準入出力を記録して
  逆向きの `/dev/null` で埋める) は `#![no_main]` でも走るため、`poll` が 1 回増える。
  引数は `std::env::args_os()` で取れる (glibc では `.init_array`、macOS は `_NSGetArgv`、
  Windows は `GetCommandLineW` から得るため、標準の起動処理を経なくてよい)。引数を多数取るコマンドは、
  同じ方法で argv を複製せずに読む `fsh_common::argv::args_os()` を使う。それ以外の Unix
  (musl の Linux 等) では引数を受け取れないため、`compile_error!` でビルドを止める。
  SIGPIPE は他のコマンドと同じく自分で無視する (`fsh_common::signal::ignore_sigpipe`。`true`・`false` は
  `--help` / `--version` を書くときだけ)。
  スタックあふれの検出の準備を省くため、スタックがあふれたときは Rust のメッセージ
  (`thread 'main' has overflowed its stack`。SIGABRT) を出さず、GNU と同じく SIGSEGV で終了する。
- 引数が 1 つでなければ引数の文字列を取り出さずに (メモリを確保せずに) 終了する。

### 計測結果

hyperfine (`-N`、3000 回) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `true` | 1.1 ms ± 0.4 | 1.2 ms ± 0.4 |

上の値は v0.1.0-alpha.2 での計測。差はばらつきの範囲内だが、平均では 0.1 ms ほど遅かった。
原因は、Rust の実行ファイルが std の巻き戻しの関数 (`_Unwind_*`) のために読み込んでいた `libgcc_s.so.1`。
そのコンストラクタ (`__cpu_indicator_init`) が `cpuid` を 12 回実行する。VM では `cpuid` が毎回
VM exit になって 1 回 5〜10 µs かかるため、起動が 0.1 ms ほど遅くなっていた (GNU は `libc.so` しか
読み込まない)。ld.so の中の時間 (`LD_DEBUG=statistics`)・再配置・標準ライブラリの初期化の差は数 µs で、
主な原因ではなかった。

現在は、巻き戻しの関数を `libgcc_eh.a` から静的にリンクして `libgcc_s.so` を読み込まない
(glibc の Linux だけ。`crates/fsh-common/src/lib.rs` を参照。CI で全実行ファイルの NEEDED を確かめている)。
各実行ファイルは 30 KB ほど大きくなる。取り除いた後の計測 (`-N`、ウォームアップ 50 回、1000 回):

| コマンド | GNU | fast-shell (取り除く前) | fast-shell (取り除いた後) |
|---|---|---|---|
| `true` | 1.14 ms ± 0.18 | 1.37 ms ± 0.35 | 1.17 ms ± 0.20 |

他のコマンドの README の「`libgcc_s.so` の分だけ遅い」という記述も、v0.1.0-alpha.2 での計測について
のもの。glibc を静的にリンクする (`-C target-feature=+crt-static`) と GNU より 0.1 ms ほど速くなるが、
実行ファイルが 1 つあたり 700 KB ほど大きくなり、NSS のモジュール (sss・ldap 等) を実行時の glibc から
読み込めなくなるため、行っていない。

## GNU との差異

- **SIGPIPE**: 出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了する。
- **ヘルプ・バージョン**: 文面は独自 (`true (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
