"""Measures reading and searching on made-up Hebrew documents.

python tests/perf.py target/release/itur [number of documents] [words in each]
"""
import itertools, json, os, pathlib, random, subprocess, sys, tempfile, time

exe = os.path.abspath(sys.argv[1])
number = int(sys.argv[2]) if len(sys.argv) > 2 else 10000
length = int(sys.argv[3]) if len(sys.argv) > 3 else 800
rnd = random.Random(5)
letters = "אבגדהוזחטיכלמנסעפצקרשת"
# Words are as common as in a real text: a few very common, and many rare.
words = list({"".join(rnd.choices(letters, k=rnd.choice([2, 3, 3, 4, 4, 5, 6]))) for _ in range(120000)})
words.sort()
rnd.shuffle(words)
weights = list(itertools.accumulate(1 / (i + 3) for i in range(len(words))))

with tempfile.TemporaryDirectory() as d:
    docs = pathlib.Path(d, "docs")
    for i in range(number):
        if i % 500 == 0:
            sub = docs / str(i // 500)
            sub.mkdir(parents=True)
        text = " ".join(rnd.choices(words, cum_weights=weights, k=length))
        (sub / f"{i}.txt").write_text(text, encoding="utf-8")
    size = sum(f.stat().st_size for f in docs.rglob("*.txt"))
    p = subprocess.Popen([exe, "--ipc"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
                         encoding="utf-8", env={**os.environ, "ITUR_DATA": os.path.join(d, "data")})

    def ask(**m):
        p.stdin.write(json.dumps(m) + "\n")
        p.stdin.flush()
        r = json.loads(p.stdout.readline())
        assert not r.get("error"), r
        return r

    start = time.time()
    ask(op="add", path=str(docs))
    while ask(op="state")["busy"]:
        time.sleep(0.05)
    took = time.time() - start
    assert ask(op="state")["documents"] == number
    kept = sum(f.stat().st_size for f in pathlib.Path(d, "data").rglob("*") if f.is_file())
    print(f"{number} documents, {size / 1e6:.0f}MB: read in {took:.1f}s, index {kept / 1e6:.0f}MB")
    a, b, c, rare = words[0], words[20], words[300], words[5000]
    kinds = {
        "a very common word": dict(q=a),
        "a common word, prefixes and spelling": dict(q=c, prefix=True, spelling=True),
        "a rare word, prefixes": dict(q=rare, prefix=True),
        "forms, prefixes and spelling": dict(q=rare, prefix=True, spelling=True, forms=True),
        "forms, three words": dict(q=f"{a} {b} {c}", prefix=True, forms=True),
        "a mistake": dict(q=rare + "~", prefix=True),
        "three words": dict(q=f"{a} {b} {c}", prefix=True),
        "a phrase of common words": dict(q=f"{a} {b}", how="phrase"),
        "near": dict(q=f"{b} {c}", how="near", gap=5, prefix=True),
        "a star": dict(q=c[:2] + "*", prefix=True),
        "a star before": dict(q="*" + c[-2:]),
        "sorted by name": dict(q=a, sort="name"),
    }
    for name, q in kinds.items():
        times = []
        for i in range(8):
            t = time.time()
            # A new question each time, so that the last answer is not used.
            r = ask(op="search", **q, turn=i)
            times.append((time.time() - t) * 1000)
        times.sort()
        print(f"{name}: {r['total']} found, median {times[4]:.0f}ms, slowest {times[-1]:.0f}ms")
    p.stdin.close()
    p.wait()
