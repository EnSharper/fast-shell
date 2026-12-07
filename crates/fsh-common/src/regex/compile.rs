//! 構文木から命令列へのコンパイル。

use std::collections::HashMap;

use super::charset::{ByteSet, Class};
use super::parse::{Look, Node};
use super::Error;

/// 命令。
#[derive(Clone, Debug)]
pub(super) enum Inst {
    Byte(u8),
    /// [`Program::sets`] の中の番号の集合 (命令を小さく保つため、集合は別に持つ)。
    Set(u32),
    /// UTF-8 の `.` (1 文字)。C ロケールの `.` は `Set` にする。
    Any,
    Class(Box<Class>),
    Look(Look),
    Split(usize, usize),
    Jmp(usize),
    Save(usize),
    Backref(usize),
    /// 繰り返しの本体に入ったことを記録する (後方参照ありの探索で空の反復を止める)。
    Mark(usize),
    /// 繰り返しの本体が空でなかったことを確認する。空だった場合は、そこで得たグループの値を
    /// 保ったまま繰り返しの出口 (2 つ目) へ進む (glibc と同じく空の反復を 1 回だけ許す)。
    Check(usize, usize),
    /// 繰り返しを抜けたので、記録を消す (バックトラックの状態の数を減らす)。
    Unmark(usize),
    Match,
}

/// コンパイル後の命令数の上限 (区間指定の展開で巨大になる場合)。
///
/// 命令は 64 ビットで 24 バイト、Pike VM の作業領域は触れた分だけ命令あたり最大 16 バイト
/// (C ロケール) なので、上限いっぱいでも 400 MB 程度に収まる。GNU は同じ大きさのパターン
/// (`.\{30000\}\{200\}` で約 600 万命令) に 1 GB 以上を使う。
pub(super) const MAX_PROGRAM: usize = 1 << 23;

/// コンパイルの結果。
#[derive(Debug)]
pub(super) struct Program {
    pub(super) prog: Vec<Inst>,
    /// 繰り返しの数 (`Mark` の番号の数)。
    pub(super) n_marks: usize,
    /// `Inst::Set` の集合。
    pub(super) sets: Vec<ByteSet>,
    /// 省略できる繰り返しの本体そのものであるグループを閉じる `Save` の位置 (昇順。glibc の
    /// `opt_subexp`。グループの範囲を求めるときに使う)。
    pub(super) opt_closes: Vec<usize>,
}

/// `node` をコンパイルする (末尾に `Match` を置く)。
///
/// `glibc_shape` なら、`<re>{n,m}` の省略できる部分を glibc と同じ形に展開する (グループの範囲を
/// 求めるとき用。[`Compiler::compile`] の `Node::Repeat` を参照)。
pub(super) fn compile(node: &Node, glibc_shape: bool) -> Result<Program, Error> {
    let mut c = Compiler {
        glibc_shape,
        prog: Vec::new(),
        n_marks: 0,
        sets: Vec::new(),
        set_ids: HashMap::new(),
        opt_closes: Vec::new(),
        dup: 0,
    };
    c.compile(node)?;
    c.push(Inst::Match)?;
    Ok(Program {
        prog: c.prog,
        n_marks: c.n_marks,
        sets: c.sets,
        opt_closes: c.opt_closes,
    })
}

struct Compiler {
    glibc_shape: bool,
    prog: Vec<Inst>,
    n_marks: usize,
    sets: Vec<ByteSet>,
    set_ids: HashMap<ByteSet, u32>,
    opt_closes: Vec<usize>,
    /// 複製した写しの中をコンパイルしている深さ (0 なら元の木)。
    dup: usize,
}

impl Compiler {
    fn push(&mut self, inst: Inst) -> Result<(), Error> {
        if self.prog.len() >= MAX_PROGRAM {
            return Err(Error::Size);
        }
        self.prog.push(inst);
        Ok(())
    }

