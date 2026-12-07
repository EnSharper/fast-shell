//! 乱数源 (gnulib の `randint`・`randread`・`rand-isaac`)。
//!
//! - `--random-source=FILE` のときは FILE のバイトを先頭から順に使う。上書きの模様の選択
//!   (`randint_choose`) と乱数での上書き (`randread`) が FILE を読む順序と量は GNU と同じなので、
//!   同じ FILE からは GNU と同じ模様の順序・同じ書き込み内容になる。
//! - 指定が無ければ、GNU と同じく OS の乱数 (2048 バイト) を種にした ISAAC64 を使う。

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read};

use fsh_common::io_error_message;
use fsh_common::quote::locale_quote_bytes;

/// 乱数源のエラー (GNU は表示して終了コード 1 で終える)。
#[derive(Debug)]
pub struct RandError(pub String);

/// ISAAC の状態の語数 (`ISAAC_WORDS`)。
const ISAAC_WORDS: usize = 256;
/// ISAAC が 1 回に作るバイト数 (`ISAAC_BYTES`)。
const ISAAC_BYTES: usize = ISAAC_WORDS * 8;

/// 64 ビットの ISAAC (gnulib の `rand-isaac.c`)。
struct Isaac {
    m: [u64; ISAAC_WORDS],
    a: u64,
    b: u64,
    c: u64,
}

/// ISAAC64 の初期化の撹拌 (gnulib の `mix`)。
#[inline(always)]
fn mix(v: &mut [u64; 8]) {
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *v;
    a = a.wrapping_sub(e);
    f ^= h >> 9;
    h = h.wrapping_add(a);
    b = b.wrapping_sub(f);
    g ^= a << 9;
    a = a.wrapping_add(b);
    c = c.wrapping_sub(g);
    h ^= b >> 23;
    b = b.wrapping_add(c);
    d = d.wrapping_sub(h);
    a ^= c << 15;
    c = c.wrapping_add(d);
    e = e.wrapping_sub(a);
    b ^= d >> 14;
    d = d.wrapping_add(e);
    f = f.wrapping_sub(b);
    c ^= e << 20;
    e = e.wrapping_add(f);
    g = g.wrapping_sub(c);
    d ^= f >> 17;
    f = f.wrapping_add(g);
    h = h.wrapping_sub(d);
    e ^= g << 14;
    g = g.wrapping_add(h);
    *v = [a, b, c, d, e, f, g, h];
}

impl Isaac {
    /// `m` を種として初期化する (gnulib の `isaac_seed`)。
    fn seeded(m: [u64; ISAAC_WORDS]) -> Self {
        let mut s = Isaac {
            m,
            a: 0,
            b: 0,
            c: 0,
        };
        let mut v: [u64; 8] = [
            0x647c_4677_a288_4b7c,
            0xb9f8_b322_c73a_c862,
            0x8c0e_a505_3d47_12a0,
            0xb29b_2e82_4a59_5524,
            0x82f0_53db_8355_e0ce,
            0x48fe_4a0f_a5a0_9315,
            0xae98_5bf2_cbfc_89ed,
            0x98f5_704f_6c44_c0ab,
        ];
        for _ in 0..2 {
            for i in (0..ISAAC_WORDS).step_by(8) {
                for (x, &m) in v.iter_mut().zip(&s.m[i..i + 8]) {
                    *x = x.wrapping_add(m);
                }
                mix(&mut v);
                s.m[i..i + 8].copy_from_slice(&v);
            }
        }
        s
    }

