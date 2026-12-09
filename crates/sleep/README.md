# sleep

指定した時間だけ待つ。GNU coreutils 9.4 の `sleep` と互換。

## 対応オプション

| オプション | 内容 |
|---|---|
| `--help`, `--version` | ヘルプ・バージョンの表示 |

- 時間 `NUMBER[SUFFIX]` は複数指定でき、その合計だけ待つ。接尾辞は `s` (秒。既定)、`m` (分)、`h` (時間)、`d` (日)。
- NUMBER は C の `strtod` と同じ形 (`fsh_common::xstrtod::strtod`): 先頭の空白、小数 (`.5`)、指数 (`1e3`)、
  16 進の浮動小数点数 (`0x1p-2`)、`inf` / `infinity`。あふれ (`1e999`) とアンダーフロー (`1e-999`) も受け付ける
  (GNU の条件 `xstrtod (...) || errno == ERANGE`)。負の数・NaN・数値の後ろの 2 文字以上・不正な接尾辞は
  `invalid time interval 'X'` (すべての不正な引数を表示してから `Try 'sleep --help' ...`)。
- 短いオプションは無いので `sleep -1` は `invalid option -- '1'`。負の数を渡すには `sleep -- -1`
  (`invalid time interval`)。時間の後ろの位置の `--help` も解釈する (`POSIXLY_CORRECT` のときを除く)。
- 引数が 1 つも無ければ `missing operand`。`sleep --` のように引数があって時間が無ければ 0 秒待つ (GNU と同じ)。
- 合計が `time_t` の最大値 + 1 秒以上 (`inf` を含む) なら終わりなく待つ (GNU の `xnanosleep` が `pause` するのと同じ)。
  それ未満は秒とナノ秒に分け、ナノ秒未満の端数は切り上げる (gnulib の `dtotimespec`)。
  シグナルで中断されたら残りを待ち直す。

## 高速化の方法

起動処理を減らしている (`#![no_main]`。詳細は [true の README](../true/README.md) を参照)。

### 計測結果

hyperfine (`-N`、3000 回) による GNU coreutils 9.4 との比較 (Linux x86-64、4 コアの VM)。

| コマンド | GNU | fast-shell |
|---|---|---|
| `sleep 0` | 1.1 ms ± 0.3 | 1.2 ms ± 0.4 |

差はばらつきの範囲内 (`libgcc_s.so` のコンストラクタの `cpuid` の分だけ平均ではやや遅い)。
上の値は v0.1.0-alpha.2 までの計測。`libgcc_s.so` の分は、その後に取り除いた ([true の README](../true/README.md) を参照)。
あわせて、間隔の解析 (`fsh_common::xstrtod`) で memchr クレートが初回に CPU の機能を調べる `cpuid` 8 回
(VM では 40〜80 µs) も取り除いた。

## GNU との差異

- **`time_t` の大きさ**: 終わりなく待つ境界は、すべてのプラットフォームで 64 ビットの `time_t` の最大値
  (約 9.2e18 秒) とする。32 ビットの `time_t` でビルドされた GNU では 2^31 秒が境界になる。
- **小数点**: 常に `.` で解析する (GNU の `cl_strtod` はロケールの小数点 (`de_DE` なら `,`) も受け付ける)。
- **SIGPIPE**: SIGPIPE を無視するのは `--help` / `--version` を書く直前だけで、その出力先のパイプが
  閉じられた場合はシグナルで終了せず終了コード 0 で静かに終了する。待っている間と、エラーメッセージを
  書くときは GNU と同じく既定の動作のまま (SIGPIPE を受けたら、または閉じたパイプの標準エラーに
  エラーメッセージを書いたら、シグナルで終了する)。
- **不正なオプション**: `-` に続く非 ASCII のバイトは `\377` の形にエスケープして表示し、
  非 UTF-8 の長いオプション名は U+FFFD に置き換えて表示する (GNU は生のバイトを出力する)。
- **ヘルプ・バージョン**: 文面は独自 (`sleep (fast-shell) <バージョン>`)。メッセージの翻訳には対応しない。
