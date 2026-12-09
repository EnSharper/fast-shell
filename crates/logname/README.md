# logname

利用者のログイン名を出力する。GNU coreutils 9.4 の `logname` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- GNU と同じく `getlogin` の結果を出力する (glibc は `/proc/self/loginuid`、無ければ utmp を使う)。
  POSIX に従い、`$LOGNAME` などの代わりの手段は使わない。取得できなければ `logname: no login name` で
  終了コード 1 (コンテナや `cron` などログインを経ていないプロセスではこちらになる)。
- GNU の `parse_gnu_standard_options_only` と同じく、最初に現れたオプションだけを解釈する
  (`logname a --help` はヘルプ)。短いオプションは無い。オプションが無くオペランドがあれば、
  最初のものを `extra operand` として報告して終了コード 1。`POSIXLY_CORRECT` なら最初のオペランドで解析を止める。
- 書き込みに失敗したら `logname: write error: ...` で終了コード 1 (`>/dev/full`、`>&-`)。
- エラーメッセージの引用符はロケールに従う ('…' / ‘…’)。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。

### 計測結果

hyperfine (`-N`、3000 回) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM。
ログイン名が無い環境のため、どちらも `no login name` で終了する)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `logname` | 1.2 ms ± 0.3 | 1.5 ms ± 0.6 |

差はばらつきの範囲内 (`libgcc_s.so` のコンストラクタの `cpuid` の分だけ平均ではやや遅い。true の README を参照)。
上の値は v0.1.0-alpha.2 までの計測。`libgcc_s.so` の分は、その後に取り除いた ([true の README](../true/README.md) を参照)。

## GNU との差異

- **Windows**: gnulib の Windows 向けの `getlogin` と同じく、`GetUserNameW` の名前 (UTF-8) を出力する
  (whoami と同じ値)。取得できなければ `no login name`。
- **SIGPIPE**: 出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了する。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **プログラム名**: エラーメッセージの先頭は常に `logname:` (GNU は起動時のパス `argv[0]`)。
- **ヘルプ・バージョン**: 文面は独自 (`logname (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
