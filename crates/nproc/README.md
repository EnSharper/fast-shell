# nproc

現在のプロセスが使える処理装置 (CPU) の数を出力する。GNU coreutils 9.4 の `nproc` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `--all` | 導入されている処理装置の数を出力する |
| `--ignore=N` | 可能なら N 個を除いた数を出力する |
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- 数え方は GNU 9.4 が使う gnulib の `num_processors` の移植。
  - 既定 (`NPROC_CURRENT_OVERRIDABLE`): `OMP_NUM_THREADS` が正の値ならそれを使う (`OMP_THREAD_LIMIT` が正の値なら
    それを上限にする)。無ければ現在のプロセスの CPU アフィニティ (`sched_getaffinity`) の数、それが取れなければ
    `sysconf (_SC_NPROCESSORS_ONLN)` を、`OMP_THREAD_LIMIT` を上限にして使う。
  - `--all` (`NPROC_ALL`): `sysconf (_SC_NPROCESSORS_CONF)`。OpenMP の環境変数は見ない。glibc の Linux で
    1 か 2 のとき (/sys や /proc が無い場合) は、アフィニティの数の方が大きければそれを使う。
  - どれも取れなければ 1。
- OpenMP の環境変数は gnulib の `parse_omp_threads` と同じく、前後の空白 (C ロケールの `isspace`) を許し、
  `,` で区切られた入れ子の指定は最初の値を使う。数字で始まらない値・数字の後ろに余計な文字がある値・0 は
  未設定と同じ。`unsigned long` に収まらない値は (`strtoul` と同じく) その最大値になる。
- GNU 9.4 の gnulib は cgroup の CPU クォータ (cgroup v2 の `cpu.max` 等) を読まない。`sched_getaffinity` は
  `cpu_set_t` の固定の大きさ (1024 個) で 1 回だけ問い合わせ、CPU が 1024 個を超えて失敗したら
  `sysconf (_SC_NPROCESSORS_ONLN)` に移る。本実装も同じ (`std::thread::available_parallelism` は cgroup の
  クォータで数を減らすため使わない)。
- `sysconf` は Rust が使う libc (glibc) をそのまま呼ぶため、`/sys/devices/system/cpu/online` などの読み方は
  GNU と同じになる。
- `--ignore=N` の N は 10 進の整数 (`xdectoumax (optarg, 0, ULONG_MAX, ...)`)。不正な値は
  `nproc: invalid number: 'x'` (終了コード 1。オプションを読んだ時点で報告するため、後ろの `--help` より先)、
  `unsigned long` に収まらない値は `...: Value too large for defined data type`。N が数以上なら 1 を出力する。
- オプションでない引数があれば `nproc: extra operand 'a'` (終了コード 1)。`POSIXLY_CORRECT` でなければ
  オペランドの後ろのオプションも解釈する。エラーメッセージの引用符はロケールに従う ('…' / ‘…’)。
- 書き込みに失敗したら `nproc: write error: ...` で終了コード 1 (`>/dev/full`、`>&-`)。

## 高速化の方法

- 起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。

### 計測結果

hyperfine (`-N`、5000 回) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM。他の作業と並行して
計測したため、ばらつきが大きい)。

| コマンド | GNU (平均 / 中央値) | fast-shell (平均 / 中央値) |
|---|---|---|
| `nproc` | 1.46 ms / 1.35 ms | 2.24 ms / 1.60 ms |
| `nproc --all` | 2.05 ms / 1.49 ms | 2.11 ms / 1.41 ms |

処理は数回のシステムコールだけなので、差は起動時間のばらつきの範囲内 (`libgcc_s.so` のコンストラクタの `cpuid` の分だけ
やや遅いことがある)。
上の値は v0.1.0-alpha.2 までの計測。`libgcc_s.so` の分は、その後に取り除いた ([true の README](../true/README.md) を参照)。

## GNU との差異

- **macOS**: gnulib と同じく、アフィニティを問い合わせる手段が無いので `sysconf (_SC_NPROCESSORS_ONLN)`
  (`--all` は `_SC_NPROCESSORS_CONF`) を使い、取れなければ `sysctl (hw.ncpu)` を使う。
- **Windows**: gnulib と同じく、既定は `GetProcessAffinityMask` のプロセスのマスクのビット数 (現在の
  プロセッサグループの中だけ。64 個まで、32 ビットの Windows では 32 個まで)、取れなければ `GetSystemInfo` の
  `dwNumberOfProcessors`。`--all` は `GetSystemInfo` の `dwNumberOfProcessors` (現在のプロセッサグループの中の
  論理プロセッサの数)。`--ignore` の上限は `unsigned long` が 32 ビットなので
  4294967295 (GNU の mingw 版と同じ)。
- **SIGPIPE**: 出力先のパイプが閉じられた場合、シグナルで終了せず終了コード 0 で静かに終了する。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **ヘルプ・バージョン**: 文面は独自 (`nproc (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
