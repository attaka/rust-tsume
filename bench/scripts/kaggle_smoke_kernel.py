import subprocess, time, os, urllib.request

URL = "https://muse.ai/files/1356115024255927/1509873057735453/6kgxbqdv6rjfpjq56tcvpof0/rt-7c28bb4-src.tar.gz"
WORK = "/kaggle/working"

def sh(cmd, **kw):
    t0 = time.time()
    p = subprocess.run(cmd, shell=True, capture_output=True, text=True, **kw)
    return p, time.time() - t0

print("=== ENV ===", flush=True)
p, _ = sh("lscpu | grep -E 'Model name|^CPU\\(s\\)'; nproc; grep -E 'MemTotal|MemAvailable' /proc/meminfo; uname -a")
print(p.stdout, flush=True)

p, dt = sh(f"cd {WORK} && curl -sSL -o rt-src.tar.gz '{URL}' && mkdir -p rt && tar -xzf rt-src.tar.gz -C rt && ls rt | head -3")
print(f"download+extract {dt:.1f}s rc={p.returncode}", p.stderr[-300:], flush=True)

p, _ = sh("which cargo; cargo --version")
if p.returncode != 0:
    p, dt = sh("curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable", timeout=900)
    print(f"rustup install {dt:.1f}s rc={p.returncode}", flush=True)
p, _ = sh("export PATH=$HOME/.cargo/bin:$PATH; rustc --version; cargo --version")
print("=== TOOLCHAIN ===\n" + p.stdout + p.stderr, flush=True)

p, dt = sh(f"export PATH=$HOME/.cargo/bin:$PATH; cd {WORK}/rt && cargo build --release --example bench_one 2>&1 | tail -3", timeout=1800)
print(f"=== BUILD {dt:.1f}s rc={p.returncode} ===\n" + p.stdout + p.stderr[-300:], flush=True)

SFENS = {
    "z076": "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
    "z047": "9/9/3p2+P2/5l3/4+p1s2/2B1k4/2S3+R2/2p6/9 b RNb4g2s3n3l14p 1",
    "z147": "9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1",
    "z038": "5n1n1/5+B1g1/4lS3/3S2P2/4+pkp1B/2R3+p2/7r1/5N3/9 b GSN2gs3l14p 1",
}
print("=== SMOKE (config=tt, limit 60s each) ===", flush=True)
results = []
for wid, sfen in SFENS.items():
    env = dict(os.environ)
    for k in ["RT_EST_MODE", "RT_EST_BUDGET", "RT_DELAYED_INTER"]:
        env.pop(k, None)
    env["RT_TT_ENGINE"] = "1"
    env["RT_BENCH_SFEN"] = sfen
    env["RT_BENCH_DEADLINE_MS"] = "60000"
    t0 = time.time()
    p = subprocess.run([f"{WORK}/rt/target/release/examples/bench_one"], env=env,
                       capture_output=True, text=True, timeout=150)
    wall = time.time() - t0
    bench = [l for l in (p.stdout + p.stderr).splitlines() if l.startswith("BENCH1")]
    line = f"{wid} wall={wall:.1f}s :: " + (bench[0] if bench else f"NO_BENCH1 rc={p.returncode}")
    results.append(line)
    print(line, flush=True)

open(f"{WORK}/smoke_results.txt", "w").write("\n".join(results))
print("SMOKE_ALL_DONE", flush=True)
