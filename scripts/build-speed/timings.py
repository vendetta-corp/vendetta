# parse a cargo --timings HTML: wall, CPU sum, parallelism, top units, critical path
import re,json,sys
h=open(sys.argv[1]).read()
U=json.loads(re.search(r'const UNIT_DATA = (\[.*?\]);\n',h,re.S).group(1))
wall=max(u['start']+u['duration'] for u in U)
cpu=sum(u['duration'] for u in U)
print(f"units {len(U)} wall {wall:.1f}s cpu-sum {cpu:.1f}s parallelism {cpu/wall:.2f}")
ws=[u for u in U if '/vendetta' in json.dumps(u) or u['name'].startswith('vendetta')]
ows=sum(u['duration'] for u in U if u['name'].startswith('vendetta'))
print(f"our crates: {sum(1 for u in U if u['name'].startswith('vendetta'))} units, {ows:.1f}s cpu; deps {cpu-ows:.1f}s")
for u in sorted(U,key=lambda u:-u['duration'])[:int(sys.argv[2]) if len(sys.argv)>2 else 15]:
    rm=u.get('rmeta_time'); 
    print(f"  {u['duration']:7.1f}s start {u['start']:6.1f} {'rmeta %.1f'%rm if rm else '':12s} {u['name']} {u['target'].strip()} {u.get('mode','')}")
# critical path: walk back from last-finishing unit; predecessor = unit whose unlock list includes it, finishing latest
pred={}
byi={u['i']:k for k,u in enumerate(U)}
for i,u in enumerate(U):
    for j in u.get('unblocked_units',[])+u.get('unblocked_rmeta_units',[]):
        pred.setdefault(byi[j],[]).append(i)
end=max(range(len(U)),key=lambda i:U[i]['start']+U[i]['duration'])
path=[end]
while path[-1] in pred:
    path.append(max(pred[path[-1]],key=lambda i:U[i]['start']+U[i]['duration']))
print("critical path (last first):")
for i in path: u=U[i]; print(f"  {u['start']:6.1f}+{u['duration']:6.1f} {u['name']} {u['target'].strip()}")
