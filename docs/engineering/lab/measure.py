import os, json, sqlite3, subprocess, base64, time, math, sys
from pathlib import Path
import numpy as np
from scipy.io import wavfile
from scipy.signal import resample_poly
np.random.seed(0)
files=json.load(open("cases.json"))
labels=[s for s,f in files]
queries=list(dict.fromkeys(labels))
n=len(files)
prompts=queries+['a recording of '+q for q in queries]
def load(i,hz):
    sr,x=wavfile.read('sound/%02d.wav'%i)
    assert x.dtype.kind=='i'
    x=x.astype('float32')/float(2**(8*x.dtype.itemsize-1))
    if x.ndim==2:x=x.mean(1)
    return resample_poly(x,hz,sr)
def norm(x):
    assert np.all(np.isfinite(x)) and np.all(np.linalg.norm(x,axis=1)>0)
    return x/np.linalg.norm(x,axis=1,keepdims=True)
if 'gemma' in sys.argv:
    db=sqlite3.connect('idx/index.sqlite')
    rows=db.execute("select path,vec from files join segments on files.id=segments.file where segments.kind='audio'").fetchall()
    mat=np.zeros((n,768),np.float32)
    for path,v in rows:mat[int(Path(path).stem)]=np.frombuffer(v,'<f2')
    ok=(mat!=0).any(1)
    print('coverage',ok.sum())
    p=subprocess.Popen(['deb/usr/lib/DigUp/helper/digup','worker'],stdout=-1,stdin=-1,text=True,env=dict(os.environ,DIGUP_MODELS=os.getcwd(),HOME=os.path.abspath('home')))
    print(p.stdout.readline())
    def call(op,x):
        p.stdin.write(json.dumps(dict(id=1,op=op,inputs=[x]))+'\n')
        p.stdin.flush()
        ans=json.loads(p.stdout.readline())
        assert ans['ok'] and not any(ans.get('errors') or []),ans.get('errors')
        return np.frombuffer(base64.b64decode(ans['vectors']),'<f4')
    start=time.time()
    q=np.stack([call('text','task: search result | query: '+s) for s in prompts])
    print('text',time.time()-start)
    start=time.time()
    for i in np.where(~ok)[0]:
        x=load(i,16000)
        y=np.tile(np.r_[x,np.zeros(2400)],math.ceil(48000/(len(x)+2400)))[:48000]
        wavfile.write('repeat.wav',16000,(np.clip(y,-1,1)*32767).astype('<i2'))
        mat[i]=call('audio',os.path.abspath('repeat.wav')).astype('<f2')
    print('repair',time.time()-start)
    p.stdin.close()
    p.wait()
    np.savez('gemma.npz',x=mat,q=q,ok=ok)
if 'clap' in sys.argv:
    import torch
    from transformers import ClapModel, ClapProcessor
    torch.set_num_threads(3)
    m=ClapModel.from_pretrained('clap',local_files_only=True).eval()
    proc=ClapProcessor.from_pretrained('clap',local_files_only=True)
    with torch.inference_mode():
        start=time.time()
        q=m.get_text_features(**proc(text=prompts,return_tensors='pt',padding=True)).numpy()
        print('text',time.time()-start)
        start=time.time()
        x=np.vstack([m.get_audio_features(**proc(audio=load(i,48000),sampling_rate=48000,return_tensors='pt')).numpy() for i in range(n)])
        print('audio',time.time()-start)
        np.savez('clap.npz',x=x,q=q)
if 'report' in sys.argv:
    g,c=np.load('gemma.npz'),np.load('clap.npz')
    def sim(m,d):return norm(m['q'][:,:d])@norm(m['x'][:,:d]).T
    def ranks(x):return np.argsort(np.argsort(-x,axis=1,kind='stable'),axis=1,kind='stable')+1
    a,b=sim(g,768),sim(c,512)
    print('skipped',np.where(~g['ok'])[0])
    out={}
    for k,s in [('covered-only',np.where(g['ok'],a,-np.inf)),('extended',a),('256d',sim(g,256)),('music',b),('rrf',1/(60+ranks(a))+1/(60+ranks(b)))]:
        ids=np.argsort(-s,axis=1,kind='stable')
        out[k]=[list(map(int,[i for i in row if k!='covered-only' or g['ok'][i]])) for row in ids]
        for j in [0,len(queries)]:
            top=ids[j:j+len(queries),:4]
            hits=np.array([[int(labels[i]==label) for i in row if k!="covered-only" or g["ok"][i]] for label,row in zip(queries,top)])
            print(k,j,'top1',hits[:,0].sum(),'any4',hits.max(1).sum(),'R4',hits.sum(),hits.sum(1).tolist())
    json.dump(dict(labels=labels,prompts=prompts,ranks=out,covered=g['ok'].tolist()),open('rankings.json','w'))
