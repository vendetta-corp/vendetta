import os,re,sys,collections
root=sys.argv[1]; depth=int(sys.argv[2])
def modof(p):
    rel=os.path.relpath(p,root)[:-3].split('/')
    if rel[-1]=='mod': rel=rel[:-1]
    return '::'.join(rel[:depth])
files={}
for dp,_,fs in os.walk(root):
    for f in fs:
        if f.endswith('.rs'):
            p=os.path.join(dp,f); files[p]=open(p).read()
mods=collections.Counter()
for p,s in files.items():
    # strip test modules roughly
    i=s.find('#[cfg(test)]\nmod tests')
    body=s if i<0 else s[:i]
    if p.endswith('tests.rs') or '/tests/' in p: body=''
    mods[modof(p)]+=body.count('\n')
E=collections.defaultdict(collections.Counter)
def norm(t):
    while t and t not in mods: t='::'.join(t.split('::')[:-1])
    return t
for p,s in files.items():
    i=s.find('#[cfg(test)]\nmod tests'); body=s if i<0 else s[:i]
    if p.endswith('tests.rs') or '/tests/' in p: continue
    m=modof(p)
    refs=re.findall(r'crate::((?:\w+::){0,%d}\w+)'%(depth-1),body)
    for b in re.findall(r'crate::\{([^;]*?)\};',body,re.S):
        refs+=re.findall(r'(?:^|[{,])\s*((?:\w+::){0,%d}\w+)'%(depth-1),b)
    for t in refs:
        n=norm(t)
        if n and n!=m: E[m][n]+=1
# tarjan
idx={};low={};st=[];on=set();out=[];c=[0]
sys.setrecursionlimit(10000)
def sc(v):
    idx[v]=low[v]=c[0];c[0]+=1;st.append(v);on.add(v)
    for w in E[v]:
        if w not in idx: sc(w);low[v]=min(low[v],low[w])
        elif w in on: low[v]=min(low[v],idx[w])
    if low[v]==idx[v]:
        comp=[]
        while True:
            w=st.pop();on.discard(w);comp.append(w)
            if w==v:break
        out.append(comp)
for v in list(mods): 
    if v not in idx: sc(v)
big=[c for c in out if len(c)>1]
print("non-test lines total",sum(mods.values()))
for comp in sorted(big,key=lambda c:-sum(mods[x] for x in c)):
    print(len(comp),"mods",sum(mods[x] for x in comp),"lines:",' '.join(sorted(comp,key=lambda x:-mods[x])[:200]))
single=[c[0] for c in out if len(c)==1]
print("acyclic singles:",sum(mods[x] for x in single),"lines,",len(single),"mods")
import json; json.dump({'mods':mods,'E':{k:dict(v) for k,v in E.items()}},open('/tmp/bs/g%d.json'%depth,'w'))
