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
pub(super) struct Program {
    pub(super) prog: Vec<Inst>,
    /// 繰り返しの数 (`Mark` の番号の数)。
    pub(super) n_marks: usize,
    /// `Inst::Set` の集合。
    pub(super) sets: Vec<ByteSet>,
}

/// `node` をコンパイルする (末尾に `Match` を置く)。
pub(super) fn compile(node: &Node) -> Result<Program, Error> {
    let mut c = Compiler {
        prog: Vec::new(),
        n_marks: 0,
        sets: Vec::new(),
        set_ids: HashMap::new(),
    };
    c.compile(node)?;
    c.push(Inst::Match)?;
    Ok(Program {
        prog: c.prog,
        n_marks: c.n_marks,
        sets: c.sets,
    })
}

struct Compiler {
    prog: Vec<Inst>,
    n_marks: usize,
    sets: Vec<ByteSet>,
    set_ids: HashMap<ByteSet, u32>,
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
                for _ in 0..*min {
                    self.compile(n)?;
                }
                match max {
                    None => self.star(n)?,
                    Some(max) => {
                        // 残りの `<re>{0,k}` は (<re>(<re>...)?)? の形にする
                        let mut splits = Vec::new();
                        for _ in *min..*max {
                            splits.push(self.prog.len());
                            self.push(Inst::Split(0, 0))?;
                            self.compile(n)?;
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

    fn star(&mut self, n: &Node) -> Result<(), Error> {
        let mark = self.n_marks;
        self.n_marks += 1;
        let split = self.prog.len();
        self.push(Inst::Split(split + 1, 0))?;
        self.push(Inst::Mark(mark))?;
        self.compile(n)?;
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
