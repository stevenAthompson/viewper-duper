import sys,struct,glob,os
bad=('ws2_32','wsock32','winhttp','wininet','urlmon','webio','mswsock','dnsapi','httpapi')
fail=False
for f in sum((glob.glob(a) for a in sys.argv[1:]),[]):
    d=open(f,'rb').read(); pe=struct.unpack_from('<I',d,60)[0]; n=struct.unpack_from('<H',d,pe+6)[0]; o=struct.unpack_from('<H',d,pe+20)[0]
    s=[struct.unpack_from('<IIII',d,pe+24+o+40*i+8) for i in range(n)]
    def off(r): return next((r-va+p for vs,va,rs,p in s if va<=r<va+max(vs,rs)),None)
    names=[]
    for idx,step,nm in ((1,20,3),(13,32,1)):
        rva=struct.unpack_from('<I',d,pe+24+112+8*idx)[0]
        if not rva: continue
        i=off(rva)
        while True:
            x=struct.unpack_from('<%dI'%(step//4),d,i)
            if not x[nm]: break
            a=off(x[nm]); names.append(d[a:d.index(b'\0',a)].decode().lower()); i+=step
    hit=[x for x in names if x.rsplit('.',1)[0] in bad]; fail|=bool(hit)
    print(os.path.basename(f),'NETWORK' if hit else 'ok',hit or [x for x in names if not x.startswith('api-ms') and 'vcruntime' not in x])
sys.exit(fail)
