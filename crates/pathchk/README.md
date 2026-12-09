# pathchk

ファイル名が有効か・移植可能かを検査する。GNU coreutils 9.4 の `pathchk` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `-p` | 多くの POSIX システムで有効か (`_POSIX_PATH_MAX` = 256・`_POSIX_NAME_MAX` = 14 と移植可能な文字集合 `A-Za-z0-9._-`) を検査する |
| `-P` | 空の名前と、`-` で始まる要素を検査する |
| `--portability` | すべての POSIX システムで有効かを検査する (`-p -P` と同じ) |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- GNU と同じく、最初の NAME 以降はすべて NAME として扱う (`POSIXLY_CORRECT` に関係なく。GNU の `getopt` の `+pP`)。
- オプションなしでは、`lstat` で名前を調べ (存在しない場合の `ENOENT` は誤りとしない。途中のディレクトリが
  検索できない等は誤り)、存在しない名前は長さを `pathconf` で求めた上限と比べる。GNU と同じく:
  - 全体の長さは 256 バイト以上のときだけ `pathconf ("/" または ".", _PC_PATH_MAX)` と比べる。
  - 要素の長さは 14 バイトを超える要素があるときだけ、各要素を含むディレクトリ (要素の直前までの文字列。
    先頭の要素なら `.`) の `pathconf (_PC_NAME_MAX)` と比べる。ディレクトリが存在しない (`ENOENT`) 場合は、
    以降の要素に存在する最も近い親の上限を使う。
- 検査の順序 (先頭の `-` → 空の名前 → 文字集合 / `lstat` → 全体の長さ → 要素の長さ) と、最初に見つかった
  誤りだけを表示する点、エラーメッセージ・クォートの形式・終了コード (誤りが 1 つでもあれば 1) も GNU と同じ。
- 長さはロケールに関係なくバイト数で数える (GNU と同じ)。`-p` の移植できない文字は、UTF-8 ロケールでは
  `mbrlen` と同じく 1 文字 (不正なバイト列なら 1 バイト) を表示する。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。
- Unix では NAME を `argv` から複製せずに参照し (オプションの部分だけを `OsString` にして解析する)、
  `lstat` を直接呼ぶ (std の `symlink_metadata` は Linux では属性の多い `statx` を使い、`CString` も作る)。
  多数の NAME を渡したときの命令数は GNU と同程度 (3000 個で 約 50 万命令)。

### 計測結果

hyperfine (`-N`) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM。他の処理と並行しているため
ばらつきが大きい)。`xargs` は `find /usr -maxdepth 4` の 23505 個の名前 (8 回の起動に分かれる)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `pathchk /usr/bin/sort` | 1.3 ms ± 0.4 | 1.4 ms ± 0.5 |
| `pathchk -p /usr/bin/sort` | 1.2 ms ± 0.3 | 1.4 ms ± 0.7 |
| `xargs pathchk` (23505 個) | 46.2 ms ± 3.0 | 51.5 ms ± 7.8 |
| `xargs pathchk -p` (23505 個) | 29.4 ms ± 3.2 | 26.2 ms ± 2.3 |
| `xargs pathchk -P` (23505 個) | 49.5 ms ± 3.8 | 50.8 ms ± 3.6 |

起動 1 回あたりの差 (0.1 ms 程度) は `libgcc_s.so` のコンストラクタの `cpuid` の分 (他のコマンドと同じ)。
`-p` (`lstat` を呼ばない) では文字集合の検査が速い分だけ GNU より速い。
上の値は v0.1.0-alpha.2 までの計測。`libgcc_s.so` の分は、その後に取り除いた ([true の README](../true/README.md) を参照)。

オプションなしと `-P` では処理時間の大半が起動と `lstat` (カーネル) で、同じ条件で 10 回ずつ
起動を繰り返した別の計測では GNU と差が無かった (3000 個の NAME で GNU 101.1 ms ± 16.9、fast-shell 99.9 ms ± 13.0)。

## GNU との差異

- **Windows**: `pathconf` が無いため、要素の上限を 255 (NTFS 等)、全体の上限を `MAX_PATH` の 260
  (終端を含むので 259 バイトまで) として扱う (GNU を mingw でビルドした場合は gnulib に `pathconf` が無く、
  `_POSIX_NAME_MAX` の 14 と `_POSIX_PATH_MAX` の 256 になる)。長さは名前を UTF-8 にしたバイト数で数え、
  区切りは `/` だけとする (`\` やドライブ文字は特別扱いしない。GNU の mingw 版も同じ)。
  `lstat` の代わりに `symlink_metadata` を使い、エラーメッセージは Windows の文言になる。
- **ロケール**: UTF-8 かどうかは `LC_ALL`・`LC_CTYPE`・`LANG` の名前で判断し (`fsh_common::locale`)、
  UTF-8 以外の多バイトのロケール (EUC-JP 等) の文字の区切りには対応しない (1 バイトずつ扱う)。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **ヘルプ・バージョン**: 文面は独自 (`pathchk (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
