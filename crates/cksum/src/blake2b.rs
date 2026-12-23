//! 出力の長さを実行時に決める BLAKE2b (`b2sum -l`・`cksum -a blake2b -l`)。
//!
//! `blake2` 0.10 の `Blake2bVar` に当たる型。0.11 には無く、`Blake2b<OutSize>` は長さを型で決めるため、
//! 圧縮関数を持つ `Blake2bVarCore` に、`digest` のバッファを組み合わせて作る。

use blake2::Blake2bVarCore;
use digest::block_api::{Buffer, UpdateCore, VariableOutputCore};
use digest::Output;

/// BLAKE2b の計算途中の状態。
#[derive(Clone)]
pub struct Blake2b {
    core: Blake2bVarCore,
    buffer: Buffer<Blake2bVarCore>,
    /// 出力のバイト数 (1〜64)。
    len: usize,
}

impl Blake2b {
    /// 出力が `len` バイト (1〜64) の状態を作る。長さはパラメータとして結果の全体に影響する
    /// (長い出力の先頭を切り出したものとは異なる)。
    pub fn new(len: usize) -> Blake2b {
        Blake2b {
            core: Blake2bVarCore::new(len).expect("BLAKE2b output length is in 1..=64"),
            buffer: Buffer::<Blake2bVarCore>::default(),
            len,
        }
    }

    pub fn update(&mut self, data: &[u8]) {
        let Blake2b { core, buffer, .. } = self;
        buffer.digest_blocks(data, |blocks| core.update_blocks(blocks));
    }

    pub fn finalize(mut self) -> Vec<u8> {
        let mut full = Output::<Blake2bVarCore>::default();
        self.core
            .finalize_variable_core(&mut self.buffer, &mut full);
        // BLAKE2b の `TRUNC_SIDE` は `Left` (先頭を残す)
        full[..self.len].to_vec()
    }
}
