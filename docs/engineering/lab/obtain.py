import json,hashlib,urllib.request as u,subprocess as p,re
from pathlib import Path
a=json.load(u.urlopen('https://api.github.com/repos/ARahim3/DigUp/releases/tags/v0.7.0-beta.3'))
deb=next(d for r in [a] if r['tag_name']=='v0.7.0-beta.3' for d in r['assets'] if d['name'].endswith('deb'))
def get(name,url,h):
 print(name,url,h,flush=True)
 if not Path(name).exists():p.run(['curl','-fLsS','--retry','2',url,'-o',name],check=True)
 assert hashlib.file_digest(open(name,'rb'),'sha256').hexdigest()==h
get('dig.deb',deb['browser_download_url'],deb['digest'].split(':')[1])
p.run(['dpkg-deb','-x','dig.deb','deb'],check=True)
s=Path('DigUp/Sources/DigUpKit/ModelFiles.swift').read_text()
for name,h in re.findall('File\\(name: "(.*?)", bytes: .*?sha256: "(.*?)"',s,re.S):get(name,'https://huggingface.co/ggml-org/embeddinggemma-2-GGUF/resolve/bfcd298762cc34d0357ece5ebdd31791a3a374d8/'+name,h)
