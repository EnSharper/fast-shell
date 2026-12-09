# whoami

実効ユーザー ID に対応するユーザー名を出力する (`id -un` と同じ)。GNU coreutils 9.4 の `whoami` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- `geteuid` の ID を `getpwuid_r` で引いた名前を出力する。見つからなければ
  `whoami: cannot find name for user ID N` で終了コード 1 (検索がエラー番号を返した場合は `: 理由` を付ける)。
- GNU の `parse_gnu_standard_options_only` と同じく、最初に現れたオプションだけを解釈する
  (`whoami a --help` はヘルプ、`whoami --foo --help` は `unrecognized option`)。短いオプションは無い。
  オプションが無くオペランドがあれば、最初のものを `extra operand` として報告して終了コード 1。
  `POSIXLY_CORRECT` なら最初のオペランドで解析を止める。
- 書き込みに失敗したら `whoami: write error: ...` で終了コード 1 (`>/dev/full`、`>&-`)。
- エラーメッセージの引用符はロケールに従う ('…' / ‘…’)。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。

### 計測結果

hyperfine (`-N`、3000 回) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `whoami` | 1.5 ms ± 1.0 | 1.6 ms ± 1.1 |

差はばらつきの範囲内 (`libgcc_s.so` のコンストラクタの `cpuid` の分だけ平均ではやや遅い。時間の大半は NSS の読み込み)。
上の値は v0.1.0-alpha.2 までの計測。`libgcc_s.so` の分は、その後に取り除いた ([true の README](../true/README.md) を参照)。

## GNU との差異

- **`getpwuid_r`**: GNU は `getpwuid` を使う。結果は同じ (エラー番号は戻り値で受け取る)。
- **Windows**: ユーザー ID が無いため、`GetUserNameW` の名前 (UTF-8) を出力する。取得できなければ
  `whoami: cannot find name for the current user: <OS のメッセージ>` で終了コード 1。
- **Windows 標準の whoami.exe**: fast-shell を有効にしている間は `C:\Windows\System32\whoami.exe` より
  優先される。`whoami /user` などは `extra operand '/user'` になり、引数なしの出力も `DOMAIN\user` ではなく
  `user` になる。Windows 版の機能が要るときは `C:\Windows\System32\whoami.exe` をフルパスで実行する。
- **SIGPIPE**: 出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了する。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **プログラム名**: エラーメッセージの先頭は常に `whoami:` (GNU は起動時のパス `argv[0]`)。
- **ヘルプ・バージョン**: 文面は独自 (`whoami (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
