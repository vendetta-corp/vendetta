import os,re,sys,collections,json
root='src'
def modpath(p):
    rel=os.path.relpath(p,root)[:-3].split('/')
    if rel[-1]=='mod': rel=rel[:-1]
    return rel
files={}
for dp,_,fs in os.walk(root):
    for f in fs:
        if f.endswith('.rs'):
            p=os.path.join(dp,f); s=open(p).read()
            i=s.find('#[cfg(test)]\nmod tests'); 
            if i>=0: s=s[:i]
            if f=='tests.rs' or f.endswith('_tests.rs'): s=''
            files[p]=s
allmods={tuple(modpath(p)) for p in files}
def expand_use(body):
    # crate::a::{b, c::d} -> list of paths; simple 1-level brace expansion, recursive-ish
    out=[]
    for m in re.finditer(r'crate::((?:\w+::)*)\{',body):
        pre=m.group(1); j=m.end(); depth=1; k=j
        while depth and k<len(body):
            if body[k]=='{':depth+=1
            elif body[k]=='}':depth-=1
            k+=1
        inner=body[j:k-1]
        # split top-level commas
        parts=[];d=0;cur=''
        for ch in inner:
            if ch=='{':d+=1
            if ch=='}':d-=1
            if ch==',' and d==0: parts.append(cur);cur=''
            else: cur+=ch
        parts.append(cur)
        for x in parts:
            x=re.sub(r'\s+','',x)
            if not x or x=='self': continue
            x=x.split('{')[0].rstrip(':')
            out.append((pre+x).split('::'))
    for m in re.finditer(r'crate::((?:\w+::)*\w+)',body):
        out.append(m.group(1).split('::'))
    return out
L=int(sys.argv[1]) if len(sys.argv)>1 else 1
edges=collections.defaultdict(lambda: collections.defaultdict(set))
for p,s in files.items():
    src=tuple(modpath(p))
    for path in expand_use(s):
        # longest module prefix
        k=len(path)
        while k>0 and tuple(path[:k]) not in allmods: k-=1
        if k==0: continue
        tgt=path[:k]; item='::'.join(path[k:k+1]) or '(mod)'
        a='::'.join(src[:L]); b='::'.join(tgt[:L])
        if a!=b: edges[a][b].add('::'.join(tgt)+'::'+item)
json.dump({a:{b:sorted(v) for b,v in d.items()} for a,d in edges.items()},open('/tmp/bs/items%d.json'%L,'w'),indent=0)
