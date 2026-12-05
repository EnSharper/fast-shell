# Agent Skills

Claude Code が読み込むプロジェクト用のスキル。Rust のコーディングとレビューの一般的な指針を与える。

| スキル | 用途 |
| --- | --- |
| `rust-best-practices` | Rust のコードを書く・直すときの指針 (Google Rust Style Guide・Rust API Guidelines・Effective Rust・Rust Design Patterns・Microsoft Pragmatic Rust Guidelines の要約) |
| `rust-review` | Rust のコードや差分をレビューするときの観点と報告の形式 |

## 出典

- [morganlinton/BeautifulRust](https://github.com/morganlinton/BeautifulRust) のコミット `b9718436d77ee7bcf17cdcb6aa27628feb95d97a` (MIT License。著作権表示は `LICENSE-BeautifulRust`)
- 取り込んだのは `skills/rust-best-practices` と `skills/rust-review` の本文と参照資料だけ。各スキルの評価用データ (`evals/`) と、Bevy 用の参照資料 (`references/bevy.md`) は使わないため除いた。本文に残る `references/bevy.md` への参照は、Bevy を使わないので無視してよい
- `skills/rust-port` (他言語からの移植) は取り込んでいない。「元の言語の `strtol` やロケール依存の処理を再実装しない」「実際に来る入力でだけ一致させればよい」という方針が、GNU coreutils とバイト単位で同じ動作を目指すこのプロジェクトと合わないため

更新するときは、上流の該当ファイルを読んで内容を確認してから差し替え、上記のコミットを書き換える。スキルの本文はプロジェクト向けに書き換えず、プロジェクト固有の扱いは CLAUDE.md の「Rust スキル」に書く。
