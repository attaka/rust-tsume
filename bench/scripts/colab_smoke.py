import subprocess, time, os, json

def sh(cmd, **kw):
    t0 = time.time()
    p = subprocess.run(cmd, shell=True, capture_output=True, text=True, **kw)
    return p, time.time() - t0

out = []
def log(s):
    out.append(str(s)); print(s, flush=True)

# 1. environment
p, _ = sh("lscpu | grep -E 'Model name|^CPU\\(s\\)|MHz' ; nproc; grep -E 'MemTotal|MemAvailable' /proc/meminfo; uname -a")
log("=== ENV ===\n" + p.stdout)

# 2. extract
p, dt = sh("mkdir -p /content/rt && tar -xzf /content/rt-src.tar.gz -C /content/rt && ls /content/rt | head")
log(f"extract {dt:.1f}s rc={p.returncode}\n" + p.stdout + p.stderr[-500:])

# 3. rust toolchain
p, _ = sh("which cargo; cargo --version")
if p.returncode != 0:
    log("installing rustup...")
    p, dt = sh("curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable", timeout=900)
    log(f"rustup install {dt:.1f}s rc={p.returncode}\n" + (p.stdout + p.stderr)[-500:])
p, _ = sh("export PATH=$HOME/.cargo/bin:$PATH; rustc --version; cargo --version")
log("=== TOOLCHAIN ===\n" + p.stdout + p.stderr)

# 4. build (fixed SHA 7c28bb4 source)
p, dt = sh("export PATH=$HOME/.cargo/bin:$PATH; cd /content/rt && cargo build --release --example bench_one 2>&1 | tail -3", timeout=1800)
log(f"=== BUILD {dt:.1f}s rc={p.returncode} ===\n" + p.stdout + p.stderr[-300:])

# 5. smoke measurements (tt config, same env vars and limits as VM Stage 1/2)
SFENS = {
    "z076": "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1",
    "z047": "9/9/3p2+P2/5l3/4+p1s2/2B1k4/2S3+R2/2p6/9 b RNb4g2s3n3l14p 1",
    "z147": "9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1",
    "z038": "5n1n1/5+B1g1/4lS3/3S2P2/4+pkp1B/2R3+p2/7r1/5N3/9 b GSN2gs3l14p 1",
}
log("=== SMOKE (config=tt, limit 60s each) ===")
for wid, sfen in SFENS.items():
    env = dict(os.environ)
    for k in ["RT_EST_MODE", "RT_EST_BUDGET", "RT_DELAYED_INTER"]:
        env.pop(k, None)
    env["RT_TT_ENGINE"] = "1"
    env["RT_BENCH_SFEN"] = sfen
    env["RT_BENCH_DEADLINE_MS"] = "60000"
    t0 = time.time()
    p = subprocess.run(["/content/rt/target/release/examples/bench_one"], env=env,
                       capture_output=True, text=True, timeout=150)
    wall = time.time() - t0
    bench = [l for l in (p.stdout + p.stderr).splitlines() if l.startswith("BENCH1")]
    log(f"{wid} wall={wall:.1f}s :: " + (bench[0] if bench else "NO_BENCH1 rc=%d" % p.returncode))

open("/content/smoke_results.txt", "w").write("\n".join(out))
log("SMOKE_ALL_DONE")
