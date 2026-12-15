"""Run the same group visibility and archive lifecycle on stock CE and Forge."""
import argparse
import json
import os
from pathlib import Path
import tempfile
from urllib import error, request
from uuid import uuid4

from run import api, server, smoke


def check(base, creator, member, parent='', forge=False):
    def call(path,method='GET',data=None,token=creator,want=200):
        if token is None:
            try:
                with request.urlopen(base+'/api/v4'+path) as resp:status,body=resp.status,json.load(resp)
            except error.HTTPError as e:status,body=e.code,None
        else:status,body=api(base,token,path,method,data)
        assert status==want,(path,method,status,want)
        return body
    def group(name,outer=None,visibility='internal'):
        body={'name':name,'path':name,'visibility':visibility}
        if outer:body['parent_id']=outer
        return call('/groups','POST',body,want=201)
    name='group-lifecycle-'+uuid4().hex[:9]
    root=group(name,call('/groups/'+parent)['id'] if parent else None)
    child=group('subgroup',root['id']);team='/groups/'+str(root['id']);sub='/groups/'+str(child['id'])
    assert root['created_at'] and child['created_at'] and root['web_url'].endswith('/groups/'+root['full_path'])
    public=call(sub,token=member);assert public['visibility']=='internal'
    call(sub,token=None,want=404)
    private=group('private',root['id'],'private');call('/groups/'+str(private['id']),token=member,want=404)
    project=call('/projects','POST',{'name':'work','namespace_id':child['id'],'visibility':'internal','initialize_with_readme':True},want=201)
    project_path='/projects/'+str(project['id']);assert call(project_path,token=member)['visibility']=='internal'
    call(project_path,token=None,want=404)
    call(sub+'/archive','POST',token=member,want=403)
    assert call(sub+'/archive','POST')['archived'];assert call(sub)['archived']
    assert call(sub+'/unarchive','POST')['archived'] is False
    call(sub+'/unarchive','POST',want=422)
    assert call(team+'/archive','POST')['archived'];call(team+'/archive','POST',want=422)
    assert call(sub)['archived'] and call(project_path)['archived']
    call(sub+'/unarchive','POST',want=422)
    if forge:
        credentials=smoke.auth(call('/user')['username'],creator)
        with tempfile.TemporaryDirectory(prefix='group-git-') as local:
            local=Path(local);env=os.environ.copy();smoke.git(env,'clone',project['http_url_to_repo'],str(local/'work'),credentials=credentials)
            cwd=local/'work';smoke.git(env,'-c','user.name=QA','-c','user.email=qa@example.invalid','commit','--allow-empty','-m','test archival',cwd=cwd)
            assert smoke.git(env,'push','origin','HEAD:refs/heads/group-check',cwd=cwd,credentials=credentials,check=False).returncode
            assert call(team+'/unarchive','POST')['archived'] is False
            smoke.git(env,'push','origin','HEAD:refs/heads/group-check',cwd=cwd,credentials=credentials)
    else:assert call(team+'/unarchive','POST')['archived'] is False
    assert not call(sub)['archived'] and not call(project_path)['archived']
    print('PASS: private/internal group and project reads, canonical group URL and creation date, owner/archive permission, nested group and project state, repeated operations'+(', real Git push denied while archived and successful after restore' if forge else ''))


if __name__=='__main__':
    parser=argparse.ArgumentParser();parser.add_argument('--base');parser.add_argument('--group',default='');args=parser.parse_args()
    if args.base:check(args.base,os.environ['QA_OWNER_TOKEN'],os.environ['QA_REVIEWER_TOKEN'],args.group)
    else:
        env=os.environ.copy()
        with tempfile.TemporaryDirectory(prefix='forge-group-lifecycle-') as tmp:
            with server(Path(tmp),env,None) as (url,_,owner):
                peer=smoke.run(smoke.BINARY,'create-user','visitor',env=env).stdout.decode().strip();check(url,owner,peer,forge=True)
