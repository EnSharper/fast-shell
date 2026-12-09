# basename

ファイル名から先頭のディレクトリ部分を取り除いて出力する (接尾辞も取り除ける)。GNU coreutils 9.4 の `basename` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-a`, `--multiple` | すべての引数を NAME として扱う |
| `-s`, `--suffix=SUFFIX` | 末尾の SUFFIX を取り除く (`-a` を含意。複数指定したら最後のもの) |
| `-z`, `--zero` | 各行を改行ではなく NUL で終える |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- `-a` / `-s` が無ければ旧形式 `basename NAME [SUFFIX]` として解釈し、3 つ以上なら `extra operand` のエラー。
- GNU の短いオプションは `"+as:z"` なので、`POSIXLY_CORRECT` に関わらず最初の NAME 以降はすべて NAME
  (`basename a -s` の `-s` は接尾辞)。
- 最後の要素の後ろの `/` は取り除く (`a/b//` → `b`)。根は `/` (`//`、`///` も `/`)。空文字列は空行。
- 接尾辞は名前全体と同じなら取り除かない (`basename .h .h` → `.h`)。結果が根なら接尾辞を扱わない
  (`basename // /` → `/`)。
- ファイル名は (UTF-8 ロケールでも) バイト列として扱う。非 UTF-8 のバイトもそのまま出力する。
- エラーメッセージ (`extra operand` の引用符はロケールに従う ('…' / ‘…’))、終了コードも GNU と同じ。
  書き込みに失敗したら `basename: write error: ...` で終了コード 1 (`>/dev/full`、`>&-`)。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
- 引数は複製せずに argv の文字列をそのまま使う (`fsh_common::argv`。`std::env::args_os()` は引数ごとに
  `OsString` を確保し、引数が数千個あると確保とページフォルトで GNU より遅くなる)。
- 出力はまとめて 1 回の `write` で書く。

### 計測結果

hyperfine (`-N`) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `basename /usr/bin/sort` | 1.1 ms ± 0.3 | 1.2 ms ± 0.4 |
| `basename -a -s .txt` (3000 個の NAME) | 2.0 ms ± 0.5 | 2.2 ms ± 0.5 |

差はばらつきの範囲内 (`libgcc_s.so` のコンストラクタの `cpuid` と、引数の `OsString` への複製の分だけ平均ではやや遅い)。
上の値は v0.1.0-alpha.2 での計測。`libgcc_s.so` の分と引数の複製は、その後に取り除いた ([true の README](../true/README.md)・
`fsh_common::argv` を参照)。

## GNU との差異

- **Windows のパス**: GNU を Windows 向けにビルドした場合 (gnulib の `ISSLASH`・`FILE_SYSTEM_PREFIX_LEN`) と同じく、
  Windows では `/` に加えて `\` も区切りとし、ドライブ名 (`C:`) を飛ばす (`basename 'C:\dir\file'` は `file`、
  `basename 'C:\'` は `C:\`)。ドライブ名で始まる結果からは接尾辞を取り除かない。最後の要素がドライブ名の形で
  始まる場合は、ドライブ名と紛れないよう先頭に `./` を付ける (`basename 'a\b:c'` は `./b:c`。接尾辞は取り除く)。
  ファイル名は UTF-8 に変換して扱う。Unix では Linux の GNU と同じく `/` だけを区切りとする。
- **SIGPIPE**: 出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了する。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **ヘルプ・バージョン**: 文面は独自 (`basename (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
