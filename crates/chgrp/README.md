# chgrp

ファイルのグループを変える。GNU coreutils 9.4 の `chgrp` と互換。

処理はすべて [chown](../chown/README.md) のライブラリ (`chown::run`。GNU の `chown-core.c` に当たる) と
共有し、このクレートは `chown::Mode::Chgrp` を渡して呼ぶだけになっている。走査・シンボリックリンクの
扱い・`-c`・`-v` の表示・`--preserve-root`・GNU との差異は chown の README を参照。

## 対応オプション

`--from` が無いことを除き chown と同じ (`-c`・`-f`・`-v`・`--dereference`・`-h`・`--no-preserve-root`・
`--preserve-root`・`--reference=RFILE`・`-R`・`-H`・`-L`・`-P`・`--help`・`--version`)。
`--reference` は `RFILE` のグループだけを使う。

## chown との違い (GNU と同じ)

- `GROUP` は `getgrnam` で引き、見つからなければ 10 進数として解釈する (chown の `:GROUP` と異なり、`+` で
  始まる名前も引き、`4294967295` (`(gid_t) -1`) も受け付けて変えない指定になる)。どちらでもなければ
  `chgrp: invalid group: 'X'` (終了コード 1)。
- 空の `GROUP` は何も変えない指定。
- `-c`・`-v` の表示は `changed group of 'F' from OLD to NEW`・`group of 'F' retained as OLD`・
  `failed to change group of 'F' from OLD to NEW`。新しい側は指定したとおりの文字列 (`+5` なら `+5`)。
  空の `GROUP` では `ownership of 'F' retained` になる。
- 失敗は `changing group of 'F': 理由`。

## 計測結果

chown の README の「計測結果」を参照 (`chgrp -RH 0 t` と `chgrp -v root one`)。
