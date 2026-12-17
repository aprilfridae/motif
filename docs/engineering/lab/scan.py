import os
os.environ['OPENBLAS_NUM_THREADS']='1'
import numpy as np,time
rng=np.random.default_rng(39)
for n in [10000,100000,500000]:
    for d in [256,768]:
        a=rng.random((n,d),dtype=np.float32)
        t=[]
        for i in range(23):
            q=rng.random(d,dtype=np.float32)
            s=time.perf_counter()
            y=a@q
            ix=np.argpartition(y,-20)[-20:]
            t.append((time.perf_counter()-s)*1000)
        print(n,d,*np.round(np.percentile(t[3:],[50,95]),2),flush=True)
        del a
