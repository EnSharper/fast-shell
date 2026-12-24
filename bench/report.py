#!/usr/bin/env python3
"""bench/run.sh の結果 (hyperfine の JSON) から Markdown の表を作る。

使い方: python3 report.py RESULTS_DIR > table.md

カテゴリごとの表 (ケース・GNU の平均 ± 標準偏差・fast-shell の平均 ± 標準偏差・速度比) と、
速度比の中央値・GNU より遅いケース (起動時間のケースを除く) の一覧を出力する。速度比は GNU の平均 / fast-shell の平均。
"""

import glob
import json
import os
import statistics
import sys

CATEGORIES = [
    ("text", "テキスト処理"),
    ("file", "ファイル操作"),
    ("hash", "ハッシュ・符号化"),
    ("info", "情報表示"),
    ("misc", "その他"),
]

CHECK_NOTE = {
    "ok": "",
    "ok-stderr": "",
    "nocheck": " ※1",
    "known-diff": " ※2",
}


def fmt_time(mean, sd):
    if mean >= 1.0:
        return "%.2f s ± %.2f" % (mean, sd)
    ms, sdm = mean * 1000, sd * 1000
    if ms >= 100:
        return "%.0f ms ± %.0f" % (ms, sdm)
    if ms >= 10:
        return "%.1f ms ± %.1f" % (ms, sdm)
    return "%.2f ms ± %.2f" % (ms, sdm)


def load(results):
    checks = {}
    path = os.path.join(results, "check.tsv")
    if os.path.exists(path):
        for line in open(path, encoding="utf-8"):
            k, _, v = line.rstrip("\n").partition("\t")
            checks[k] = v
    rows = []
    for meta_path in sorted(glob.glob(os.path.join(results, "*.meta"))):
        cid = os.path.basename(meta_path)[:-5]
        meta = dict(line.rstrip("\n").split("\t", 1)
                    for line in open(meta_path, encoding="utf-8"))
        jpath = os.path.join(results, cid + ".json")
        if not os.path.exists(jpath):
            continue
        try:
            data = json.load(open(jpath, encoding="utf-8"))
        except ValueError:
            continue  # 計測中・中断したケース
        res = {r["name"]: r["summary"]["time_wall_clock"] for r in data["results"]}
        g, f = res["GNU"], res["fast-shell"]
        rows.append({
            "id": cid, "cmd": meta["cmd"], "cat": meta["cat"], "line": meta["line"],
            "opts": meta.get("opts", "").split(), "env": meta.get("env", ""),
            "gnu": g, "fsh": f, "ratio": g["mean"] / f["mean"],
            "check": checks.get(cid, "?"), "note": meta.get("note", ""),
        })
    return rows


def case_text(r):
    text = "`%s`" % r["line"].replace("|", "\\|")
    notes = []
    if r["note"]:
        notes.append(r["note"])
    if "LC_ALL=C.UTF-8" in r["env"]:
        notes.append("C.UTF-8")
    for o in r["opts"]:
        if o.startswith("in="):
            notes.append("入力 `%s`" % o[3:])
        elif o.startswith("env="):
            notes.append("`%s`" % o[4:])
    if "tmpfs" in r["opts"]:
        notes.append("tmpfs")
    if "N" in r["opts"]:
        notes.append("-N")
    if notes:
        text += " (" + "、".join(notes) + ")"
    return text + CHECK_NOTE.get(r["check"], " ※?")


def main():
    rows = load(sys.argv[1])
    out = []
    for key, title in CATEGORIES:
        sub = [r for r in rows if r["cat"] == key]
        if not sub:
            continue
        sub.sort(key=lambda r: (r["cmd"], r["id"]))
        out.append("### %s\n" % title)
        out.append("| コマンド | ケース | GNU | fast-shell | 速度比 |")
        out.append("|---|---|---:|---:|---:|")
        for r in sub:
            out.append("| %s | %s | %s | %s | %.2f |" % (
                r["cmd"], case_text(r),
                fmt_time(r["gnu"]["mean"], r["gnu"]["stddev"]),
                fmt_time(r["fsh"]["mean"], r["fsh"]["stddev"]), r["ratio"]))
        out.append("")

    ratios = [r["ratio"] for r in rows]
    out.append("### 集計\n")
    out.append("| 対象 | ケースの数 | 速度比の中央値 | 最小 | 最大 |")
    out.append("|---|---:|---:|---:|---:|")

    def agg(name, rs):
        if rs:
            out.append("| %s | %d | %.2f | %.2f | %.2f |" % (
                name, len(rs), statistics.median(rs), min(rs), max(rs)))

    agg("全体", ratios)
    for key, title in CATEGORIES:
        agg(title, [r["ratio"] for r in rows if r["cat"] == key])
    agg("起動時間のケース (-N)", [r["ratio"] for r in rows if "N" in r["opts"]])
    agg("それ以外", [r["ratio"] for r in rows if "N" not in r["opts"]])
    out.append("")
    out.append("コマンドの数: %d、ケースの数: %d" % (len({r["cmd"] for r in rows}), len(rows)))
    out.append("")
    slow_n = [r for r in rows if r["ratio"] < 1.0 and "N" in r["opts"]]
    diffs = [(r["fsh"]["mean"] - r["gnu"]["mean"]) * 1000 for r in rows if "N" in r["opts"]]
    if diffs:
        out.append("起動時間のケース (-N) は %d 件のうち %d 件が GNU より遅い。差 (fast-shell − GNU) の"
                   "中央値は %+.2f ms (最小 %+.2f ms、最大 %+.2f ms)。" % (
                       len(diffs), len(slow_n), statistics.median(diffs), min(diffs), max(diffs)))
        out.append("")
    out.append("### GNU より遅いケース (速度比 < 1。起動時間のケースを除く)\n")
    out.append("丸める前の速度比で判定した (表示が 1.00 でも 1 未満のものを含む)。\n")
    out.append("| コマンド | ケース | GNU | fast-shell | 速度比 |")
    out.append("|---|---|---:|---:|---:|")
    for r in sorted((r for r in rows if r["ratio"] < 1.0 and "N" not in r["opts"]),
                    key=lambda r: r["ratio"]):
        out.append("| %s | %s | %s | %s | %.2f |" % (
            r["cmd"], case_text(r), fmt_time(r["gnu"]["mean"], r["gnu"]["stddev"]),
            fmt_time(r["fsh"]["mean"], r["fsh"]["stddev"]), r["ratio"]))
    print("\n".join(out))


if __name__ == "__main__":
    main()
