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
| `groups` | 1.05 ms ± 0.26 (最小 0.83) | 1.40 ms ± 1.05 (最小 0.94) |
| `groups ubuntu root` | 1.13 ms ± 0.35 (最小 0.89) | 1.26 ms ± 0.35 (最小 1.04) |

平均では GNU より遅い (`groups` で約 3 割、`groups ubuntu root` で約 1 割。最小値でも 1 割前後)。時間の大半は動的リンクと NSS の読み込みで、fast-shell は libselinux・libpcre2 を読み込まない代わりに Rust の実行ファイルが読み込んでいた `libgcc_s.so` のコンストラクタの `cpuid` の分だけ遅い。
上の値は v0.1.0-alpha.2 までの計測。`libgcc_s.so` の分は、その後に取り除いた ([true の README](../true/README.md) を参照)。

## GNU との差異

id の README の「GNU との差異」を参照 (プログラム名は `groups:`、バージョンは
`groups (fast-shell) <バージョン>`)。
