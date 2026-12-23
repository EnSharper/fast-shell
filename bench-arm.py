# 使い捨て: 更新前 (old)・更新後 (new)・更新前の複製 (old2)・GNU を交互に計測する
import json, os, shutil, statistics as st, subprocess, sys
rounds = int(sys.argv[1])
def run(cases, runs, warm, rounds):
    res = {}
    for r in range(rounds):
        for name, file in cases:
            vs = ["old", "new", "old2"]
            tool = name.split()[0]
            gnu = shutil.which("g" + tool) if sys.platform == "darwin" else "/usr/bin/" + tool
            if gnu: vs.append("gnu")
            order = vs[r % len(vs):] + vs[:r % len(vs)]
            cmds = [" ".join([gnu if v == "gnu" else f"bin/{v}/{tool}"] + name.split()[1:] + [file]) for v in order]
            subprocess.run(["hyperfine", "-N", "-w", str(warm), "-r", str(runs), "--export-json", "t.json"] + cmds, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            for v, x in zip(order, json.load(open("t.json"))["results"]):
                t = x["times"] if "times" in x else [m["time_wall_clock"]["value"] for m in x["measurements"]]
                res.setdefault(name + " " + file, {}).setdefault(v, []).append(t)
    for k, d in res.items():
        f = {v: [t * 1e3 for r in d[v] for t in r] for v in d}
        m = {v: st.median(f[v]) for v in d}
        print(f"\n{k}  (n={len(f['old'])})")
        for v in d:
            print(f"  {v:5} median {m[v]:9.3f} ms  min {min(f[v]):9.3f}  max {max(f[v]):9.3f}  sd {st.pstdev(f[v]):7.3f}  time/old {m[v]/m['old']:.3f}")
        print("  new/old per round:", " ".join(f"{st.median(a)/st.median(b):.3f}" for a, b in zip(d["new"], d["old"])))
        print("  old2/old per round:", " ".join(f"{st.median(a)/st.median(b):.3f}" for a, b in zip(d["old2"], d["old"])), flush=True)
B = [(c, "big.bin") for c in ("sha1sum", "sha224sum", "sha256sum", "sha384sum", "sha512sum", "b2sum", "md5sum", "cksum -a sm3")]
run(B, 3, 1, rounds)
run([(c, "small.bin") for c in ("sha1sum", "sha256sum", "sha512sum", "b2sum")], 200, 10, rounds)
