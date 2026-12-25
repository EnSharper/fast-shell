#!/usr/bin/env python3
"""ベンチマーク用の入力データを作る (bench/gen-data.sh から呼ぶ)。

使い方: python3 gen.py DATA_DIR [STEP...]  (STEP を指定するとその分だけ作る)

乱数の種を固定しているので、同じ版の Python なら毎回同じデータになる。乱数の列は語彙と
ステップごとに分けているので、一部のステップだけ作っても、全体を作ったときと同じデータになる。
"""

import os
import random
import struct
import sys

MiB = 1 << 20

# 英語のおおよその文字の頻度 (tr -d aeiou などの結果が極端にならないように)
LETTERS = "etaoinshrdlcumwfgypbvkjxqz"
WEIGHTS = [12.7, 9.1, 8.2, 7.5, 7.0, 6.7, 6.3, 6.1, 6.0, 4.3, 4.0, 2.8, 2.8,
           2.4, 2.4, 2.2, 2.0, 2.0, 1.9, 1.5, 1.0, 0.8, 0.2, 0.2, 0.1, 0.1]


def make_words(rng, n):
    words = set()
    while len(words) < n:
        k = rng.choice((2, 3, 3, 4, 4, 5, 5, 6, 7, 8, 9, 10))
        words.add("".join(rng.choices(LETTERS, WEIGHTS, k=k)))
    return sorted(words)


def text_lines(rng, words, size, maxwords=15):
    """1 行 0〜maxwords 語の英単語風のテキストを size バイト前後作る。"""
    out = []
    total = 0
    while total < size:
        k = rng.randint(0, maxwords)
        ws = rng.choices(words, k=k)
        if ws and rng.random() < 0.2:
            ws[0] = ws[0].capitalize()
        if ws and rng.random() < 0.3:
            ws[-1] += rng.choice((".", ",", ";", "!", "?"))
        line = " ".join(ws) + "\n"
        out.append(line)
        total += len(line)
    return "".join(out)


def write(path, data, mode="w"):
    with open(path, mode) as f:
        f.write(data)


def repeat_to(path, block, copies):
    with open(path, "w") as f:
        for _ in range(copies):
            f.write(block)


