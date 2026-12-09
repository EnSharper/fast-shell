# hostname

ホスト名を表示する。オペランドを 1 つ与えると、ホスト名をそれに設定する。GNU coreutils 9.4 の `hostname` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- オペランドが無ければ、GNU の `xgethostname` と同じく `gethostname` でホスト名を取り (切り詰めの可能性が
  あればバッファを広げて取り直す)、改行を付けて出力する。取得に失敗したら
  `hostname: cannot determine hostname: ...` で終了コード 1。
- オペランドが 1 つなら `sethostname` でホスト名を設定し、何も出力しない。失敗したら
  `hostname: cannot set name to 'NAME': Operation not permitted` のように報告して終了コード 1
  (Linux で 65 バイト以上の名前は、root なら `Invalid argument`)。空の名前もそのまま渡す。
- オペランドが 2 つ以上なら、2 つめを `extra operand` として報告して終了コード 1。
- GNU の `parse_gnu_standard_options_only` (`scan_all` が真) と同じく、最初に現れたオプションだけを解釈する
  (`hostname a b --help` はヘルプ)。短いオプションは無い (`-s` などは `invalid option`)。
  `POSIXLY_CORRECT` なら最初のオペランドで解析を止める (`hostname a --help` は `extra operand '--help'`)。
- 書き込みに失敗したら `hostname: write error: ...` で終了コード 1 (`>/dev/full`、`>&-`)。
- エラーメッセージの引用符はロケールに従う ('…' / ‘…’)。制御文字などは GNU の `quote` と同じくエスケープする。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。

### 計測結果

hyperfine (`-N`、3000 回) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM)。
GNU 版は 9.4 のソースから `--enable-install-program=hostname` でビルドしたもの
(システムの `/usr/bin/hostname` は net-tools 版のため)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `hostname` | 1.0 ms ± 0.2 | 1.1 ms ± 0.3 |
| `hostname --version` | 1.0 ms ± 0.2 | 1.1 ms ± 0.2 |

差はばらつきの範囲内 (処理はシステムコール 1 回で、時間の大半はプロセスの起動。
`libgcc_s.so` のコンストラクタの `cpuid` の分だけ平均ではやや遅い)。
上の値は v0.1.0-alpha.2 までの計測。`libgcc_s.so` の分は、その後に取り除いた ([true の README](../true/README.md) を参照)。

## GNU との差異

- **Windows**: 表示のみ。ホスト名は `GetComputerNameExW` (`ComputerNameDnsHostname`。ドメインを含まない
  DNS のホスト名) で取り、UTF-8 で出力する。設定は GNU と同じく行わず、
  `hostname: cannot set name to 'NAME': Operation not supported` で終了コード 1。
- **SIGPIPE**: 出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了する。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **プログラム名**: エラーメッセージの先頭は常に `hostname:` (GNU は起動時のパス `argv[0]`)。
- **ヘルプ・バージョン**: 文面は独自 (`hostname (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
