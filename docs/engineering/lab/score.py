import json
from pathlib import Path
for path in [Path('rankings.json'),Path('drums/rankings.json')]:
    data=json.loads(path.read_text())
    y=data['labels']
    print(path, sum(data['covered']),'of',len(y),'covered')
    k=len(y)//4
    for model,rows in data['ranks'].items():
        scores=[]
        for j in [0,k]:
            m=[[y[i]==data['prompts'][t] for i in rows[j+t][:4]] for t in range(k)]
            scores.append((sum(hit[0] for hit in m),sum(map(any,m)),sum(map(sum,m))))
        print(model,scores)
for name,rows in json.loads(Path('drums/similarity.json').read_text()).items():
    assert all(i%4!=j%4 for i,row in enumerate(rows) for j in row)
    m=[[y[i]==y[j] for j in row] for i,row in enumerate(rows)]
    print(name,sum(hit[0] for hit in m),sum(map(any,m)),sum(map(sum,m)))
