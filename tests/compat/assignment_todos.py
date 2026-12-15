"""Compare assignment/review-request todos, independent manual reminders and filters on stock CE or Forge."""
import argparse
import os
from pathlib import Path
import tempfile
import time
from uuid import uuid4

from run import api, server, smoke


def check(base, owner_token, recipient_token, group, forge=False):
    def call(path, method='GET', data=None, token=owner_token, want=200):
        code,body=api(base,token,path,method,data)
        assert code==want,(path,method,code,want)
        return body
    owner=call('/user'); recipient=call('/user',token=recipient_token)
    name='todo-assignment-'+uuid4().hex[:9]
    attrs={'name':name,'visibility':'private','initialize_with_readme':True}
    if group:attrs['namespace_id']=call('/groups/'+group)['id']
    project=call('/projects','POST',attrs,want=201)
    prefix='/projects/'+str(project['id']); todos='/todos?project_id='+str(project['id'])
    def actions(token=recipient_token, filters=''):
        return sorted((t['action_name'],t['target_type'],t['author']['username']) for t in call(todos+filters,token=token))
    def eventually(expected,token=recipient_token,filters=''):
        for _ in range(30):
            actual=actions(token,filters)
            if sorted(expected)==actual:return
            time.sleep(.2)
        raise AssertionError((expected,actual,filters))
    def dashboard(path):
        import json,urllib.request
        req=urllib.request.Request(base+'/api/dashboard/'+path,headers={'PRIVATE-TOKEN':recipient_token})
        return json.load(urllib.request.urlopen(req,timeout=10))
    call(prefix+'/members','POST',{'user_id':recipient['id'],'access_level':30},want=201)
    call(prefix+'/issues','POST',{'title':'Own work','assignee_id':owner['id']},want=201)
    issue=call(prefix+'/issues','POST',{'title':'Assigned issue','assignee_id':recipient['id']},want=201)
    issue_path=prefix+'/issues/'+str(issue['iid']);assigned_issue=('assigned','Issue',owner['username'])
    eventually([assigned_issue]);eventually([],owner_token)
    call(issue_path,'PUT',{'assignee_id':recipient['id']})
    eventually([assigned_issue]);eventually([assigned_issue],filters='&action=assigned&author_id='+str(owner['id']))
    eventually([],filters='&author_id='+str(recipient['id']))
    call(issue_path+'/todo','POST',token=recipient_token,want=201)
    call(issue_path+'/todo','POST',token=recipient_token,want=304)
    marked_issue=('marked','Issue',recipient['username']);eventually([assigned_issue,marked_issue])
    call(prefix+'/repository/commits','POST',{'branch':'topic','start_branch':project['default_branch'],'commit_message':'Feature',
        'actions':[{'action':'create','file_path':'feature.txt','content':'feature\n'}]},want=201)
    mr=call(prefix+'/merge_requests','POST',{'source_branch':'topic','target_branch':project['default_branch'],
        'title':'Assigned review','assignee_id':recipient['id'],'reviewer_ids':[recipient['id']]},want=201)
    mr_path=prefix+'/merge_requests/'+str(mr['iid']);assigned_mr=('assigned','MergeRequest',owner['username']);review=('review_requested','MergeRequest',owner['username'])
    eventually([assigned_issue,marked_issue,assigned_mr,review])
    call(mr_path,'PUT',{'reviewer_ids':[recipient['id']]});eventually([review],filters='&action=review_requested')
    if forge:
        counts=dashboard('todo-counts');assert counts['assigned']==2 and counts['review_requested']==1 and counts['marked']==1
        initial=dashboard('home-merge-requests');assert initial['assigned']['count']==initial['review']['count']==1
        assert initial['assigned']['items'][0]['title']=='Assigned review'
    done=call(todos+'&action=review_requested',token=recipient_token)[0]
    call('/todos/'+str(done['id'])+'/mark_as_done','POST',token=recipient_token,want=201)
    eventually([],filters='&action=review_requested');eventually([review],filters='&action=review_requested&state=done')
    call(mr_path+'/approve','POST',{},token=recipient_token,want=201)
    if forge:assert 'review' not in dashboard('home-merge-requests')
    call(mr_path+'/unapprove','POST',{},token=recipient_token,want=201)
    if forge:assert dashboard('home-merge-requests')['review']['count']==1
    call(prefix+'/members/'+str(recipient['id']),'DELETE',want=204)
    eventually([]);eventually([],filters='&state=done')
    if forge:assert dashboard('home-merge-requests')=={} and dashboard('todo-counts')=={}
    print('PASS: private project assignment, author and action filtering, no self-notifications or duplicates, independent manual reminder, review request and completion, revocation'+(', live home counts and SHA-scoped reviewer decisions' if forge else ''))


if __name__=='__main__':
    parser=argparse.ArgumentParser();parser.add_argument('--base');parser.add_argument('--group',default='');args=parser.parse_args()
    if args.base:check(args.base,os.environ['QA_OWNER_TOKEN'],os.environ['QA_REVIEWER_TOKEN'],args.group)
    else:
        with tempfile.TemporaryDirectory(prefix='forge-todo-actions-') as tmp:
            env=os.environ.copy()
            with server(Path(tmp),env,None) as (url,_,owner):
                token=smoke.run(smoke.BINARY,'create-user','reviewer',env=env).stdout.decode().strip()
                check(url,owner,token,'',forge=True)
