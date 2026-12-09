# printenv

環境変数の値を出力する。GNU coreutils 9.4 の `printenv` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-0`, `--null` | 各行を改行ではなく NUL で終える |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- VARIABLE が無ければ、環境のすべての要素を `NAME=VALUE` の形で環境の順に出力する
  (Unix では `environ` をそのまま読むため、`=` の無い要素や重複した名前も GNU と同じく出力する)。
- VARIABLE を指定したら、その値を引数の順に出力する。環境に同じ名前が重複していればすべて出力する。
- 終了コード: すべての VARIABLE が見つかれば 0、1 つでも見つからなければ 1 (見つかった分は出力する。
  メッセージは出さない)。`=` を含む名前 (`printenv A=1`) と空の名前は何も出力せず、見つからない扱い。
- 使い方のエラーと書き込みエラーは終了コード 2 (GNU の `PRINTENV_FAILURE`)。
- GNU の短いオプションは `"+iu:0"` なので、`POSIXLY_CORRECT` に関わらず最初の VARIABLE 以降はすべて VARIABLE。
  `-i` と `-u NAME` は (`env` の名残で) 受け付けるが、`Try 'printenv --help' ...` だけを表示して終了コード 2
  (`-u` に引数が無ければ `option requires an argument -- 'u'` も表示する)。
- 書き込みに失敗したら `printenv: write error: ...` で終了コード 2 (`>/dev/full`、`>&-`)。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
- 環境は `environ` から直接読み (`std::env::vars_os` の `OsString` への複製をしない)、出力はまとめて 1 回の `write` で書く。

### 計測結果

hyperfine (`-N`、3000 回) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM。環境変数は約 200 個)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `printenv HOME` | 1.2 ms ± 0.8 | 1.3 ms ± 0.7 |
| `printenv` | 1.2 ms ± 0.5 | 1.2 ms ± 0.3 |

差はばらつきの範囲内 (`libgcc_s.so` のコンストラクタの `cpuid` の分だけ平均ではやや遅い)。
上の値は v0.1.0-alpha.2 までの計測。`libgcc_s.so` の分は、その後に取り除いた ([true の README](../true/README.md) を参照)。

## GNU との差異

- **Windows の環境変数**: 一覧は `std::env::vars_os` (`GetEnvironmentStringsW`) が返す順に `NAME=VALUE` で出力する
  (`=` の無い要素は返されないため出力しない)。VARIABLE の検索は
  Windows の規則どおり大文字・小文字を区別しない (`printenv path` で `Path` の値を出力する)。
  名前・値は UTF-8 に変換して出力する (不正な UTF-16 は U+FFFD)。
- **SIGPIPE**: 出力先のパイプが閉じられた場合、シグナルで終了せず静かに終了する (終了コードは見つからない変数の有無による)。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **ヘルプ・バージョン**: 文面は独自 (`printenv (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