    /// 次の 256 語を `r` に作る (gnulib の `isaac_refill`)。
    fn refill(&mut self, r: &mut [u64; ISAAC_WORDS]) {
        let mut a = self.a;
        self.c = self.c.wrapping_add(1);
        let mut b = self.b.wrapping_add(self.c);
        let m = &mut self.m;
        for i in 0..ISAAC_WORDS {
            let mixed = match i % 4 {
                0 => !(a ^ (a << 21)),
                1 => a ^ (a >> 5),
                2 => a ^ (a << 12),
                _ => a ^ (a >> 33),
            };
            a = mixed.wrapping_add(m[(i + ISAAC_WORDS / 2) % ISAAC_WORDS]);
            let x = m[i];
            let y = m[(x >> 3) as usize % ISAAC_WORDS]
                .wrapping_add(a)
                .wrapping_add(b);
            m[i] = y;
            b = m[(y >> 11) as usize % ISAAC_WORDS].wrapping_add(x);
            r[i] = b;
        }
        self.a = a;
        self.b = b;
    }
}

/// 種を入れた ISAAC と、使い残した出力 (gnulib の `struct isaac`)。
struct IsaacSource {
    state: Isaac,
    /// 出力の末尾の `buffered` バイトがまだ使われていない。
    data: [u8; ISAAC_BYTES],
    buffered: usize,
}

impl IsaacSource {
    /// gnulib の `readisaac`: `out` を乱数で埋める。
    fn read(&mut self, out: &mut [u8]) {
        let mut words = [0u64; ISAAC_WORDS];
        let take = self.buffered.min(out.len());
        let start = ISAAC_BYTES - self.buffered;
        out[..take].copy_from_slice(&self.data[start..start + take]);
        self.buffered -= take;
        let mut rest = &mut out[take..];
        while rest.len() >= ISAAC_BYTES {
            let (chunk, tail) = rest.split_at_mut(ISAAC_BYTES);
            self.state.refill(&mut words);
            for (dst, w) in chunk.chunks_exact_mut(8).zip(words) {
                dst.copy_from_slice(&w.to_ne_bytes());
            }
            rest = tail;
        }
        if !rest.is_empty() {
            self.state.refill(&mut words);
            for (dst, w) in self.data.chunks_exact_mut(8).zip(words) {
                dst.copy_from_slice(&w.to_ne_bytes());
            }
            rest.copy_from_slice(&self.data[..rest.len()]);
            // 未使用の部分は出力の末尾にある
            self.buffered = ISAAC_BYTES - rest.len();
        }
    }
}

/// `--random-source=FILE` の読み込み (gnulib の `randread` の `readsource`)。
struct FileSource {
    /// Windows で開けなかったディレクトリは `None` (読むと `EISDIR` 相当)。
    file: Option<File>,
    name: OsString,
    utf8: bool,
    buf: Box<[u8]>,
    pos: usize,
    len: usize,
}

/// FILE の読み込みの単位 (GNU の `RANDREAD_BUFFER_SIZE`)。
const FILE_BUF_SIZE: usize = 2 * ISAAC_BYTES;

impl FileSource {
    fn error(&self, err: Option<&io::Error>) -> RandError {
        let name = locale_quote_bytes(&fsh_common::osstr::to_bytes(&self.name), self.utf8);
        RandError(match err {
            None => format!("{name}: end of file"),
            Some(e) => format!("{name}: read error: {}", io_error_message(e)),
        })
    }

