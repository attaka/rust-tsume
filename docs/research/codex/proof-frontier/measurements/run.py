#!/usr/bin/env python3
import argparse, csv, hashlib, json, os, platform, resource, subprocess, time
from pathlib import Path
p=argparse.ArgumentParser()
p.add_argument('--configs', nargs='+'); p.add_argument('--kinds', nargs='+', choices=['clock','fixed'], default=['clock','fixed']); p.add_argument('--clock-ms', type=int, default=2000); p.add_argument('--fixed-visits', type=int, default=2000); p.add_argument('--fixed-ms', type=int, default=30000); p.add_argument('--problems', required=True); p.add_argument('--out', required=True); p.add_argument('--ids', nargs='*'); p.add_argument('--reps', type=int, default=3); p.add_argument('--cpu', type=int, default=0); p.add_argument('--external', type=int, default=40)
a=p.parse_args(); out=Path(a.out); out.mkdir(parents=True,exist_ok=False)
base=Path(__file__).resolve().parent
configs={
'main-B':(base/'main/target/release/frontier-bench-main',{'RT_EST_DEPTH':'1','RT_EST_BUDGET':'300','RT_EST_LAZY':'0'}),
'main-F-frontier':(base/'main-f-target/release/frontier-bench-main',{'RT_EST_DEPTH':'3','RT_EST_BUDGET':'1200','RT_EST_LAZY':'0'}),
'phaseT-verified-tt':(base/'fix/target/release/frontier-bench-fix',{'RT_EST_DEPTH':'0','RT_EST_BUDGET':'0','RT_EST_LAZY':'0','RT_EST_MODE':'static','RT_DELAYED_INTER':'1','RT_TT_ENGINE':'1','RT_TT_MB':'256'}),
'phaseT-static-delay':(base/'fix/target/release/frontier-bench-fix',{'RT_EST_DEPTH':'0','RT_EST_BUDGET':'0','RT_EST_LAZY':'0','RT_EST_MODE':'static','RT_DELAYED_INTER':'1','RT_TT_ENGINE':'0','RT_TT_MB':'256'})}
if a.configs:
 missing=set(a.configs)-set(configs)
 if missing: raise SystemExit('unknown configs: '+str(missing))
 configs={k:configs[k] for k in a.configs}
def sha(path): return hashlib.sha256(Path(path).read_bytes()).hexdigest()
rows=list(csv.reader(open(a.problems),delimiter='\t')); rows=[r for r in rows if len(r)>=3 and not r[0].startswith('#') and (not a.ids or r[0] in a.ids)]
if a.ids and set(a.ids)-{r[0] for r in rows}: raise SystemExit('missing IDs')
meta={'configs':{k:{'binary':str(v[0]),'sha256':sha(v[0]),'env':v[1]} for k,v in configs.items()},'source_sha':{'main':'2db02d7709b8b81f825366652047ba43e9d84294','phaseT':'2bbe20574365cbbb615929d81df116c2633d55b4'},'fixture':str(Path(a.problems).resolve()),'fixture_sha256':sha(a.problems),'harness_sha256':sha(__file__),'platform':platform.platform(),'affinity':a.cpu,'rlimit_as_bytes':512*1024*1024,'external_seconds':a.external,'checker':'rust_tsume::proof::check_proof_dag_for after Mate, full exact replay, same process, timed separately; None means no exact DAG','order':'selected kinds in order; rotating config order across repeats and roots','clock_ms':a.clock_ms,'fixed_ms':a.fixed_ms,'fixed_visits':a.fixed_visits,'repeats':a.reps}
(out/'manifest.json').write_text(json.dumps(meta,indent=2)+'\n')
def limits():
 os.sched_setaffinity(0,{a.cpu}); resource.setrlimit(resource.RLIMIT_AS,(512*1024*1024,)*2)
with (out/'runs.jsonl').open('w',buffering=1) as report:
 for kind in a.kinds:
  for rep in range(1,a.reps+1):
   for idx,(name,nominal,sfen,*_) in enumerate(rows):
    order=list(configs); shift=(rep+idx)%len(order); order=order[shift:]+order[:shift]
    for config in order:
     binary,opts=configs[config]; env={k:v for k,v in os.environ.items() if not k.startswith('RT_')}; env.update(opts); env.update({'RT_BENCH_SFEN':sfen,'RT_BENCH_SOLVE_MODE':'proof_dag_only','RT_BENCH_VISIT_BUDGET':str(a.fixed_visits) if kind=='fixed' else '100000000','RT_BENCH_DEADLINE_MS':str(a.fixed_ms) if kind=='fixed' else str(a.clock_ms)})
     label=f'{kind}.{rep}.{name}.{config}'; start=time.monotonic(); timedout=False
     try:
      proc=subprocess.run([str(binary)],env=env,capture_output=True,text=True,errors='replace',timeout=a.external,preexec_fn=limits); rc=proc.returncode; stdout=proc.stdout; stderr=proc.stderr
     except subprocess.TimeoutExpired as e:
      timedout=True; rc=None; stdout=(e.stdout or b'').decode(errors='replace') if isinstance(e.stdout,bytes) else (e.stdout or ''); stderr=(e.stderr or b'').decode(errors='replace') if isinstance(e.stderr,bytes) else (e.stderr or '')
     wall=time.monotonic()-start; (out/(label+'.stdout')).write_text(stdout); (out/(label+'.stderr')).write_text(stderr)
     parsed={}; checks=[]
     for line in (stdout+'\n'+stderr).splitlines():
      if line.startswith(('BENCH1\t','INDEPENDENT_DAG_CHECK\t')):
       fields=dict(part.split('=',1) for part in line.split('\t')[1:] if '=' in part)
       if line.startswith('BENCH1'): parsed=fields
       else: checks.append(fields)
     record={'kind':kind,'repeat':rep,'id':name,'nominal':nominal,'config':config,'returncode':rc,'external_timeout':timedout,'wall_s':wall,'bench':parsed,'check':checks,'raw_prefix':label}
     report.write(json.dumps(record)+'\n'); print(label,rc,round(wall,3),parsed.get('verdict','missing'),checks,flush=True)
