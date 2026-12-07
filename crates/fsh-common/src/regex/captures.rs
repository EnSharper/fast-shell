//! 一致したグループの範囲を求める (glibc の `set_regs`)。

use super::backtrack::{backtrack_limit, StateSet, MAX_BACKTRACK_BYTES};
use super::charset::ByteSet;
use super::compile::Inst;
use super::{Regex, SearchError};

/// グループの位置が未設定であることを表す値 (glibc の -1)。
pub(super) const UNSET: u64 = u64::MAX;

/// 範囲 `s..e` に一致することが分かっている場合に、各グループ (1 番から) の
/// `(開始, 終了)` を求める ([`UNSET`] は未設定)。
///
/// glibc の `set_regs` は、一致の終端に届く経路のうち、選択と繰り返しの分岐で前の方
/// (選択の左側、繰り返しの本体に入る方) を優先して最初に見つかったものでグループの値を決める。
/// ここでは同じ順で深さ優先に経路を探す (一度調べた状態は記録して、たどり直さない)。
/// グループの値の更新は glibc の `update_regs` と同じ規則による。
///
/// - グループを開いたら開始を記録し、終了を未設定にする。
/// - 空でない中身で閉じたら終了を記録し、すべてのグループの値を控える。
/// - 空の中身で閉じたとき、省略できる繰り返しの本体そのもの (`\(a*\)*` 等) で、控えに
///   そのグループの値があれば、すべてのグループの値を控えに戻す (前の反復の値を残す)。
///   それ以外なら終了を記録する。
pub(super) fn find(
    re: &Regex,
    hay: &[u8],
    s: usize,
    e: usize,
) -> Result<Option<Vec<(u64, u64)>>, SearchError> {
    // glibc は、一致の終端の状態にある終了の節点のうち番号の最も小さいものに届く経路だけを
    // 選ぶ。位置の条件 (`^` `\b` 等) を通った後の節点は条件付きの複製 (番号が大きい) になるので、
    // 最後に文字を読んだ後に位置の条件を通らない経路があれば、それが選ばれる
    match walk(re, hay, s, e, false)? {
        Some(caps) => Ok(Some(caps)),
        None => walk(re, hay, s, e, true),
    }
}

