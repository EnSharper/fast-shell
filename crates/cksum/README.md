# cksum

ファイルのチェックサム・ダイジェストを計算・検証する。GNU coreutils 9.4 の `cksum`
(`digest.c` を `HASH_ALGO_CKSUM` でビルドしたもの) と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-a`, `--algorithm=TYPE` | アルゴリズム (`sysv`, `bsd`, `crc` (既定), `md5`, `sha1`, `sha224`, `sha256`, `sha384`, `sha512`, `blake2b`, `sm3`) |
| `-l`, `--length=BITS` | BLAKE2b のダイジェスト長 (8 の倍数、512 以下) |
| `--base64` | ダイジェストを Base64 で出力する |
| `--raw` | ダイジェストをバイナリのまま出力する (`crc`・`bsd`・`sysv` はビッグエンディアン) |
| `--tag` / `--untagged` | BSD 形式 (`ALGO (FILE) = DIGEST`、既定) / `DIGEST  FILE` 形式 |
| `-b`, `--binary` / `-t`, `--text` | `--untagged` の 2 列目 (`*` / 空白)。ヘルプには載らない (GNU と同じ) |
| `-z`, `--zero` | 行を NUL で区切り、ファイル名をエスケープしない |
| `-c`, `--check` | チェックサムの一覧を読んで検証する |
| `--ignore-missing`, `--quiet`, `--status`, `--strict`, `-w`, `--warn` | 検証時の動作 |
| `--debug` | CRC の実装 (PCLMUL を使うか) を表示する (x86 系のみ。GNU と同じ) |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

オプションの組み合わせの制限 (`--text` は `--untagged` のときだけ、`--raw` はファイル 1 つだけ等)、
エラーメッセージ、終了コードも GNU と同じにしている。`--check` の行の解析 (`split_3`) は
GNU の処理をそのまま移植しており、BSD 逆順形式の判定や、行の解析で決まったアルゴリズムを
以降の行に引き継ぐ (`-w` のメッセージのアルゴリズム名に表れる) といった細部も同じになる。

## 実装

- **構成**: 処理はライブラリ (`src/lib.rs`) にあり、`cksum` と単独のコマンド (`md5sum`・`sha1sum`・`sha224sum`・
  `sha256sum`・`sha384sum`・`sha512sum`・`b2sum`。それぞれ `crates/<command>/`) のバイナリが共有する。
  GNU が `digest.c` を `-DHASH_ALGO_*` を変えてビルドし分けている部分 (オプションの集合、既定の出力形式、
  `--tag` と `-t`・`-c` の組み合わせの検査、`--check` の行の解釈、`b2sum` の `-l`、エラーメッセージのプログラム名)
  は `Mode` (`src/mode.rs`) で切り替える。
- **CRC** (`src/crc.rs`): 16 バイトずつ処理するテーブル (slice-by-16。GNU は slice-by-8) を基本にし、
  x86 / x86-64 で PCLMULQDQ・SSSE3 が使えれば GNU と同じ 128 ビットの畳み込み
  (4 本並列) を使う。aarch64 で PMULL が使えれば、同じ畳み込みを `vmull_p64` で行う。
  CPU の機能は実行時に判定する。畳み込みの処理は、ソフトウェアのキャリーレス乗算で
  テーブル版と一致することをテストしている。
- **bsd・sysv** (`fsh_common::sum`。sum と共通): `bsd` は 1 バイトごとの回転と加算 (16 ビットで計算して依存の連鎖を短くする)。
  `sysv` は 16 ビットの 32 レーンに加算してベクトル化する。
- **md5** (`fsh_common::md5`。sort の `-R` と共通): 自前の実装。RustCrypto の `md-5` (0.10) は LLVM が和を並べ替えて定数の加算を
  依存の連鎖に入れてしまい、GNU (OpenSSL のアセンブリ実装) より約 25% 遅かった。定数・メッセージの語・古い語の和を
  先に計算して空の `asm!` で固定し、第 2 ラウンドの `G` を重ならない 2 項の和で表して連鎖を短くし、OpenSSL と
  同じ速さにした。結果は RFC 1321 のテストと `md-5` (fsh-common の dev-dependency) との比較で確かめている。
- **sha 系・blake2b・sm3**: RustCrypto のクレート (`sha1`・`sha2`・`blake2`・`sm3`、
  いずれも 0.10 系 / sm3 は 0.4 系) を使う。`sha1`・`sha2` は実行時に SHA-NI を判定して使う
  (`asm` 機能は使わない)。
  - 自前の実装と比べて、正しさ (広く使われている実装) と SHA-NI 対応の手間を優先した。
  - 実行ファイルの大きさは、これらのクレートを使わない `sum` (同じ構成で 332 KB) に対して
    `cksum` が 448 KB (+116 KB)。起動時間の差は計測の誤差の範囲 (下表の `small`)。
  - GNU 9.4 (Ubuntu のパッケージ) は md5・sha 系に OpenSSL (`libcrypto`) を使う。SHA-NI を使う
    sha1・sha224・sha256 はほぼ同じ速さだが、sha384・sha512 は OpenSSL のアセンブリ実装の方が速い
    (`sha2` の AVX2 版はメッセージのスケジュールだけをベクトル化している)。
- **入力**: 256 KiB のバッファで `read` する。ページキャッシュに載った大きいファイルでは
  カーネルからのコピーが律速になるため、CRC・`sysv` の差は小さい。
  `mmap` も試したが、この環境 (VM) ではページの写像の費用で遅くなったため使っていない。
- **出力**: GNU は標準出力を行バッファにして 1 行ずつ書き出す (並行するプロセスの出力が混ざらないように)。
  同じく 1 ファイルの結果ごとに 1 回の `write` で出力する。

### 計測結果

hyperfine による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM で他の作業と並行、
ページキャッシュに載った状態)。`big` は 1 GiB の乱数、`small` は 1 KiB、`many/*` は 2000 バイトの
ファイル 1000 個。

| コマンド | GNU | fast-shell | 比 |
|---|---|---|---|
| `cksum small` | 2.1 ms | 1.7 ms | 1.24 倍 |
| `cksum -a sha256 small` | 2.0 ms | 1.7 ms | 1.18 倍 |
| `cksum many/*` | 5.1 ms | 3.7 ms | 1.38 倍 |
| `cksum -a sha256 many/*` | 7.8 ms | 8.8 ms | 0.89 倍 |
| `cksum -a crc big` | 253 ms | 246 ms | 1.03 倍 |
| `cksum -a bsd big` | 1.92 s | 829 ms | 2.32 倍 |
| `cksum -a sysv big` | 258 ms | 224 ms | 1.15 倍 |
| `cksum -a md5 big` | 1.82 s | 1.72 s | 1.06 倍 |
| `cksum -a sha1 big` | 792 ms | 793 ms | 1.00 倍 |
| `cksum -a sha224 big` | 865 ms | 827 ms | 1.05 倍 |
| `cksum -a sha256 big` | 859 ms | 861 ms | 1.00 倍 |
| `cksum -a sha384 big` | 1.74 s | 2.06 s | 0.84 倍 |
| `cksum -a sha512 big` | 1.80 s | 2.02 s | 0.89 倍 |
| `cksum -a blake2b big` | 1.44 s | 1.40 s | 1.03 倍 |
| `cksum -a sm3 big` | 3.33 s | 3.53 s | 0.94 倍 |
| `cat big \| cksum` | 347 ms | 353 ms | 0.98 倍 |
| `cat big \| cksum -a sha256` | 1.05 s | 1.14 s | 0.92 倍 |

比が 1 より大きいほど fast-shell が速い。CRC・`sysv`・パイプからの入力はカーネルからのコピー
(システム時間 約 190 ms / GiB) が律速で、計算時間 (ユーザー時間) は CRC が GNU とほぼ同じ (約 48 ms)、
`sysv` が GNU の約半分。sha384・sha512・sm3 は GNU が使う OpenSSL のアセンブリ実装より遅い
(「実装」を参照)。小さい入力では GNU が `libcrypto` を読み込む分、fast-shell の起動が速い。
計測は他の作業と並行した VM 上のため、数 % の差は誤差の範囲。

## GNU との差異

- **ロケールの判定**: `setlocale` を使わず、環境変数 `LC_ALL` → `LC_CTYPE` → `LANG` の
  最初に設定された値の文字コード名が UTF-8 かどうかだけで、エラーメッセージの引用符を選ぶ。
- **`--debug`**: 表示は CRC の実装だけ (GNU 9.4 と同じ)。x86 系では PCLMULQDQ・SSSE3 の有無で
  `using pclmul hardware support` / `pclmul support not detected` を表示する (GNU は PCLMUL と AVX の有無)。
  aarch64 では PMULL を使っても何も表示しない (GNU 9.4 の aarch64 版は PMULL を使わず、何も表示しない)。
- **SIGPIPE**: 出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了する。
- **閉じられた標準入出力** (Unix。Windows はルートの README を参照): `>&-`・`<&-` のように
  標準入出力を閉じて起動すると、起動時に逆向きの `/dev/null` で埋める (`fsh_common::stdfds`) ため、
  GNU と同じく実際に読み書きしたときに `Bad file descriptor` の
  エラーになり、終了コードも GNU と同じ。ただし標準入力を閉じた場合、GNU が終了時に標準入力を
  閉じたときの 2 行目のエラー (`cksum: standard input: Bad file descriptor`。md5sum などは各コマンド名) は
  表示しない。
- **非常に長い一覧** (`--check`): GNU は行番号が `uintmax_t` であふれると `too many checksum lines` で
  終了するが、本実装は検査しない (2^64 行は現実には読めない)。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **ヘルプ・バージョン**: 文面は独自 (`cksum (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
- **Windows**: ファイル名は UTF-8 に変換して表示する。エラーメッセージは OS の文言になる。
  GNU の Windows 版のようなテキストモードの読み込み (`-t`) はせず、常にバイナリとして読む。
  また GNU の Windows 版は `O_BINARY` のため `--untagged` の 2 列目が既定で `*` になるが
  (`-t` を付けると ` `)、本実装はどのプラットフォームでも既定で ` ` を出す (`-b` で `*`)。