    /// `out` を FILE の続きのバイトで埋める。足りなければ GNU と同じ文言のエラー。
    fn read(&mut self, out: &mut [u8]) -> Result<(), RandError> {
        let take = (self.len - self.pos).min(out.len());
        out[..take].copy_from_slice(&self.buf[self.pos..self.pos + take]);
        self.pos += take;
        let mut rest = &mut out[take..];
        while !rest.is_empty() {
            let Some(file) = self.file.as_mut() else {
                return Err(self.error(Some(&fsh_common::is_a_directory())));
            };
            // 大きな要求はバッファを通さずに直接読む
            let direct = rest.len() >= self.buf.len();
            let r = if direct {
                file.read(rest)
            } else {
                file.read(&mut self.buf)
            };
            match r {
                Ok(0) => return Err(self.error(None)),
                Ok(n) if direct => rest = &mut rest[n..],
                Ok(n) => {
                    let take = n.min(rest.len());
                    rest[..take].copy_from_slice(&self.buf[..take]);
                    self.pos = take;
                    self.len = n;
                    rest = &mut rest[take..];
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(self.error(Some(&e))),
            }
        }
        Ok(())
    }
}

enum Source {
    File(FileSource),
    Isaac(Box<IsaacSource>),
}

/// 乱数源 (gnulib の `randint_source` と、その下の `randread_source`)。
pub struct Rng {
    source: Source,
    /// まだ使っていない乱数 (`0..=randmax` に一様に分布する)。
    randnum: u64,
    randmax: u64,
}

impl Rng {
    /// `--random-source` の FILE を開く (gnulib の `randread_new`)。
    ///
    /// # Errors
    ///
    /// 開けなかった場合。
    pub fn from_file(name: OsString, utf8: bool) -> io::Result<Self> {
        let file = match File::open(&name) {
            Ok(f) => Some(f),
            // Windows ではディレクトリを開けないが、GNU (Unix) は開けて、読むときに失敗する
            Err(_) if cfg!(windows) && std::fs::metadata(&name).is_ok_and(|m| m.is_dir()) => None,
            Err(e) => return Err(e),
        };
        Ok(Rng::new(Source::File(FileSource {
            file,
            name,
            utf8,
            buf: vec![0; FILE_BUF_SIZE].into_boxed_slice(),
            pos: 0,
            len: 0,
        })))
    }

    /// OS の乱数を種にした ISAAC64 を作る。
    ///
    /// # Errors
    ///
    /// OS の乱数を得られなかった場合。
    pub fn from_os() -> io::Result<Self> {
        let mut seed = [0u8; ISAAC_BYTES];
        crate::sys::os_random(&mut seed)?;
        let mut m = [0u64; ISAAC_WORDS];
        for (w, chunk) in m.iter_mut().zip(seed.chunks_exact(8)) {
            let mut b = [0u8; 8];
            b.copy_from_slice(chunk);
            *w = u64::from_ne_bytes(b);
        }
        Ok(Rng::new(Source::Isaac(Box::new(IsaacSource {
            state: Isaac::seeded(m),
            data: [0; ISAAC_BYTES],
            buffered: 0,
        }))))
    }

    fn new(source: Source) -> Self {
        Rng {
            source,
            randnum: 0,
            randmax: 0,
        }
    }

    /// `--random-source` の FILE から読むか。
    pub fn is_file(&self) -> bool {
        matches!(self.source, Source::File(_))
    }

    /// `out` を乱数で埋める (gnulib の `randread`)。
    pub fn fill(&mut self, out: &mut [u8]) -> Result<(), RandError> {
        match &mut self.source {
            Source::File(f) => f.read(out),
            Source::Isaac(s) => {
                s.read(out);
                Ok(())
            }
        }
    }

    /// `0..choices` の一様な整数を返す (gnulib の `randint_choose`)。`choices` は 1 以上。
    pub fn choose(&mut self, choices: u64) -> Result<u64, RandError> {
        self.genmax(choices - 1)
    }