/// [`find`] の 1 回の探索。`constrained` が偽なら、最後に文字を読んだ後 (または開始位置から)
/// 位置の条件を通らずに一致に届く経路だけを探す。
fn walk(
    re: &Regex,
    hay: &[u8],
    s: usize,
    e: usize,
    constrained: bool,
) -> Result<Option<Vec<(u64, u64)>>, SearchError> {
    // 区間指定を glibc と同じ形に展開した命令列があれば、それを使う
    let (prog, sets, n_marks, opt_closes): (&[Inst], &[ByteSet], usize, &[usize]) =
        match &re.cap_program {
            Some(p) => (&p.prog, &p.sets, p.n_marks, &p.opt_closes),
            None => (&re.prog, &re.sets, re.n_marks, &re.opt_closes),
        };
    let ng = re.n_groups;
    let n_words = n_marks.div_ceil(64);
    // 1 つの経路: [命令, 位置, 位置の条件を通ったか, 印, グループの値 (2 語ずつ),
    // 控え (2 語ずつ)]
    let marks_at = 3;
    let caps_at = marks_at + n_words;
    let prev_at = caps_at + 2 * ng;
    let width = prev_at + 2 * ng;
    // 後方参照されるグループ (状態の記録のキーに値と控えを含める)
    let refs: Vec<usize> = (1..=ng.min(31))
        .filter(|g| re.referenced & (1 << g) != 0)
        .collect();
    let key_len = caps_at + 4 * refs.len();
    let limit = re.state_limit.unwrap_or_else(|| backtrack_limit(hay.len()));
    let mut seen = StateSet::default();
    seen.reset(key_len);
    let mut key = vec![0u64; key_len];
    let mut stack: Vec<u64> = Vec::new();
    let mut t = vec![UNSET; width];
    t[0] = 0;
    t[1] = s as u64;
    t[2] = 0;
    t[marks_at..caps_at].fill(u64::MAX);
    stack.extend_from_slice(&t);
    while !stack.is_empty() {
        let top = stack.len() - width;
        t.copy_from_slice(&stack[top..]);
        stack.truncate(top);
        loop {
            let pc = t[0] as usize;
            let pos = t[1] as usize;
            if pos > e {
                break;
            }
            match &prog[pc] {
                Inst::Match => {
                    if pos == e && (constrained || t[2] == 0) {
                        let caps = t[caps_at..prev_at]
                            .chunks_exact(2)
                            .map(|c| (c[0], c[1]))
                            .collect();
                        return Ok(Some(caps));
                    }
                    break;
                }
                Inst::Jmp(x) => t[0] = *x as u64,
                Inst::Split(x, y) => {
                    key[..caps_at].copy_from_slice(&t[..caps_at]);
                    for (i, &g) in refs.iter().enumerate() {
                        let k = caps_at + 4 * i;
                        let c = caps_at + 2 * (g - 1);
                        let p = prev_at + 2 * (g - 1);
                        key[k..k + 2].copy_from_slice(&t[c..c + 2]);
                        key[k + 2..k + 4].copy_from_slice(&t[p..p + 2]);
                    }
                    if seen.contains(&key) {
                        break;
                    }
                    if seen.len() >= limit || seen.bytes() + stack.len() * 8 > MAX_BACKTRACK_BYTES {
                        return Err(SearchError);
                    }
                    seen.insert(&key);
                    t[0] = *y as u64;
                    stack.extend_from_slice(&t);
                    t[0] = *x as u64;
                }
                Inst::Save(slot) => {
                    let c = caps_at + 2 * (slot / 2 - 1);
                    if slot % 2 == 0 {
                        t[c] = pos as u64;
                        t[c + 1] = UNSET;
                    } else if t[c] == UNSET || (t[c] as usize) < pos {
                        t[c + 1] = pos as u64;
                        t.copy_within(caps_at..prev_at, prev_at);
                    } else if opt_closes.binary_search(&pc).is_ok()
                        && t[prev_at + 2 * (slot / 2 - 1)] != UNSET
                    {
                        t.copy_within(prev_at..width, caps_at);
                    } else {
                        t[c + 1] = pos as u64;
                    }
                    t[0] += 1;
                }
                Inst::Mark(k) => {
                    t[marks_at + k / 64] &= !(1 << (k % 64));
                    t[0] += 1;
                }
                Inst::Unmark(k) => {
                    t[marks_at + k / 64] |= 1 << (k % 64);
                    t[0] += 1;
                }
                Inst::Check(k, exit) => {
                    if t[marks_at + k / 64] & (1 << (k % 64)) == 0 {
                        // 空の反復: 繰り返しを抜ける
                        t[0] = *exit as u64;
                    } else {
                        t[0] += 1;
                    }
                }
                Inst::Look(l) => {
                    if !re.look(*l, hay, pos) {
                        break;
                    }
                    t[2] = 1;
                    t[0] += 1;
                }
                Inst::Backref(g) => {
                    let c = caps_at + 2 * (g - 1);
                    let (a, b) = (t[c], t[c + 1]);
                    if a == UNSET || b == UNSET {
                        break;
                    }
                    let (a, b) = (a as usize, b as usize);
                    if b < a || !re.backref_matches(hay, a, b, pos) {
                        break;
                    }
                    let len = b - a;
                    if len > 0 {
                        t[2] = 0;
                        t[marks_at..caps_at].fill(u64::MAX);
                    }
                    t[1] += len as u64;
                    t[0] += 1;
                }
                inst => match step(re, sets, inst, hay, pos) {
                    Some(n) => {
                        t[2] = 0;
                        t[marks_at..caps_at].fill(u64::MAX);
                        t[1] += n as u64;
                        t[0] += 1;
                    }
                    None => break,
                },
            }
        }
    }
    Ok(None)
}

/// 消費する命令 `inst` が位置 `pos` で一致したときの長さ (`Inst::Set` は命令列の集合 `sets` で
/// 判定する)。
fn step(re: &Regex, sets: &[ByteSet], inst: &Inst, hay: &[u8], pos: usize) -> Option<usize> {
    match inst {
        Inst::Set(i) => hay
            .get(pos)
            .is_some_and(|&b| sets[*i as usize].contains(b))
            .then_some(1),
        _ => re.step(inst, hay, pos),
    }
}
