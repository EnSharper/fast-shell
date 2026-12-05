# fast-shell

Linux の標準シェルコマンド (coreutils 等) を、より高速に動作するよう Rust で再実装することを目指すプロジェクトです。

## 方針

- **高速性優先**: 大きなバッファでの I/O、不要なアロケーションの削減、SIMD (`memchr` 等) の活用、必要に応じた並列化。
- **互換性**: 主要なオプションと出力形式は GNU 版と互換にする。非互換な点は各コマンドのドキュメントに明記する。
- **計測で判断**: 高速化の効果は必ず [hyperfine](https://github.com/sharkdp/hyperfine) で既存実装と比較する ([benches/README.md](benches/README.md))。

## 対応プラットフォーム

| OS | アーキテクチャ | Rust ターゲット | サポート |
|---|---|---|---|
| Linux | x86-64 | `x86_64-unknown-linux-gnu` | Tier 1 (動作保証) |
| Linux | x86 (32bit) | `i686-unknown-linux-gnu` | Tier 1 (動作保証) |
| Linux | ARM64 | `aarch64-unknown-linux-gnu` | Tier 2 (対応予定・動作保証なし) |
| Windows | x86-64 | `x86_64-pc-windows-msvc` | Tier 1 (動作保証) |
| Windows | x86 (32bit) | `i686-pc-windows-msvc` | Tier 1 (動作保証) |
| Windows | ARM64 | `aarch64-pc-windows-msvc` | Tier 2 (対応予定・動作保証なし) |
| macOS | Apple Silicon (ARM64) | `aarch64-apple-darwin` | Tier 1 (動作保証) |

- **Tier 1**: CI でビルド・テストが通ることを必須とする。
- **Tier 2**: CI でビルド・テストを実行する。ビルドの失敗はマージを妨げるが、テストの失敗は許容する。

## 構成

```
crates/
  fsh-common/   # 各コマンドで共有するユーティリティ
  <command>/    # コマンドごとのクレート
benches/        # ベンチマーク手順
```

## 実装済みのコマンド

| コマンド | 内容 | 詳細 |
|---|---|---|
| `cat` | ファイルを連結して標準出力に書き出す | [crates/cat](crates/cat/README.md) |
| `wc` | 行数・単語数・文字数・バイト数を数える | [crates/wc](crates/wc/README.md) |

## ビルド・テスト

```bash
cargo build --release
cargo test --workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
```

## 開発フロー

1. `main` から `feature/<機能名>` ブランチを作成 (例: `feature/wc`, `feature/cat`)
2. 実装・テスト・ベンチマーク
3. `main` 向けに PR を作成し、レビュー後にマージ

## ライセンス

[MIT License](LICENSE) © 2026 DaikiKobayashi

使用・改変・再配布・商用利用は自由です。ただし、ソフトウェアのコピーまたは主要部分には、上記の著作権表示と許諾表示を含めてください。

`.claude/hooks/japanese-guard.*` は第三者のソフトウェア ([claude-code-japanese-guard](https://github.com/minorun365/claude-code-japanese-guard)) を取り込んだもので、[Apache License 2.0](.claude/hooks/japanese-guard.LICENSE) が適用されます。
