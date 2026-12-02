import subprocess, time, threading, os, sys

OUT = os.path.dirname(os.path.abspath(__file__))
YO = "/home/hatch/workspace/shogi/foundation-bench-build/YaneuraOu/source/YaneuraOu-by-gcc"
KHO = "/home/hatch/workspace/shogi/kho/KomoringHeights-optimized-main/source/KomoringHeights-by-gcc"

def run(binary, sfen, options, label, mate_ms=30000):
    p = subprocess.Popen([binary], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, bufsize=1)
    lines = []
    def reader():
        for line in p.stdout: lines.append(line.rstrip())
    threading.Thread(target=reader, daemon=True).start()
    def send(s): p.stdin.write(s + "\n"); p.stdin.flush()
    send("usi")
    for o in options: send(o)
    send("isready")
    t0 = time.time()
    while time.time() - t0 < 15 and not any(l == "readyok" for l in lines): time.sleep(0.02)
    send(f"position sfen {sfen}")
    tg = time.time(); send(f"go mate {mate_ms}")
    res = None
    while time.time() - tg < mate_ms/1000 + 15:
        cms = [l for l in lines if l.startswith("checkmate")]
        if cms: res = cms[-1]; break
        time.sleep(0.02)
    wall = (time.time() - tg) * 1000
    with open(f"{OUT}/{label}.log", "w") as f:
        f.write("\n".join(lines) + "\n")
        f.write(f"# go->checkmate wall_ms={wall:.0f}\n")
    infos = [l for l in lines if l.startswith("info ") and "nodes" in l]
    print(f"{label}: wall={wall:.0f}ms :: {infos[-1][:110] if infos else 'no-info'} :: {res[:60] if res else None}", flush=True)
    try: send("quit"); p.wait(timeout=3)
    except Exception: p.kill()

BASE_YO = ["setoption name Threads value 1", "setoption name USI_Hash value 256"]
BASE_YO_1G = ["setoption name Threads value 1", "setoption name USI_Hash value 1024"]
BASE_KHO = ["setoption name Threads value 1", "setoption name USI_Hash value 256", "setoption name PostSearchLevel value None"]
Z147 = "9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1"
Z027 = "3n1kBn1/3+P1n3/4g1g1R/7s1/9/6+p2/9/9/9 b RBS2g2sn4l16p 1"
Z206 = "l3S1nb1/g3S4/2g3kSr/2+P1n3+P/1+pPn1L+p2/2n1+P+P3/2KGGs3/R2+p+p4/B2L5 b l9p 1"
OKA = "4k4/9/9/9/9/9/9/9/9 b B4G2S9P2rb2s4n4l9p 1"

run(KHO, Z147, BASE_KHO, "kho_opt__z147")
run(KHO, Z147, BASE_KHO + ["setoption name TsumePv value false"], "kho_opt__z147_tsumepv_off")
run(KHO, Z027, BASE_KHO, "kho_opt__z027")
run(KHO, OKA, BASE_KHO, "kho_opt__okamura-2004")
run(YO, "3sks3/9/4+P4/9/9/+B8/9/9/9 b S2rb4gs4n4l17p 1", BASE_YO, "yo_mate__toybox_01")
run(YO, "8k/9/9/9/9/9/9/9/9 b P 1", BASE_YO, "yo_mate__edge_bare_pawn_nomate")
run(YO, Z147, BASE_YO_1G, "yo_mate__z147_hash1024")
run(YO, OKA, BASE_YO_1G, "yo_mate__okamura-2004_hash1024")
for i in (1, 2, 3):
    run(YO, Z027, BASE_YO, f"yo_mate__z027_rep{i}")
    run(KHO, Z027, BASE_KHO, f"kho_opt__z027_rep{i}")
    run(YO, Z206, BASE_YO, f"yo_mate__z206_rep{i}")
    run(KHO, Z206, BASE_KHO, f"kho_opt__z206_rep{i}")
print("ALL DONE")
