# sha512sum

SHA-512 (512 ビット) のダイジェストを計算・検証する。GNU coreutils 9.4 の `sha512sum`
(`digest.c` を単独のアルゴリズムでビルドしたもの) と互換。

処理はすべて [cksum](../cksum/README.md) のライブラリ (`cksum::main`) と共有し、このクレートは
`cksum::Mode::Sha512sum` を渡して呼ぶだけになっている。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-b`, `--binary` / `-t`, `--text` | 2 列目を `*` / 空白にする (読み込み方は変わらない。GNU と同じ) |
| `--tag` | BSD 形式 (`SHA512 (FILE) = DIGEST`) で出力する |
| `-z`, `--zero` | 行を NUL で区切り、ファイル名をエスケープしない |
| `-c`, `--check` | チェックサムの一覧を読んで検証する |
| `--ignore-missing`, `--quiet`, `--status`, `--strict`, `-w`, `--warn` | 検証時の動作 |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

`cksum` との違い (GNU と同じ):

- 既定の出力は `DIGEST  FILE` 形式 (`--untagged` 相当)。`-a`・`--untagged`・`--base64`・`--raw`・`--debug` は無い。`-l` も無い。
- `--tag` と `-t` は同時に使えない (`--tag does not support --text mode`)。`-c` と `--tag` も使えない
  (`the --tag option is meaningless when verifying checksums`)。
- `--check` はアルゴリズム名の無い行 (`DIGEST  FILE`、BSD 逆順形式の `DIGEST FILE`) と BSD 形式の行を
  受け付ける。Base64 のダイジェストは受け付けない。

## 実装

`fsh_common::sha2` (自前の SHA-2) を使う。入力の読み込み・出力・`--check` の解析は cksum と同じ (cksum の README の「実装」を参照)。
実行ファイルの大きさは cksum とほぼ同じ (全アルゴリズムを含む。約 510 KB)。

圧縮関数は実行時に CPU の機能を判定して選ぶ。

- x86_64 で AVX2・BMI1・BMI2 があれば自前の版。メッセージのスケジュールを 2 ブロック分ベクトル化し
  (AVX-512VL があればそのローテートと 3 入力の論理演算、無ければ AVX2)、ラウンドは `asm!` で書いたスカラーの命令で行う。
  圧縮関数の速さは、GNU が使う OpenSSL のアセンブリ実装の 1.03〜1.06 倍 (AVX-512VL)・1.01〜1.03 倍 (AVX2)。
  以前の版 (ラウンドを LLVM に任せていた) は 0.92〜0.94 倍、`sha2` のままでは 0.80〜0.85 倍だった
  (詳細と試した案は cksum の README の「実装」を参照)。
- aarch64 で SHA3 拡張 (SHA-512 の命令) があれば、それを使う版 (`sha2` 0.10 は `asm` 機能が無いとソフトウェア実装)。
- それ以外は `sha2` の圧縮関数 (AVX2 があれば `sha2` の AVX2 版)。`asm` 機能 (`sha2-asm`) は AVX2 が無い場合の
  代替にしか使われず、それも AVX2 版より遅いため使わない。

起動処理は cksum と同じく減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。

### 計測結果

hyperfine による GNU coreutils 9.4 (`/usr/bin/sha512sum`) との比較 (Linux x86-64、4 コアの VM で他の作業と並行、
ページキャッシュに載った状態)。`big` は 1 GiB の乱数、`small` は 1 KiB、`many/*` は 2000 バイトの
ファイル 1000 個、`list` は `big` (と `many/*`) の一覧。

| コマンド | GNU | fast-shell | 比 |
|---|---|---|---|
| `sha512sum big` | 1.92 s | 2.21 s | 0.87 倍 |

比が 1 より大きいほど fast-shell が速い。計測は他の作業と並行した VM 上のため、数 % の差は誤差の範囲。

上の表は SHA-2 を `fsh_common::sha2` に切り替える前の計測。切り替えた後の計測は次のとおり。

GNU coreutils 9.4 との比較 (Linux x86-64、Xeon @ 2.10GHz の 4 コアの VM、乱数のファイル、ページキャッシュに
載った状態)。揺れが大きいため、hyperfine でまとめて測る代わりに、1 回ずつ順序を入れ替えて実行した中央値
(512 MiB は 40 回、16 MiB は 300 回、1 KiB は 1500 回)。かっこの中は GNU との比 (周回ごとの比の中央値。
GNU どうしの比は 1.00)。「以前の版」はラウンドを LLVM に任せていた版、「AVX2」は AVX-512VL を使わないように
した版。

| コマンド | GNU | 以前の版 | AVX2 | AVX-512VL |
|---|---|---|---|---|
| `sha512sum rand-512m.bin` | 941 ms | 1032 ms (0.91 倍) | 936 ms (1.00 倍) | 920 ms (1.02 倍) |
| `sha512sum rand-16m.bin` | 32.0 ms | 34.4 ms (0.93 倍) | 31.6 ms (1.02 倍) | 31.1 ms (1.03 倍) |
| `sha512sum small` (1 KiB) | 1.34 ms | 1.06 ms (1.27 倍) | 1.05 ms (1.28 倍) | 1.05 ms (1.28 倍) |

ホストが混んでいると見られる、揺れの大きいときに測った回では、AVX-512VL の版の比は
512 MiB で 1.04 倍 (以前の版は 0.92 倍)、16 MiB で 1.00 倍 (0.92 倍)、1 KiB で 1.28 倍 (1.26 倍)だった
(同じ計測での GNU どうしの比は 0.99〜1.05)。

## GNU との差異

cksum の README の「GNU との差異」と同じ (ロケールの判定、SIGPIPE、閉じられた標準入出力、
非常に長い一覧、不正なオプションの表示、ヘルプ・バージョンの文面、Windows での扱い)。
