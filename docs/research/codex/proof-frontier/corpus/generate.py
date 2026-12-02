#!/usr/bin/env python3
"""Fetch original KIFs, convert their diagram to SFEN, validate and emit suffixes.
Original KIF data are held in a temporary directory, not redistributed.
"""
import argparse, hashlib, pathlib, re, subprocess, tempfile, urllib.request
HERE=pathlib.Path(__file__).resolve().parent
BASE='https://www.ne.jp/asahi/tetsu/toybox/kenkyu/kif/'
FILES=['cho022a','cho023','cho024']
P={'歩':'P','香':'L','桂':'N','銀':'S','金':'G','角':'B','飛':'R','玉':'K','王':'K','と':'+P','杏':'+L','圭':'+N','全':'+S','馬':'+B','龍':'+R','竜':'+R'}
N={'一':1,'二':2,'三':3,'四':4,'五':5,'六':6,'七':7,'八':8,'九':9}
def diagram(t):
 rows=re.findall(r'^\|([^|]+)\|[一二三四五六七八九]',t,re.M)
 assert len(rows)==9
 out=[]
 for row in rows:
  cells=re.findall(r'([ v])([・歩香桂銀金角飛玉王と杏圭全馬龍竜])',row)
  assert len(cells)==9,(row,cells)
  s=''; empty=0
  for side,p in cells:
   if p=='・': empty+=1; continue
   if empty: s+=str(empty);empty=0
   x=P[p];s+=x.lower() if side=='v' else x
  if empty:s+=str(empty)
  out.append(s)
 hands=''
 for side in ['先手','後手']:
  hand=re.search(r'^'+side+r'の持駒：([^\r\n]+)',t,re.M).group(1)
  for p,num in re.findall(r'([飛角金銀桂香歩])([一二三四五六七八九]?)',hand):
   n=N.get(num,1); x=P[p]; hands+=(str(n) if n>1 else '')+(x if side=='先手' else x.lower())
 return '/'.join(out)+' b '+(hands or '-')+' 1'
parser=argparse.ArgumentParser()
parser.add_argument('--remaining',type=int,default=0,help='also emit the position with this many source plies remaining')
parser.add_argument('--annotate-ply',type=int,default=0,help='also annotate this 1-based source ply locally')
args=parser.parse_args()
subprocess.run(['cargo','build','--release','--quiet'],cwd=HERE,check=True)
with tempfile.TemporaryDirectory() as d, (HERE/'suffixes.csv').open('w') as out, (HERE/'sources.tsv').open('w') as sources:
 out.write('source,remaining,sfen\n'); sources.write('source\turl\tsha256\n')
 for name in FILES:
  url=BASE+name+'.kif'; data=urllib.request.urlopen(url).read(); digest=hashlib.sha256(data).hexdigest()
  text=data.decode('cp932'); path=pathlib.Path(d)/(name+'.txt'); path.write_text(text)
  sfen=diagram(text); print(name,sfen,flush=True)
  result=subprocess.run([str(HERE/'target/release/frontier-corpus'),str(path),sfen,str(args.remaining),str(args.annotate_ply)],text=True,capture_output=True,check=True)
  print(result.stderr.strip(),flush=True); (HERE/(name+'.metadata.txt')).write_text(result.stderr)
  for row in result.stdout.splitlines():out.write(name+','+row+'\n')
  sources.write(f'{name}\t{url}\t{digest}\n')
