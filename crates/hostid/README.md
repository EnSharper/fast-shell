# hostid

ホストの数値の識別子を 16 進数 8 桁で出力する。GNU coreutils 9.4 の `hostid` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- GNU と同じく `gethostid` の下位 32 ビットを `%08x` の形 (小文字、0 埋め 8 桁) で出力する。
  glibc の `gethostid` は `/etc/hostid` があればその値、無ければホスト名を名前解決した IPv4 アドレスの
  上位と下位の 16 ビットを入れ替えた値 (解決できなければ 0)。macOS は `kern.hostid`。
- GNU の `parse_gnu_standard_options_only` と同じく、最初に現れたオプションだけを解釈する
  (`hostid a --help` はヘルプ)。短いオプションは無い。オプションが無くオペランドがあれば、
  最初のものを `extra operand` として報告して終了コード 1。`POSIXLY_CORRECT` なら最初のオペランドで解析を止める。
- 書き込みに失敗したら `hostid: write error: ...` で終了コード 1 (`>/dev/full`、`>&-`)。
- エラーメッセージの引用符はロケールに従う ('…' / ‘…’)。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。

### 計測結果

hyperfine (`-N`、3000 回) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM。
`/etc/hostid` が無く、ホスト名を `/etc/hosts` で解決する環境)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `hostid` | 1.4 ms ± 0.6 | 1.6 ms ± 0.7 |

差はばらつきの範囲内 (`libgcc_s.so` のコンストラクタの `cpuid` の分だけ平均ではやや遅い。時間の大半は名前解決)。
上の値は v0.1.0-alpha.2 までの計測。`libgcc_s.so` の分は、その後に取り除いた ([true の README](../true/README.md) を参照)。

## GNU との差異

- **Windows**: `gethostid` が無い (GNU も Windows では `hostid` を作らない) ため、glibc で `/etc/hostid` が
  無い場合と同じ方法で求める。`GetComputerNameExW` (`ComputerNameDnsHostname`) のホスト名を名前解決し、
  最初の IPv4 アドレスの上位と下位の 16 ビットを入れ替えた値 (取得・解決できなければ `00000000`)。
- **SIGPIPE**: 出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了する。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **プログラム名**: エラーメッセージの先頭は常に `hostid:` (GNU は起動時のパス `argv[0]`)。
- **ヘルプ・バージョン**: 文面は独自 (`hostid (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
