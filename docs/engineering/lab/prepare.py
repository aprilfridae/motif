import json,subprocess as sp,concurrent.futures as cf,urllib.parse as ul
from pathlib import Path
def run(u,f):
 if not Path(f).exists():sp.run(['curl','-fsSL','--retry','2',u,'-o',f],check=True)
def download(arg):run(*arg)
ss='825e240ee518103e11903c49f42983914ed713cc'
run('https://api.github.com/repos/peastman/sso/git/trees/'+ss+'?recursive=1','tree.json')
paths=sorted(z['path'] for z in json.load(open('tree.json'))['tree'] if z['path'].endswith('.wav'))
labels=['violin','cello','flute','harp','trumpet','clarinet','oboe','bassoon','choir','xylophone','snare drum','timpani']
prefixes=['Violin/violin-','Cello/cello-','Flute/flute-','Harp/harp-','Trumpet/trumpet-','Clarinet/clarinet-','Oboe/oboe-','Bassoon/bassoon-','Chorus/chorus-','Percussion/xylophone-','Percussion/snare-','Percussion/timpani-f-']
items=[]
for l,p in zip(labels,prefixes):
 pp=[z for z in paths if '/'+p in z];assert len(pp)>=4,p
 for i in range(4):items.append((l,pp[int((.125+.25*i)*len(pp))]))
Path('cases.json').write_text(json.dumps(items,indent=1))
files=[('https://raw.githubusercontent.com/peastman/sso/'+ss+'/'+ul.quote(s),'sound/%02d.wav'%i) for i,(l,s) in enumerate(items)]
files+=[('https://huggingface.co/laion/larger_clap_music/resolve/a0b4534a14f58e20944452dff00a22a06ce629d1/'+s,'clap/'+s) for s in 'config.json merges.txt preprocessor_config.json pytorch_model.bin special_tokens_map.json tokenizer.json tokenizer_config.json vocab.json'.split()]
with cf.ThreadPoolExecutor(6) as t:list(t.map(download,files))