    fn compile(&mut self, node: &Node) -> Result<(), Error> {
        match node {
            Node::Empty => {}
            Node::Byte(b) => self.push(Inst::Byte(*b))?,
            Node::Set(set) => {
                let next = self.sets.len() as u32;
                let id = *self.set_ids.entry(*set).or_insert(next);
                if id == next {
                    self.sets.push(*set);
                }
                self.push(Inst::Set(id))?;
            }
            Node::Any => self.push(Inst::Any)?,
            Node::Class(c) => self.push(Inst::Class(c.clone()))?,
            Node::Look(l) => self.push(Inst::Look(*l))?,
            Node::Group(n, idx) => {
                self.push(Inst::Save(2 * idx))?;
                self.compile(n)?;
                self.push(Inst::Save(2 * idx + 1))?;
            }
            Node::Backref(idx) => self.push(Inst::Backref(*idx))?,
            Node::Concat(v) => {
                for n in v {
                    self.compile(n)?;
                }
            }
            Node::Alt(v) => {
                // glibc は `a\|b\|c` を ((a|b)|c) の 2 分木にし、分岐の先の節点の番号順に試す。
                // 空の分岐の先は選択の後ろの節点 (番号が大きい) なので、2 分木の各段で空の側を
                // 後に試す (`\|a\|b` は a、空、b の順)。グループの範囲を求めるときの順序に効く
                let mut order: Vec<&Node> = Vec::with_capacity(v.len());
                for n in v {
                    if order.len() == 1 && matches!(order[0], Node::Empty) {
                        order.insert(0, n);
                    } else {
                        order.push(n);
                    }
                }
                let v = order;
                let mut jumps = Vec::new();
                for (i, n) in v.iter().enumerate() {
                    if i + 1 < v.len() {
                        let split = self.prog.len();
                        self.push(Inst::Split(split + 1, 0))?;
                        self.compile(n)?;
                        jumps.push(self.prog.len());
                        self.push(Inst::Jmp(0))?;
                        let next = self.prog.len();
                        self.prog[split] = Inst::Split(split + 1, next);
                    } else {
                        self.compile(n)?;
                    }
                }
                let end = self.prog.len();
                for j in jumps {
                    self.prog[j] = Inst::Jmp(end);
                }
            }
            Node::Repeat(n, min, max) => {
                // glibc は `<re>{n,m}` の本体を複製して並べる。省略できるグループの印
                // (`opt_subexp`) は複製では消え、元の木 (最初の写し) にだけ残る。また最初の
                // 省略できる写しの本体がグループそのものなら、そのグループに印を付ける
                let mark = self.dup == 0;
                for k in 0..*min {
                    self.copy(n, k, false)?;
                }
                match max {
                    None => self.star(n, *min, mark)?,
                    Some(max) if self.glibc_shape => {
                        // 残りの `<re>{0,k}` は glibc と同じく ((<re>?<re>)?<re>)? の形にする
                        // (照合する文字列の集合は下の形と同じだが、グループの範囲を求めるときの
                        // 経路の優先順位が異なる。1 回だけ繰り返す場合は最後の写しを使う)。
                        // 外側の分岐から順に並べ、j 番目の分岐を飛ばす先は j 番目の写しの後
                        let k = (*max - *min) as usize;
                        let first = self.prog.len();
                        for _ in 0..k {
                            self.push(Inst::Split(0, 0))?;
                        }
                        for j in 1..=k {
                            self.copy(n, *min + j as u32 - 1, mark && j == 1)?;
                            let split = first + k - j;
                            self.prog[split] = Inst::Split(split + 1, self.prog.len());
                        }
                    }
                    Some(max) => {
                        // 残りの `<re>{0,k}` は (<re>(<re>...)?)? の形にする (glibc の形より
                        // 同時に進むスレッドが少ない)
                        let mut splits = Vec::new();
                        for k in *min..*max {
                            splits.push(self.prog.len());
                            self.push(Inst::Split(0, 0))?;
                            self.copy(n, k, mark && k == *min)?;
                        }
                        let end = self.prog.len();
                        for s in splits {
                            self.prog[s] = Inst::Split(s + 1, end);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// 繰り返しの `k` 番目 (0 から) の写しとして本体 `n` をコンパイルする。`mark` なら、本体が
    /// グループそのものであれば、それを閉じる `Save` を `opt_closes` に記録する (glibc の
    /// `parse_dup_op` の `mark_opt_subexp`)。
    fn copy(&mut self, n: &Node, k: u32, mark: bool) -> Result<(), Error> {
        let dup = usize::from(k > 0);
        self.dup += dup;
        let result = match n {
            Node::Group(inner, idx) if mark => self.opt_group(inner, *idx),
            _ => self.compile(n),
        };
        self.dup -= dup;
        result
    }

    /// 省略できるグループ (閉じる `Save` を `opt_closes` に記録する)。
    fn opt_group(&mut self, inner: &Node, idx: usize) -> Result<(), Error> {
        self.push(Inst::Save(2 * idx))?;
        self.compile(inner)?;
        self.opt_closes.push(self.prog.len());
        self.push(Inst::Save(2 * idx + 1))
    }

    /// `k` 番目の写しとして `n*` をコンパイルする (`opt` は [`Compiler::copy`] の `mark` と同じ)。
    fn star(&mut self, n: &Node, k: u32, opt: bool) -> Result<(), Error> {
        let mark = self.n_marks;
        self.n_marks += 1;
        let split = self.prog.len();
        self.push(Inst::Split(split + 1, 0))?;
        self.push(Inst::Mark(mark))?;
        self.copy(n, k, opt)?;
        let check = self.prog.len();
        self.push(Inst::Check(mark, 0))?;
        self.push(Inst::Jmp(split))?;
        let end = self.prog.len();
        self.push(Inst::Unmark(mark))?;
        self.prog[split] = Inst::Split(split + 1, end);
        self.prog[check] = Inst::Check(mark, end);
        Ok(())
    }
}

/// 一致の先頭になりうるバイトの集合 (glibc の fastmap) と、空文字列に一致しうるかを求める。
pub(super) fn first_bytes(prog: &[Inst], sets: &[ByteSet]) -> (ByteSet, bool) {
    let mut set = ByteSet::default();
    let mut seen = vec![false; prog.len()];
    let mut stack = vec![0];
    while let Some(pc) = stack.pop() {
        if std::mem::replace(&mut seen[pc], true) {
            continue;
        }
        match &prog[pc] {
            Inst::Byte(b) => set.insert(*b),
            Inst::Set(i) => set.union(&sets[*i as usize]),
            // UTF-8 の `.` は、ASCII 以外は不正なバイトにも一致しうるので全部を候補にする
            Inst::Any => set.union(&ByteSet::all()),
            Inst::Class(c) => {
                set.union(&c.ascii);
                (0x80..=0xffu8).for_each(|b| set.insert(b));
            }
            Inst::Match | Inst::Backref(_) => return (ByteSet::all(), true),
            Inst::Jmp(x) => stack.push(*x),
            Inst::Split(x, y) => {
                stack.push(*x);
                stack.push(*y);
            }
            Inst::Save(_) | Inst::Mark(_) | Inst::Check(..) | Inst::Unmark(_) | Inst::Look(_) => {
                stack.push(pc + 1)
            }
        }
    }
    (set, false)
}

/// 開始位置の候補を探す方法 (一致の先頭になりうるバイトをコンパイル時に求めておく)。
#[derive(Clone, Copy, Debug)]
pub(super) enum Prefilter {
    One(u8),
    Two(u8, u8),
    Three(u8, u8, u8),
    Set,
}

impl Prefilter {
    pub(super) fn new(set: &ByteSet) -> Self {
        let bytes: Vec<u8> = set.iter().take(4).collect();
        match bytes[..] {
            [a] => Prefilter::One(a),
            [a, b] => Prefilter::Two(a, b),
            [a, b, c] => Prefilter::Three(a, b, c),
            _ => Prefilter::Set,
        }
    }
}
