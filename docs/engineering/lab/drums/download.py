import subprocess,concurrent.futures,json
from pathlib import Path
rev='84d3405e107ad52986e7ca99af6a4ed3efe205de'
rows=[
('kick drum','kick','kick','BD','kick'),
('snare drum','snare-m','snare','SD5','snare'),
('hand clap','clap','clap','CP','clap-1'),
('closed hi-hat','hihat-closed','hihat-closed','CH','hihat-closed'),
('open hi-hat','hihat-open','hihat-open','OH','hihat-open-1'),
('low tom','tom-l','tom-l','LT','tom-l'),
('high tom','tom-h','tom-h','HT','tom-h'),
('crash cymbal','crash','crash','CY','cymbal')]
files=[]
for q,l,t,e,d in rows:
 for m,x in [('LM-2',l),('TR-505','tr505-'+t),('TR-808','01.'+e+'.808'),('TR-909/Detroit',d)]:
    files.append([q,'DM/'+m+'/samples/'+x+'.wav'])
Path('cases.json').write_text(json.dumps(files,indent=1))
def fetch(i):
 f='sound/%02d.wav'%i
 subprocess.run(['curl','-fsSL','--retry','2','https://raw.githubusercontent.com/oramics/sampled/'+rev+'/'+files[i][1],'-o',f],check=True)
with concurrent.futures.ThreadPoolExecutor(4) as pool:list(pool.map(fetch,range(len(files))))
