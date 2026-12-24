# b2sum

BLAKE2b (512 ビット) のダイジェストを計算・検証する。GNU coreutils 9.4 の `b2sum`
(`digest.c` を単独のアルゴリズムでビルドしたもの) と互換。

処理はすべて [cksum](../cksum/README.md) のライブラリ (`cksum::main`) と共有し、このクレートは
`cksum::Mode::B2sum` を渡して呼ぶだけになっている。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-b`, `--binary` / `-t`, `--text` | 2 列目を `*` / 空白にする (読み込み方は変わらない。GNU と同じ) |
| `--tag` | BSD 形式 (`BLAKE2b (FILE) = DIGEST`) で出力する |
| `-l`, `--length=BITS` | ダイジェスト長 (8 の倍数、512 以下。0 は既定の 512) |
| `-z`, `--zero` | 行を NUL で区切り、ファイル名をエスケープしない |
| `-c`, `--check` | チェックサムの一覧を読んで検証する |
| `--ignore-missing`, `--quiet`, `--status`, `--strict`, `-w`, `--warn` | 検証時の動作 |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

`cksum` との違い (GNU と同じ):

- 既定の出力は `DIGEST  FILE` 形式 (`--untagged` 相当)。`-a`・`--untagged`・`--base64`・`--raw`・`--debug` は無い。
- `--tag` と `-t` は同時に使えない (`--tag does not support --text mode`)。`-c` と `--tag` も使えない
  (`the --tag option is meaningless when verifying checksums`)。
- `--check` はアルゴリズム名の無い行 (`DIGEST  FILE`、BSD 逆順形式の `DIGEST FILE`) と BSD 形式の行を
  受け付ける。Base64 のダイジェストは受け付けない。BSD 形式の行の `BLAKE2b-BITS` と、アルゴリズム名の無い行の 16 進数の桁数でダイジェスト長を決める。

## 複数の CPU コアの利用

2 つ以上のファイルの合計が 8 MiB 以上なら、複数の CPU コアで同時に計算する (既定では 8 スレッドまで。出力は変わらない)。
スレッドの数は環境変数 `OMP_NUM_THREADS` で変えられ、`OMP_NUM_THREADS=1 b2sum ...` とすれば 1 コアだけを使う。
`export` すると、この変数を見る他のプログラムにも効く。GNU と引数を揃えるため、指定用の引数は設けない。
詳細と計測は [cksum の README](../cksum/README.md#複数の-cpu-コアの利用) を参照。

## 実装

RustCrypto の `blake2` を使う (GNU も OpenSSL ではなく coreutils に同梱の参照実装 (`src/blake2`))。入力の読み込み・出力・`--check` の解析は cksum と同じ (cksum の README の「実装」を参照)。
実行ファイルの大きさは cksum とほぼ同じ (全アルゴリズムを含む。約 450 KB)。

起動処理は cksum と同じく減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。

### 計測結果

hyperfine による GNU coreutils 9.4 (`/usr/bin/b2sum`) との比較 (Linux x86-64、4 コアの VM で他の作業と並行、
ページキャッシュに載った状態)。`big` は 1 GiB の乱数、`small` は 1 KiB、`many/*` は 2000 バイトの
ファイル 1000 個、`list` は `big` (と `many/*`) の一覧。

| コマンド | GNU | fast-shell | 比 |
|---|---|---|---|
| `b2sum big` | 1.52 s | 1.47 s | 1.03 倍 |
| `b2sum -l 256 big` | 1.48 s | 1.36 s | 1.09 倍 |

比が 1 より大きいほど fast-shell が速い。計測は他の作業と並行した VM 上のため、数 % の差は誤差の範囲。

## GNU との差異

cksum の README の「GNU との差異」と同じ (パイプの容量、ロケールの判定、SIGPIPE、閉じられた標準入出力、
非常に長い一覧、不正なオプションの表示、ヘルプ・バージョンの文面、Windows での扱い)。
