# link

既存のファイル `FILE1` へのハードリンク `FILE2` を作る (`link(2)` を呼ぶだけの最小限のコマンド)。
GNU coreutils 9.4 の `link` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- オペランドはちょうど 2 個。0 個なら `missing operand`、1 個なら `missing operand after 'FILE1'`、
  3 個以上なら 3 個目を `extra operand` として報告し、終了コード 1。
- GNU の `parse_gnu_standard_options_only` と同じく、最初に現れたオプションだけを解釈する
  (`link a b --help` はヘルプ、`link --foo --help` は `unrecognized option`)。短いオプションは無い
  (`link -s a b` は `invalid option -- 's'`)。`POSIXLY_CORRECT` なら最初のオペランドで解析を止める
  (`link a --` は `--` へのリンクを作る)。
- リンクを作れなければ `link: cannot create link 'FILE2' to 'FILE1': 理由` で終了コード 1。
  ファイル名はシェルに貼り付けられる形で引用する (`'a b'`、`"it's"`、`'a'$'\n''b'`。GNU の `quoteaf`)。
- `FILE1` がシンボリックリンクなら辿らず、シンボリックリンクそのものへのハードリンクを作る
  (Linux の `link(2)` と同じ。`linkat(AT_FDCWD, FILE1, AT_FDCWD, FILE2, 0)` を使う)。
- 書き込みに失敗したら `link: write error: ...` で終了コード 1 (`--help >/dev/full`、`--help >&-`)。
- エラーメッセージの引用符はロケールに従う ('…' / ‘…’)。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。

### 計測結果

hyperfine (`-N`、2000 回。毎回 `--prepare 'rm -f b'`) による GNU coreutils 9.4 との比較
(Linux x86-64、4 コアの VM)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `link a b` | 1.3 ms ± 0.5 | 1.4 ms ± 0.3 |

差はばらつきの範囲内 (実行時間のほとんどがプロセスの起動)。

## GNU との差異

- **macOS**: GNU は `link(2)` を呼ぶ。macOS の `link(2)` はシンボリックリンクを辿るが、fast-shell は
  `linkat(..., 0)` で辿らない (Linux と同じ動作になる)。
- **Windows**: `CreateHardLinkW` (`std::fs::hard_link`) でハードリンクを作る (NTFS 等の対応する
  ファイルシステムだけ)。エラーの理由は Windows のメッセージになる。
- **SIGPIPE**: 出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了する。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示する (GNU は生のバイト)。
- **プログラム名**: エラーメッセージの先頭は常に `link:` (GNU は起動時のパス `argv[0]`)。
- **ヘルプ・バージョン**: 文面は独自 (`link (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
