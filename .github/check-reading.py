"""Sanity checks on one line of `mtop --json` from a real machine."""
import json, sys

s = json.load(open(sys.argv[1]))
host, cpu, mem, procs = s["host"], s["cpu"], s["memory"], s["processes"]
print({k: v for k, v in s.items() if k not in ("processes", "connections")})
print(len(procs), "processes,", sum(p["limited"] for p in procs), "of other users")

cores = [c for cluster in host["clusters"] for c in cluster["cores"]]
assert host["chip"].startswith("Apple"), host
assert sorted(cores) == list(range(len(cpu["cores"]))), host["clusters"]
assert 0 <= cpu["usage"] <= 100
assert 0 < mem["used"] < mem["total"] == host["memory"]
assert mem["app"] + mem["wired"] + mem["compressed"] == mem["used"]
assert len(procs) > 50 and len({p["pid"] for p in procs}) == len(procs)
assert any(p["pid"] == 0 for p in procs) and any(p["pid"] == 1 for p in procs)
assert any(v["mount"] == "/" for v in s["volumes"])
assert any(n["name"] == "lo0" for n in s["network"])

busy, total = sum(p["cpu"] for p in procs), cpu["usage"] * len(cores)
print(f"processes add up to {busy:.0f}% of a core, the machine to {total:.0f}%")
me = [p for p in procs if p["name"] == "mtop"]
assert me and not me[0]["limited"] and me[0]["memory"] < 60 << 20, me
