# rmdir

空のディレクトリを削除する。GNU coreutils 9.4 の `rmdir` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `--ignore-fail-on-non-empty` | 空でないために削除できない場合を失敗としない |
| `-p`, `--parents` (`--path`) | 削除できたら、その親ディレクトリも末尾から順に削除する (`rmdir -p a/b` は `rmdir a/b a` に近い) |
| `-v`, `--verbose` | 削除するディレクトリごとに `rmdir: removing directory, 'DIR'` を標準出力に表示する |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- オペランドは 1 個以上。無ければ `missing operand` で終了コード 1。オプションは GNU の `getopt_long` と
  同じく先頭から順に処理し、`--help`・`--version`・不正なオプションは現れた時点で結果が決まる。
  `POSIXLY_CORRECT` なら最初のオペランド以降はすべてオペランド。
- 削除できなければ `rmdir: failed to remove 'DIR': 理由` を表示して残りのオペランドを続け、終了コード 1。
  ファイル名はシェルに貼り付けられる形で引用する (GNU の `quoteaf`)。
- **`--ignore-fail-on-non-empty`**: `ENOTEMPTY`・`EEXIST` の失敗を無視する。GNU 9.4 と同じく、
  `EACCES`・`EPERM`・`EROFS`・`EBUSY` で失敗した場合も、ディレクトリを開いて (`O_NOFOLLOW`)
  `.`・`..` 以外の項目があれば無視する (書き込めない親の中の空でないディレクトリ、読み込み専用の
  ファイルシステム、空でないマウントポイントなど)。
- **`-p`**: オペランドの末尾の `/` を取り除き (`/` だけなら `/` を残す)、最後の `/` とその前に続く `/` を
  取り除いた名前を親として削除する (`a//b/c//` の次は `a//b`、`a`。`-v` ならそれぞれ表示する)。
  最初に失敗した親で止まり、`failed to remove directory 'P': 理由` で失敗する (理由が `ENOTDIR` なら
  `failed to remove 'P': …`)。`--ignore-fail-on-non-empty` で無視できる失敗なら黙って止まる。
- **末尾に `/` を付けたシンボリックリンク**: Linux の `rmdir(2)` は `link/` のシンボリックリンクを辿らず
  `ENOTDIR` で失敗する。GNU と同じく、辿った先がディレクトリ (か辿れない) 場合は
  `failed to remove 'link/': Symbolic link not followed` と表示する。
- `-v` の出力とエラーメッセージの順序は GNU と同じ (エラーを表示する前に溜めた出力を書き出す)。
  書き込みに失敗しても削除は続け、最後に `rmdir: write error: 理由` で終了コード 1。GNU の
  `close_stream` と同じく、原因を付けるのは終了時の書き出しが失敗した場合だけで、途中の書き出し
  (エラーメッセージの前やバッファが一杯になったとき) だけが失敗した場合は `write error` とだけ表示する
  (閉じた標準出力なら `write error: Bad file descriptor`)。`-v` が無ければ標準出力を使わない。
- エラーメッセージの引用は UTF-8 のロケールなら UTF-8 の文字をそのまま、C ロケールならエスケープする
  (`''$'\303\251'`)。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
- 引数は複製せずに argv の文字列をそのまま使う (`fsh_common::argv`。`std::env::args_os()` は引数ごとに
  `OsString` を確保し、引数が数千個あると確保とページフォルトで GNU より遅くなる)。
- 処理は 1 個のオペランドにつき `rmdir(2)` 1 回で、GNU と同じ数のシステムコールしか呼ばない
  (`--ignore-fail-on-non-empty` の判定や、シンボリックリンクのメッセージのための `stat` は失敗時だけ)。
- `-v` の出力は 64 KiB のバッファに溜めて書き出す。

### 計測結果

hyperfine (`-N`。毎回 `--prepare` でディレクトリを作り直す) による GNU coreutils 9.4 との比較
(Linux x86-64、4 コアの VM。他の作業と並行しているためばらつきが大きい)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `rmdir d/1 … d/10000` (空のディレクトリ 1 万個、30 回) | 784.8 ms ± 69.7 | 731.4 ms ± 82.5 |
| `rmdir -v d/1 … d/10000` (30 回) | 689.1 ms ± 65.0 | 636.4 ms ± 32.8 |
| `rmdir -p x/x/…/x` (1000 階層、50 回) | 82.2 ms ± 9.7 | 84.9 ms ± 8.5 |
| `rmdir e` (起動時間、2000 回) | 1.3 ms ± 0.2 | 1.4 ms ± 0.2 |

どれも差はばらつきの範囲内。実行時間のほとんどはカーネルの `rmdir(2)` (とプロセスの起動) で、
コマンド側で減らせる処理はほとんど無い。

## GNU との差異

- **Windows**: `std::fs::remove_dir` (`RemoveDirectoryW`) で削除し、エラーコードを次のように対応させる。
  エラーの理由は Windows のメッセージになる。
  - `ERROR_DIR_NOT_EMPTY` を `ENOTEMPTY` とみなす。
  - `ERROR_ACCESS_DENIED`・`ERROR_WRITE_PROTECT`・`ERROR_SHARING_VIOLATION`・`ERROR_BUSY` を、
    空でない場合にも起きうるエラー (`EACCES` など) とみなす。空かどうかは `std::fs::read_dir` で調べる
    (シンボリックリンクを辿る)。
  - `ERROR_DIRECTORY` を `ENOTDIR` とみなす。
  - `-p` の区切りは `/` と `\` の両方とし、`C:\` のようなドライブの根は残す (`C:\a` の親は `C:\`、
    `C:a\b` の親は `C:a`)。UNC パス (`\\server\share`) や verbatim パス (`\\?\C:\...`) は特別に扱わない
    (`-p` で `\\?\C:` のような名前を親として削除しようとして失敗しうる)。`-p` で親の名前を作るときは
    UTF-16 として不正な名前を U+FFFD に置き換える。
  - ディレクトリへのシンボリックリンクやジャンクションは、`RemoveDirectoryW` がリンクそのものを削除する
    (Linux の `rmdir(2)` は `ENOTDIR` で失敗する)。`Symbolic link not followed` のメッセージも出ない。
- **標準出力を複製できない場合**: `-v` で標準出力の記述子の複製 (`dup`) が `EMFILE` などで失敗した場合
  (fast-shell だけで起きる)、`-v` の出力を捨てて削除を続け、最後に `write error: 理由` で終了コード 1。
- **SIGPIPE**: `-v` の出力先のパイプが閉じられた場合、シグナルで終了せず静かに続ける (終了コードは
  削除の結果だけで決まる)。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **プログラム名**: エラーメッセージと `-v` の出力の先頭は常に `rmdir:` (GNU は起動時のパス `argv[0]`)。
- **ヘルプ・バージョン**: 文面は独自 (`rmdir (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