    /// gnulib の `randint_genmax`: `0..=genmax` の一様な整数を返す。
    fn genmax(&mut self, genmax: u64) -> Result<u64, RandError> {
        let mut randnum = self.randnum;
        let mut randmax = self.randmax;
        let choices = genmax.wrapping_add(1);
        loop {
            if randmax < genmax {
                // 必要なバイト数を求めてまとめて読む
                let mut i = 0;
                let mut rmax = randmax;
                loop {
                    rmax = (rmax << 8) + 0xff;
                    i += 1;
                    if rmax >= genmax {
                        break;
                    }
                }
                let mut buf = [0u8; 8];
                self.fill(&mut buf[..i])?;
                for &b in &buf[..i] {
                    randnum = (randnum << 8) + u64::from(b);
                    randmax = (randmax << 8) + 0xff;
                }
            }
            if randmax == genmax {
                self.randnum = 0;
                self.randmax = 0;
                return Ok(randnum);
            }
            let excess_choices = randmax - genmax;
            let unusable_choices = excess_choices % choices;
            let last_usable_choice = randmax - unusable_choices;
            let reduced_randnum = randnum % choices;
            if randnum <= last_usable_choice {
                self.randnum = randnum / choices;
                self.randmax = excess_choices / choices;
                return Ok(reduced_randnum);
            }
            // 使えなかった範囲に落ちたという情報を残してやり直す
            randnum = reduced_randnum;
            randmax = unusable_choices - 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file_rng(bytes: &[u8], name: &str) -> Rng {
        let path = std::env::temp_dir().join(format!("shred-rng-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        let r = Rng::from_file(path.clone().into_os_string(), false).unwrap();
        let _ = std::fs::remove_file(&path);
        r
    }

    #[test]
    fn genmax_matches_gnu_algorithm() {
        let mut r = file_rng(&[7, 200], "a");
        assert_eq!(r.choose(256).unwrap(), 7);
        assert_eq!(r.choose(256).unwrap(), 200);
        assert!(r.choose(256).is_err());

        // 3 通り: 255 = 3 * 85 なので 0..=254 は使え、余りの情報を持ち越す
        let mut r = file_rng(&[10], "b");
        assert_eq!(r.choose(3).unwrap(), 1);
        assert_eq!(r.choose(3).unwrap(), 0);
        assert_eq!(r.choose(1).unwrap(), 0);

        // 棄却して次のバイトを足す
        let mut r = file_rng(&[250, 1], "c");
        assert_eq!(r.choose(100).unwrap(), 12801 % 100);
    }

    #[test]
    fn fill_reads_in_order() {
        let data: Vec<u8> = (0..10000u32).map(|i| (i * 7) as u8).collect();
        let mut r = file_rng(&data, "d");
        let mut a = vec![0u8; 3];
        r.fill(&mut a).unwrap();
        let mut b = vec![0u8; 9000];
        r.fill(&mut b).unwrap();
        let mut c = vec![0u8; 997];
        r.fill(&mut c).unwrap();
        assert_eq!([a, b, c].concat(), data);
        let e = r.fill(&mut [0u8; 1]).unwrap_err();
        assert!(e.0.ends_with(": end of file"), "{}", e.0);
    }

    /// gnulib の rand-isaac.c (64 ビット) で種 `m[i] = i` から作った最初の出力。
    #[test]
    fn isaac_matches_gnulib() {
        let mut m = [0u64; ISAAC_WORDS];
        for (i, w) in m.iter_mut().enumerate() {
            *w = i as u64;
        }
        let mut s = Isaac::seeded(m);
        let mut r = [0u64; ISAAC_WORDS];
        s.refill(&mut r);
        s.refill(&mut r);
        assert_eq!(r[0], ISAAC_EXPECTED[0]);
        assert_eq!(r[255], ISAAC_EXPECTED[1]);
    }

    const ISAAC_EXPECTED: [u64; 2] = [0xe838_cb60_6996_5816, 0x4e94_8e95_5618_6d09];

    #[test]
    fn isaac_source_reads_consistently() {
        let mut m = [0u64; ISAAC_WORDS];
        m[0] = 1;
        let mk = || IsaacSource {
            state: Isaac::seeded(m),
            data: [0; ISAAC_BYTES],
            buffered: 0,
        };
        let mut whole = vec![0u8; 3 * ISAAC_BYTES];
        mk().read(&mut whole);
        let mut s = mk();
        let mut parts = Vec::new();
        for n in [5, 2048, 1, 3000, 1090] {
            let mut p = vec![0u8; n];
            s.read(&mut p);
            parts.extend(p);
        }
        // 端数で再充填した残りも続けて使うので、分けて読んでも 1 つの列になる
        assert_eq!(parts, whole);
    }
}
