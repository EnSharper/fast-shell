# unlink

`unlink(2)` で 1 つのファイルを削除する (`rm` と違い、オプションも確認も無い最小限のコマンド)。
GNU coreutils 9.4 の `unlink` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- オペランドはちょうど 1 個。0 個なら `missing operand`、2 個以上なら 2 個目を `extra operand` として
  報告し、終了コード 1。
- GNU の `parse_gnu_standard_options_only` と同じく、最初に現れたオプションだけを解釈する
  (`unlink a --help` はヘルプ、`unlink --foo --help` は `unrecognized option`)。短いオプションは無い
  (`unlink -f a` は `invalid option -- 'f'`)。`POSIXLY_CORRECT` なら最初のオペランドで解析を止める
  (`unlink a --` は `extra operand '--'`)。
- 削除できなければ `unlink: cannot unlink 'FILE': 理由` で終了コード 1 (ディレクトリは `Is a directory`)。
  ファイル名はシェルに貼り付けられる形で引用する (GNU の `quoteaf`)。
- シンボリックリンクは辿らず、シンボリックリンクそのものを削除する。
- 書き込みに失敗したら `unlink: write error: ...` で終了コード 1 (`--help >/dev/full`、`--help >&-`)。
- エラーメッセージの引用符はロケールに従う ('…' / ‘…’)。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。

### 計測結果

hyperfine (`-N`、2000 回。毎回 `--prepare 'touch x'`) による GNU coreutils 9.4 との比較
(Linux x86-64、4 コアの VM)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `unlink x` | 1.3 ms ± 0.4 | 1.3 ms ± 1.4 |

差はばらつきの範囲内 (実行時間のほとんどがプロセスの起動)。

## GNU との差異

- **Windows**: `std::fs::remove_file` (`DeleteFileW`) でファイルを削除する。エラーの理由は Windows の
  メッセージになる。読み取り専用のファイルの扱いはビルドに使った Rust の版で変わる: Rust 1.86 以降の
  std は `DeleteFileW` がアクセス拒否で失敗すると読み取り専用の属性を無視して削除し直す (POSIX の
  削除) ため削除できるが、MSRV の 1.85 でビルドすると `Access is denied.` で失敗する。
- **末尾の `/`**: GNU は一部のプラットフォームで gnulib の `unlink` の置き換え (`sym/` のような
  シンボリックリンクへの末尾の `/` の扱いの修正) を使う。fast-shell は OS の `unlink(2)` をそのまま呼ぶ
  (Linux では GNU と同じ結果)。
- **SIGPIPE**: 出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了する。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **プログラム名**: エラーメッセージの先頭は常に `unlink:` (GNU は起動時のパス `argv[0]`)。
- **ヘルプ・バージョン**: 文面は独自 (`unlink (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
