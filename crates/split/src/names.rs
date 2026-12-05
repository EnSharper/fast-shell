//! 出力ファイル名の生成 (GNU の `next_file_name`)。

/// 出力ファイル名を順に作る。
pub struct NameGen {
    outbase: Vec<u8>,
    additional_suffix: Vec<u8>,
    alphabet: &'static [u8],
    suffix_length: usize,
    /// 接尾辞が足りなくなったら長さを伸ばすか。
    suffix_auto: bool,
    numeric_start: Option<Vec<u8>>,
    /// 現在のファイル名 (未生成なら空)。
    name: Vec<u8>,
    /// 接尾辞の各文字の `alphabet` での位置。
    sufindex: Vec<usize>,
    started: bool,
}

/// ファイル名の生成の失敗。
#[derive(Debug, PartialEq, Eq)]
pub enum NameError {
    /// `output file suffixes exhausted`。
    Exhausted,
    /// ファイル名を確保できない (`memory exhausted`)。
    NoMemory,
}

impl NameGen {
    pub fn new(
        outbase: Vec<u8>,
        additional_suffix: Option<Vec<u8>>,
        alphabet: &'static [u8],
        suffix_length: u64,
        suffix_auto: bool,
        numeric_start: Option<Vec<u8>>,
    ) -> Self {
        NameGen {
            outbase,
            additional_suffix: additional_suffix.unwrap_or_default(),
            alphabet,
            // usize に収まらない長さは確保に失敗させる
            suffix_length: usize::try_from(suffix_length).unwrap_or(usize::MAX),
            suffix_auto,
            numeric_start,
            name: Vec::new(),
            sufindex: Vec::new(),
            started: false,
        }
    }

    /// 現在のファイル名。
    pub fn current(&self) -> &[u8] {
        &self.name
    }

    /// 次のファイル名を作る。新しい長さの名前を作った場合は `Ok(true)` を返す
    /// (GNU が名前の長さを `pathconf` で確認する時点)。
    pub fn next_name(&mut self) -> Result<bool, NameError> {
        if !self.started {
            self.started = true;
            self.init_name(false)?;
            return Ok(true);
        }
        let mid = self.outbase.len();
        let mut i = self.suffix_length;
        while i != 0 {
            i -= 1;
            self.sufindex[i] += 1;
            if self.suffix_auto && i == 0 && self.sufindex[0] + 1 >= self.alphabet.len() {
                // 先頭の文字が最後の文字になったら、それを前置に含めて接尾辞を 1 文字伸ばす
                self.init_name(true)?;
                return Ok(true);
            }
            if let Some(&c) = self.alphabet.get(self.sufindex[i]) {
                self.name[mid + i] = c;
                return Ok(false);
            }
            self.sufindex[i] = 0;
            self.name[mid + i] = self.alphabet[0];
        }
        Err(NameError::Exhausted)
    }

    /// 最初の名前 (`widen` なら 1 文字長い名前) を作る。
    fn init_name(&mut self, widen: bool) -> Result<(), NameError> {
        if widen {
            let c = self.alphabet[self.sufindex[0]];
            self.outbase.push(c);
            self.suffix_length += 1;
        }
        let total = self
            .outbase
            .len()
            .checked_add(self.suffix_length)
            .and_then(|n| n.checked_add(self.additional_suffix.len()))
            .filter(|&n| n < isize::MAX as usize)
            .ok_or(NameError::NoMemory)?;
        let mut name = Vec::new();
        name.try_reserve_exact(total)
            .map_err(|_| NameError::NoMemory)?;
        let mut sufindex = Vec::new();
        sufindex
            .try_reserve_exact(self.suffix_length)
            .map_err(|_| NameError::NoMemory)?;
        name.extend_from_slice(&self.outbase);
        name.resize(self.outbase.len() + self.suffix_length, self.alphabet[0]);
        name.extend_from_slice(&self.additional_suffix);
        sufindex.resize(self.suffix_length, 0);

        if let Some(start) = &self.numeric_start {
            debug_assert!(!widen);
            let mid = self.outbase.len() + self.suffix_length - start.len();
            name[mid..mid + start.len()].copy_from_slice(start);
            let base = self.suffix_length - start.len();
            for (j, &c) in start.iter().enumerate() {
                sufindex[base + j] = self
                    .alphabet
                    .iter()
                    .position(|&a| a == c)
                    .unwrap_or_default();
            }
        }
        self.name = name;
        self.sufindex = sufindex;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::{ALPHA, DIGITS, HEX};

    fn names(gen: &mut NameGen, n: usize) -> Vec<String> {
        (0..n)
            .map(|_| {
                gen.next_name().unwrap();
                String::from_utf8(gen.current().to_vec()).unwrap()
            })
            .collect()
    }

    #[test]
    fn alphabetic_with_widening() {
        let mut g = NameGen::new(b"x".to_vec(), None, ALPHA, 2, true, None);
        let all = names(&mut g, 700);
        assert_eq!(all[0], "xaa");
        assert_eq!(all[1], "xab");
        assert_eq!(all[649], "xyz");
        assert_eq!(all[650], "xzaaa");
        assert_eq!(all[699], "xzabx");
    }

    #[test]
    fn numeric_with_widening() {
        let mut g = NameGen::new(b"x".to_vec(), Some(b".txt".to_vec()), DIGITS, 2, true, None);
        let all = names(&mut g, 92);
        assert_eq!(all[0], "x00.txt");
        assert_eq!(all[89], "x89.txt");
        assert_eq!(all[90], "x9000.txt");
        assert_eq!(all[91], "x9001.txt");
    }

    #[test]
    fn start_value_and_exhaustion() {
        let mut g = NameGen::new(b"x".to_vec(), None, HEX, 2, false, Some(b"fe".to_vec()));
        assert_eq!(names(&mut g, 2), ["xfe", "xff"]);
        assert_eq!(g.next_name(), Err(NameError::Exhausted));

        let mut g = NameGen::new(b"p".to_vec(), None, ALPHA, 1, false, None);
        assert_eq!(names(&mut g, 26).last().unwrap(), "pz");
        assert_eq!(g.next_name(), Err(NameError::Exhausted));
    }
}