def gen_text(d, rng, words):
    # text.txt: 32 MiB の塊を 8 回つなげた 256 MiB
    block = text_lines(rng, words, 32 * MiB)
    repeat_to(os.path.join(d, "text.txt"), block, 8)
    # text-64m.txt: 重いコマンド用 (2 回分)
    repeat_to(os.path.join(d, "text-64m.txt"), block, 2)
    # text-small.txt: 1 KiB 前後 (行の途中で切らない)
    small = block[: block.rfind("\n", 0, 1024) + 1]
    write(os.path.join(d, "text-small.txt"), small)
    # chap.txt: csplit 用。64 MiB に 10 万行ごとの見出し
    lines = (block * 2).splitlines(keepends=True)
    with open(os.path.join(d, "chap.txt"), "w") as f:
        for i, line in enumerate(lines):
            if i % 100000 == 0:
                f.write("== Chapter %d ==\n" % (i // 100000 + 1))
            f.write(line)
    # ptx.txt: 2 MiB (ptx は索引を作るので小さめ)
    write(os.path.join(d, "ptx.txt"), text_lines(rng, words, 2 * MiB, 12))


def gen_sort(d, rng):
    up = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"
    out = []
    total = 0
    while total < 100 * MiB:
        line = "%s %d,%s,%d,%s\n" % (
            "".join(rng.choices(up, k=6)), rng.randrange(1000000),
            "".join(rng.choices(up, k=5)), rng.randrange(100000),
            "".join(rng.choices(up, k=6)))
        out.append(line)
        total += len(line)
    write(os.path.join(d, "sort.txt"), "".join(out))
    nums = "".join("%d\n" % rng.randint(-10**9, 10**9) for _ in range(2000000))
    write(os.path.join(d, "num.txt"), nums)


def gen_uniq(d, rng, words):
    pool = sorted("w%05d %s %s" % (i, rng.choice(words), rng.choice(words))
                  for i in range(20000))
    out = []
    total = 0
    while total < 100 * MiB:
        line = rng.choice(pool) + "\n"
        n = rng.randint(1, 12)
        out.append(line * n)
        total += len(line) * n
    write(os.path.join(d, "sorted.txt"), "".join(out))


def gen_tsv(d, rng):
    al = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789"
    out = []
    total = 0
    while total < 20 * MiB:
        fields = ["".join(rng.choices(al, k=rng.randint(1, 12)))
                  for _ in range(rng.randint(6, 12))]
        line = "\t".join(fields) + "\n"
        out.append(line)
        total += len(line)
    repeat_to(os.path.join(d, "tsv.txt"), "".join(out), 8)


def gen_join(d):
    with open(os.path.join(d, "j1.txt"), "w") as f:
        f.write("".join("%08d alpha beta gamma\n" % i for i in range(1, 4000001)))
    with open(os.path.join(d, "j2.txt"), "w") as f:
        f.write("".join("%08d x%d y\n" % (i, i) for i in range(1, 4000001, 2)))
    with open(os.path.join(d, "c1.txt"), "w") as f:
        f.write("".join("key%09d some payload text\n" % i
                        for i in range(0, 6000000, 2)))
    with open(os.path.join(d, "c2.txt"), "w") as f:
        f.write("".join("key%09d some payload text\n" % i
                        for i in range(0, 6000000, 3)))


def gen_numbers(d, rng):
    write(os.path.join(d, "seq2m.txt"), "".join("%d\n" % i for i in range(1, 2000001)))
    write(os.path.join(d, "rand64.txt"),
          "".join("%d\n" % rng.getrandbits(64) for _ in range(20000)))
    out = []
    for _ in range(2000000):
        k = rng.randint(1, 15)
        out.append("%d\n" % rng.randrange(10 ** (k - 1), 10 ** k))
    write(os.path.join(d, "nums.txt"), "".join(out))
    # tsort: 要素 20 万・関係 100 万の DAG
    names = []
    seen = set()
    while len(names) < 200000:  # 名前が重なるとループができるので、重ならないようにする
        name = "n%010x" % rng.getrandbits(40)
        if name not in seen:
            seen.add(name)
            names.append(name)
    edges = []
    for _ in range(1000000):
        a = rng.randrange(len(names) - 1)
        b = rng.randrange(a + 1, len(names))
        edges.append("%s %s\n" % (names[a], names[b]))
    write(os.path.join(d, "dag.txt"), "".join(edges))
    # date -f: 10 万行 (4 種類の書式を 1/4 ずつ)
    out = []
    for i in range(100000):
        r = i % 4
        if r == 0:
            out.append("@%d\n" % rng.randrange(0, 2000000000))
        elif r == 1:
            out.append("2024-%02d-%02d %02d:%02d:%02d\n" % (
                rng.randint(1, 12), rng.randint(1, 28), rng.randrange(24),
                rng.randrange(60), rng.randrange(60)))
        elif r == 2:
            out.append("%d days ago\n" % rng.randint(1, 1000))
        else:
            out.append("2023-06-%02d 12:00 UTC +%d hours\n" % (
                rng.randint(1, 28), rng.randint(1, 100)))
    write(os.path.join(d, "dates.txt"), "".join(out))
    # dircolors: 200 万行の拡張子の指定
    write(os.path.join(d, "big_ext.txt"),
          "".join(".ext%d 01;%d\n" % (i, 30 + i % 8) for i in range(2000000)))


def gen_binary(d, rng):
    with open(os.path.join(d, "rand-512m.bin"), "wb") as f:
        for _ in range(32):
            f.write(rng.randbytes(16 * MiB))
    with open(os.path.join(d, "rand-512m.bin"), "rb") as f:
        head = f.read(256 * MiB)
    write(os.path.join(d, "rand-256m.bin"), head, "wb")
    write(os.path.join(d, "rand-64m.bin"), head[: 64 * MiB], "wb")
    write(os.path.join(d, "rand-16m.bin"), head[: 16 * MiB], "wb")


def gen_trees(d, rng):
    # tree: 100 ディレクトリ × 200 ファイル (1 割に 100 バイトの中身)
    for i in range(100):
        sub = os.path.join(d, "tree", "d%03d" % i)
        os.makedirs(sub, exist_ok=True)
        for j in range(200):
            with open(os.path.join(sub, "f%03d" % j), "wb") as f:
                if j % 10 == 0:
                    f.write(rng.randbytes(100))
    # lsdir: 30000 項目 (1 割がディレクトリ) の平らなディレクトリ
    base = os.path.join(d, "lsdir")
    os.makedirs(base, exist_ok=True)
    for i in range(30000):
        p = os.path.join(base, "e%05d" % i)
        if i % 10 == 0:
            os.makedirs(p, exist_ok=True)
        else:
            open(p, "wb").close()
    # lnsrc: 空のファイル 5000 個
    base = os.path.join(d, "lnsrc")
    os.makedirs(base, exist_ok=True)
    for i in range(5000):
        open(os.path.join(base, "f%04d" % i), "wb").close()
    # many: 2000 バイトのファイル 1000 個
    base = os.path.join(d, "many")
    os.makedirs(base, exist_ok=True)
    for i in range(1000):
        with open(os.path.join(base, "m%04d" % i), "wb") as f:
            f.write(rng.randbytes(2000))


def gen_utmp(d, rng):
    # glibc (x86-64) の struct utmp (384 バイト)
    fmt = "<h2xi32s4s32s256shhiii4i20s"
    assert struct.calcsize(fmt) == 384
    recs = [struct.pack(fmt, 2, 0, b"~", b"~~", b"reboot", b"6.0.0", 0, 0, 0,
                        1700000000, 0, 0, 0, 0, 0, b"")]
    for i in range(100000):
        user = ("user%03d" % rng.randrange(300)).encode()
        line = ("pts/%d" % (i % 500)).encode()
        typ = 7 if i % 3 else 8
        recs.append(struct.pack(fmt, typ, 1000 + i, line, b"ts%02d" % (i % 100),
                                user, b"host.example", 0, 0, 0,
                                1700000000 + i * 60, 0, 0, 0, 0, 0, b""))
    write(os.path.join(d, "wtmp.big"), b"".join(recs), "wb")


def gen_decimal(d, rng):
    # 小数 200 万個 (整数部 1〜9 桁、小数部 1〜6 桁、2 割が負)
    out = []
    for _ in range(2000000):
        ip = rng.randrange(10 ** rng.randint(1, 9))
        k = rng.randint(1, 6)
        sign = "-" if rng.random() < 0.2 else ""
        out.append("%s%d.%0*d\n" % (sign, ip, k, rng.randrange(10 ** k)))
    write(os.path.join(d, "dec.txt"), "".join(out))


def gen_short(d, rng):
    # blank.txt: 空行約 1678 万行 (16 Mi)。short.txt: 0〜6 文字の英小文字の行 1000 万行
    write(os.path.join(d, "blank.txt"), "\n" * (16 * MiB))
    pool = ["".join(rng.choices(LETTERS, k=rng.randint(0, 6))) for _ in range(200000)]
    block = "\n".join(rng.choices(pool, k=1000000)) + "\n"
    repeat_to(os.path.join(d, "short.txt"), block, 10)


def gen_log(d, rng, words):
    # log.txt: ログのような行 100 万行 (時刻・ホスト・サービス・レベル・3〜10 語)。時刻は順不同
    hosts = ["host%02d.example" % i for i in range(20)]
    services = ["web", "db", "cache", "auth", "queue", "cron"]
    levels = ["INFO"] * 8 + ["WARN", "ERROR"]
    out = []
    for _ in range(1000000):
        t = rng.randrange(86400000)
        out.append("2026-12-01T%02d:%02d:%02d.%03dZ %s %s[%d] %s %s\n" % (
            t // 3600000, t // 60000 % 60, t // 1000 % 60, t % 1000,
            rng.choice(hosts), rng.choice(services), rng.randrange(1000, 1100),
            rng.choice(levels), " ".join(rng.choices(words, k=rng.randint(3, 10)))))
    write(os.path.join(d, "log.txt"), "".join(out))


def gen_files16k(d, rng):
    # files16k: 16 KiB のファイル 4000 個 (計 62.5 MiB。ハッシュの並列の計算用)
    base = os.path.join(d, "files16k")
    os.makedirs(base, exist_ok=True)
    for i in range(4000):
        with open(os.path.join(base, "f%04d" % i), "wb") as f:
            f.write(rng.randbytes(16384))


def gen_version(d, rng):
    # ver.txt: 版の番号の付いた名前 40 万行 (sort -V 用)。verdir: 同じ形の名前の空のファイル 2 万個 (ls -v 用)
    pkgs = ["lib%s" % w for w in ("alpha", "crypt", "curl", "image", "json", "net", "x11", "zip")]
    exts = [".tar.gz", ".tar.xz", ".deb", ".rpm", ".zip", ""]

    def name():
        v = ".".join(str(rng.randrange(30)) for _ in range(rng.randint(2, 4)))
        suffix = rng.choice(("", "", "", "~rc%d" % rng.randint(1, 9), "-%d" % rng.randint(1, 40)))
        return "%s-%s%s%s" % (rng.choice(pkgs), v, suffix, rng.choice(exts))

    write(os.path.join(d, "ver.txt"), "".join(name() + "\n" for _ in range(400000)))
    base = os.path.join(d, "verdir")
    os.makedirs(base, exist_ok=True)
    names = set()
    while len(names) < 20000:
        names.add(name())
    for n in sorted(names):
        write(os.path.join(base, n), "")


def gen_merge(d, rng, words):
    # merge16・merge300: 並べ替え済みのファイル 16 個・300 個 (それぞれ計 100 万行。sort -m 用)
    lines = [" ".join(rng.choices(words, k=rng.randint(1, 12))) + "\n" for _ in range(1000000)]
    for n in (16, 300):
        base = os.path.join(d, "merge%d" % n)
        os.makedirs(base, exist_ok=True)
        for i in range(n):
            write(os.path.join(base, "m%03d" % i), "".join(sorted(lines[i::n])))


def gen_japanese(d, rng):
    # ja.txt: ひらがな・カタカナ・漢字・句読点の日本語風のテキスト 64 MiB (1 行 0〜60 文字、UTF-8)
    kana = [chr(c) for c in range(0x3042, 0x3094)] * 3 + [chr(c) for c in range(0x30A2, 0x30F4)]
    kanji = [chr(c) for c in rng.sample(range(0x4E00, 0x9FA0), 1000)]
    pool = kana + kanji[:400] + ["、", "。"] * 10
    out = []
    total = 0
    while total < 8 * MiB:
        line = "".join(rng.choices(pool, k=rng.randint(0, 60))) + "\n"
        out.append(line)
        total += len(line.encode())
    with open(os.path.join(d, "ja.txt"), "w", encoding="utf-8") as f:
        for _ in range(8):
            f.write("".join(out))


def gen_blanks(d, rng, words):
    # blanky.txt: 空行の多い入力 64 MiB (1〜4 語の行の後に、空行が 0〜60 行続く)
    out = []
    total = 0
    while total < 8 * MiB:
        s = " ".join(rng.choices(words, k=rng.randint(1, 4))) + "\n" * (1 + rng.randint(0, 60))
        out.append(s)
        total += len(s)
    repeat_to(os.path.join(d, "blanky.txt"), "".join(out), 8)


def gen_zeros(d, rng):
    # holes.bin: 1 MiB ごとに 4 分の 3 が 0、4 分の 1 が乱数の 512 MiB (穴の無いファイル。dd conv=sparse 用)
    data = rng.randbytes(MiB)
    with open(os.path.join(d, "holes.bin"), "wb") as f:
        for i in range(512):
            f.write(data if i % 4 == 0 else bytes(MiB))


SEED = 20261208


def main():
    d = sys.argv[1]
    os.makedirs(d, exist_ok=True)
    # 語彙とステップごとに乱数の列を分ける (一部のステップだけ作り直しても、全体を作ったときと同じになる)
    words = make_words(random.Random(SEED * 100), 1000)
    steps = [
        ("text", lambda rng: gen_text(d, rng, words)),
        ("sort", lambda rng: gen_sort(d, rng)),
        ("uniq", lambda rng: gen_uniq(d, rng, words)),
        ("tsv", lambda rng: gen_tsv(d, rng)),
        ("join", lambda rng: gen_join(d)),
        ("numbers", lambda rng: gen_numbers(d, rng)),
        ("binary", lambda rng: gen_binary(d, rng)),
        ("trees", lambda rng: gen_trees(d, rng)),
        ("utmp", lambda rng: gen_utmp(d, rng)),
        ("decimal", lambda rng: gen_decimal(d, rng)),
        ("short", lambda rng: gen_short(d, rng)),
        ("log", lambda rng: gen_log(d, rng, words)),
        ("files16k", lambda rng: gen_files16k(d, rng)),
        ("version", lambda rng: gen_version(d, rng)),
        ("merge", lambda rng: gen_merge(d, rng, words)),
        ("japanese", lambda rng: gen_japanese(d, rng)),
        ("blanks", lambda rng: gen_blanks(d, rng, words)),
        ("zeros", lambda rng: gen_zeros(d, rng)),
    ]
    only = sys.argv[2:]
    unknown = set(only) - {name for name, _ in steps}
    if unknown:
        sys.exit("gen.py: unknown step: " + " ".join(sorted(unknown)))
    for idx, (name, fn) in enumerate(steps, 1):
        if only and name not in only:
            continue
        print("gen:", name, flush=True)
        fn(random.Random(SEED * 100 + idx))


if __name__ == "__main__":
    main()
