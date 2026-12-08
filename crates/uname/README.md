# uname / arch

システムの情報 (カーネル名・ホスト名・リリース・マシン名など) を出力する。GNU coreutils 9.4 の `uname`・`arch` と互換。

GNU と同じく 1 つのクレートから 2 つの実行ファイルを作る。

| 実行ファイル | ソース | 内容 |
|---|---|---|
| `uname` | `src/main.rs` | 下のオプションで選んだ情報を出力する |
| `arch` | `src/bin/arch.rs` | `uname -m` と同じ。オプションは `--help`・`--version` だけ |

本体は `src/lib.rs` (GNU の `uname_mode`)。配布物 (`dist/package.sh`) には `extra_bins` で `arch` も収録する。ただし macOS では収録しない
(Apple の `/usr/bin/arch` は `arch -x86_64 zsh` のように Rosetta でアーキテクチャを指定して起動する用途で
使われ、`activate` で PATH の先頭に入ると上書きしてしまうため。GNU も `arch` を既定ではインストールしない)。

## 対応オプション (uname)

| オプション | 内容 |
|---|---|
| `-a`, `--all` | 以下をすべて、この順に出力する (`-p`・`-i` が不明 (`unknown`) なら省く) |
| `-s`, `--kernel-name` (`--sysname`) | カーネル名 |
| `-n`, `--nodename` | ネットワーク上のホスト名 |
| `-r`, `--kernel-release` (`--release`) | カーネルのリリース |
| `-v`, `--kernel-version` | カーネルのバージョン |
| `-m`, `--machine` | マシンのハードウェア名 |
| `-p`, `--processor` | プロセッサの種類 |
| `-i`, `--hardware-platform` | ハードウェアプラットフォーム |
| `-o`, `--operating-system` | オペレーティングシステム |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- オプションが無ければ `-s` と同じ。出力の順序は引数の順序によらず上の表の順で、空白 1 つで区切る。
- `-a` は GNU と同じく「すべて」を代入するので、前後に指定した他のオプションは結果に影響しない。
- オペランドがあれば `uname: extra operand 'x'` (引用符はロケールに従う) と `Try ...` を出力して終了コード 1。
  GNU と同じく全オプションを解釈した後で報告するので、`uname x --help` はヘルプを表示する
  (`POSIXLY_CORRECT` なら最初のオペランド以降はオプションとみなさないため、エラーになる)。
- `uname(2)` を呼ぶのは `-s -n -r -v -m` のどれかを出力するときだけ。失敗したら
  `uname: cannot get system name: ...` で終了コード 1。
- 書き込みに失敗したら `uname: write error: ...` で終了コード 1 (`>/dev/full`、`>&-`)。

### プラットフォームごとの値

| | Linux | macOS | Windows |
|---|---|---|---|
| `-s -n -r -v -m` | `uname(2)` | `uname(3)`。環境変数 `UNAME_SYSNAME`・`UNAME_NODENAME`・`UNAME_RELEASE`・`UNAME_VERSION`・`UNAME_MACHINE` があればその値 (GNU の macOS 向けの処理) | 下を参照 |
| `-p` | `unknown` | `arm` (Apple Silicon)、`i386` (Intel) | `unknown` |
| `-i` | `unknown` | `unknown` | `unknown` |
| `-o` | `GNU/Linux` | `Darwin` | `MS/Windows` |

- **Linux の `-p`・`-i`**: 上流の GNU 9.4 と同じく `unknown` を出力する (`-a` では省く)。
- **macOS**: GNU 9.4 の `uname.c` の `#ifdef __APPLE__` の処理に合わせた。`-p` はコンパイル時のアーキテクチャで
  決まる (`__arm64__` → `arm`、`__x86_64__` → `i386`)。`-i` は `sysctl` の処理が `__APPLE__` では無効なので
  `unknown` (`-a` では省く)。`-o` は configure がホストの名前 (`darwin*`) から作る `Darwin`。
  `UNAME_*` の環境変数による上書きも GNU の macOS 版だけの機能で、他のプラットフォームでは無視する。
- **Windows**: ネイティブの Windows 向けの GNU coreutils は無いため、次のように近似する。
  - `-s`: `Windows_NT` (環境変数 `OS` の値。busybox-w32 の `uname` と同じ)。gnulib の Windows 用 `uname` は
    MSVC では `WindowsNT`、MinGW では MSYS に合わせた `MINGW32_NT-10.0`。MSYS2・Cygwin はそれぞれの
    ランタイムの名前 (`MINGW64_NT-10.0-19045`・`CYGWIN_NT-10.0`) になる。
  - `-n`: DNS のホスト名 (`GetComputerNameExW(ComputerNameDnsHostname)`。取得できなければ gnulib と同じく `localhost`)。
  - `-r`: `RtlGetVersion` の `major.minor` (`10.0`)。`GetVersionEx` はマニフェストが無いと `6.2` を返すため使わない。
  - `-v`: ビルド番号 (`19045` 等)。gnulib はサービスパックの文字列 (Windows 10 以降は空) を使うが、空の要素を避けた。
  - `-m`: OS のアーキテクチャ (`GetNativeSystemInfo`)。`x86_64`・`i686`・`aarch64`・`arm`・`ia64`、それ以外は
    `unknown`。32 ビットの実行ファイルを 64 ビットの Windows で動かしても `x86_64` になる (Linux で 32 ビットの
    プロセスが `uname -m` を呼んだときと同じ)。ARM64 の Windows で x64 版をエミュレーションで動かすと `x86_64` になる。
  - `-p`・`-i`: 上流の GNU と同じく `unknown` (`-a` では省く)。
  - `-o`: `MS/Windows` (busybox-w32 と同じ。MSYS2 は `Msys`、Cygwin は `Cygwin`、gnulib の MinGW 向けは `MinGW`)。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
- `uname(2)` は 1 回だけ呼び、出力は 1 回の `write` で書く。

### 計測結果

hyperfine (`-N`、3000 回) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `uname` | 1.5 ms ± 1.1 | 1.4 ms ± 0.5 |
| `uname -a` | 1.3 ms ± 0.5 | 1.4 ms ± 0.4 |
| `arch` | 1.3 ms ± 0.7 | 1.3 ms ± 0.4 |

差はばらつきの範囲内 (処理が軽いため、どちらもプロセスの起動時間がほぼすべて)。

## GNU との差異

- **Linux の `-p`・`-i`**: 上流の GNU 9.4 に合わせて `unknown` を出力し、`-a` では省く。Ubuntu のパッチ版
  (`80_fedora_sysinfo.patch`。Ubuntu 独自の差分で Debian は当てていない) は `-p`・`-i` に machine を出力し
  (i686 の AMD 機では `/proc/cpuinfo` を読んで `-p` が `athlon` などになる)、`-a` にも含めるが、本実装は上流に合わせる。
- **Windows**: 値は独自の近似 (上を参照)。
- **閉じられた標準エラー出力**: `2>&-` で起動してエラーを表示しようとした場合、GNU は終了時の
  `close_stdout` が標準エラー出力の `fclose` の失敗を検出し、終了コードを 1 に変える。本実装は
  終了コードを変えない (エラーになる場合はもともと終了コード 1 なので、結果は変わらない)。
- **SIGPIPE**: 出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了する。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **ヘルプ・バージョン**: 文面は独自 (`uname (fast-shell) <バージョン>`・`arch (fast-shell) <バージョン>`)。
  `Usage:` の行のプログラム名は起動した名前ではなく常に `uname`・`arch`。メッセージの翻訳には対応しない。
