# groups

ユーザー (省略すれば実行中のプロセス) の所属するグループの名前を表示する。GNU coreutils 9.4 の
`groups` と互換。

処理はすべて [id](../id/README.md) のライブラリ (`id::run_groups`。グループの一覧の表示は GNU の
`group-list.c` に当たる) と共有し、このクレートはそれを呼ぶだけになっている。グループの調べ方
(`getgroups`・`getgrouplist` と重複の除去)・macOS と Windows の扱い・GNU との差異は id の README を参照。

## 対応オプション

| オプション | 内容 |
|---|---|
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- 引数が無ければ、実行中のプロセスの実 GID、(違えば) 実効 GID、補助グループの名前を空白で区切って
  表示する (`id -Gn` と同じ)。
- 引数はユーザー名 (`getpwnam` で引く。id と違い数字を UID としては扱わない)。各ユーザーについて
  `USER : グループ...` を表示する。見つからなければ `groups: 'X': no such user` を表示して次に進み、
  終了コード 1。
- 名前を引けないグループは `cannot find name for group ID N` を表示して数字を出力し、終了コード 1。
- オプションは前から順に解釈する (`groups root --help` はヘルプ)。`POSIXLY_CORRECT` なら最初の
  オペランド以降はすべてユーザー名として扱う。
- 書き込みに失敗したら `groups: write error: ...` で終了コード 1。

### 計測結果

hyperfine (`-N`、3000 回) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `groups` | MEASURE | MEASURE |
| `groups ubuntu root` | MEASURE | MEASURE |

## GNU との差異

id の README の「GNU との差異」を参照 (プログラム名は `groups:`、バージョンは
`groups (fast-shell) <バージョン>`)。
