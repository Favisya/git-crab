"""Create a disposable private project and record CE wiki versions alongside its export."""
import argparse,json,os,secrets,time
from pathlib import Path
from urllib import request
from run import api,smoke
parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument("--base",required=True)
parser.add_argument("--output",type=Path,required=True)
args=parser.parse_args()
base=args.base.rstrip("/")
secret=os.environ["QA_TOKEN"]
out=args.output
out.mkdir(parents=True,exist_ok=False)
def call(path,method='GET',body=None,status=200):
 s,p=api(base,secret,path,method,body);assert s==status,(path,s);return p
p=call('/projects','POST',{'name':'export-handbook-'+secrets.token_hex(4),'visibility':'private','initialize_with_readme':True},201)
root='/projects/'+str(p['id'])
p=call(root,'PUT',{'wiki_access_level':'private'})
(out/'project-api.json').write_text(json.dumps({k:p[k] for k in ('id','wiki_enabled','wiki_access_level','visibility')})+'\n')
url=p['http_url_to_repo'][:-4]+'.wiki.git'
def head():return smoke.git(os.environ,'ls-remote',url,'refs/heads/main',credentials=smoke.auth(os.environ["QA_USERNAME"],secret)).stdout.decode().split()[0]
versions=[]
for method,tail,payload,status in [('POST','',{'title':'Home','content':'# Home\nFrom CE\n'},201),('POST','',{'title':'Docs/First guide','content':'instructions\n'},201),('PUT','/Docs%2FFirst-guide',{'title':'Guide/Welcome','content':'revised guide\n'},200)]:
 page=call(root+'/wikis'+tail,method,payload,status)
 versions.append({'sha':head(),'page':page})
(out/'versions.json').write_text(json.dumps(versions)+'\n')
call(root+'/export','POST',status=202)
for _ in range(150):
 if call(root+'/export')['export_status']=='finished':break
 time.sleep(.5)
else:raise TimeoutError('CE export')
with request.urlopen(request.Request(base+'/api/v4'+root+'/export/download',headers={'PRIVATE-TOKEN':secret}),timeout=30) as f:
 (out/'source.tar.gz').write_bytes(f.read())
print('Downloaded export',p['id'],len(versions),'wiki commits')
