from measure import *
def spectral(i):
    x=load(i,32000)
    x=x/(np.max(abs(x))+1e-9)
    x=x[np.argmax(abs(x)>.02):]
    x=np.pad(x[:64000],(0,max(0,64000-len(x))))
    bins=np.geomspace(40,15500,26)
    spec=abs(np.fft.rfft(x.reshape(-1,1600)*np.hanning(1600)))**2
    z=np.stack([spec[:,int(lo/20):max(int(lo/20)+1,int(hi/20))].sum(1) for lo,hi in zip(bins,bins[1:])],1)
    v=np.concatenate([z.sum(0),z[:2].sum(0),z.sum(1)])
    return np.log1p(v/v.sum()*1e4)
def run(s):
    avail=np.arange(n)[:,None]%4!=np.arange(n)[None,:]%4
    r=np.argsort(-np.where(avail,s,-np.inf),axis=1,kind='stable')
    h=np.array(labels)[r[:,:3]]==np.array(labels)[:,None]
    results[k]=r[:,:3].tolist();return h[:,0].sum(),h.any(axis=1).sum(),h.sum()
results={}
for k,x in [('spectral',np.stack([spectral(i) for i in range(n)])),('gemma',np.load('gemma.npz')['x']),('clap',np.load('clap.npz')['x'])]:
    print(k,*run(norm(x)@norm(x).T))
json.dump(results,open('similarity.json','w'))
