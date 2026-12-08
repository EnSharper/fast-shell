# ベンチマーク

各コマンドは GNU coreutils 等の既存実装と [hyperfine](https://github.com/sharkdp/hyperfine) で比較します。

```bash
cargo build --release
hyperfine --warmup 3 'wc -l big.txt' './target/release/wc -l big.txt'
```

- 計測結果は PR の説明欄に記載してください (`benches/results/` は git 管理外)。
- 入力データは小・中・大 (例: 1 KiB / 10 MiB / 1 GiB) の複数サイズで計測します。
- 全コマンドをまとめて GNU coreutils 9.4 と比べたスクリプトは [bench/](../bench/)、その結果は
  [docs/benchmarks.md](../docs/benchmarks.md) にあります。
