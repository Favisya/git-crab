"""Exercise live recent-item history, browser visits, authorization changes and expiry."""
import argparse
import concurrent.futures
import json
import os
from pathlib import Path
import secrets
import subprocess
import tempfile

from playwright.sync_api import expect, sync_playwright

import smoke


def check(root, env, dsn, browser_check):
    creds = {}
    for user in ('owner','reader'):
        token=smoke.run(smoke.BINARY,'create-user',user,env=env).stdout.decode().strip()
        creds[user]=smoke.auth(user,token)
    password=secrets.token_urlsafe(24)
    subprocess.run([smoke.BINARY,'set-password','owner'],input=password+'\n',text=True,env=env,
                   check=True,stdout=subprocess.DEVNULL)
    with smoke.application(root,env) as base:
        def call(path, user='owner', method='GET', data=None, want=200):
            code,body=smoke.api(base,path,creds.get(user),method,data)
            assert code==want,(path,code,body[:400]);return json.loads(body) if body and code < 300 else None

        p=call('/api/v4/projects',method='POST',data={'name':'recent','visibility':'private','initialize_with_readme':True},want=201)
        project='/api/v4/projects/'+str(p['id']); issue_path=project+'/issues'
        issue=call(issue_path,method='POST',data={'title':'Initial issue','confidential':True},want=201)
        issue_path+='/'+str(issue['iid'])
        wiki=call(project+'/wikis',method='POST',data={'title':'First Page','content':'Page text'},want=201)
        recent='/api/dashboard/recent'
        def visit(user, kind, number, want=204):
            call(recent,user,'POST',{'kind':kind,'project_id':p['id'],'target_number':number},want=want)
        def titles(user):return [r['title'] for r in call(recent,user)]
        def homepage_titles(user):
            result=call('/api/graphql',user,'POST',{'query':"""
                query RecentlyViewedItems {
                  currentUser {
                    recentlyViewedItems {
                      item {
                        ... on WorkItem { title }
                        ... on WikiPage { title }
                      }
                    }
                  }
                }"""})
            assert not result.get('errors'),result.get('errors')
            return [r['item']['title'] for r in result['data']['currentUser']['recentlyViewedItems']]

        visit('reader','issue',issue['iid'],want=404)
        call(recent,None,want=401)
        member='/api/projects/owner/recent/members/reader'
        call(member,method='PUT',data={'role':'reader'},want=204)
        with concurrent.futures.ThreadPoolExecutor(max_workers=6) as pool:
            list(pool.map(lambda _:visit('reader','issue',issue['iid']),range(6)))
        assert titles('reader')==['Initial issue']
        call(issue_path,method='PUT',data={'title':'Renamed issue'})
        visit('reader','wiki',wiki['wiki_page_meta_id'])
        assert titles('reader')==homepage_titles('reader')==['First Page','Renamed issue']
        updated=call(project+'/wikis/First-Page',method='PUT',data={'title':'Second Page'})
        assert updated['wiki_page_meta_id']==wiki['wiki_page_meta_id']
        assert call(recent,'reader')[0]['suffix']=='/-/wikis/Second-Page'
        call(project,method='PUT',data={'wiki_access_level':'disabled'})
        assert titles('reader')==['Renamed issue']
        call(member,method='DELETE',want=204)
        assert titles('reader')==homepage_titles('reader')==[]
        call(member,method='PUT',data={'role':'reader'},want=204)
        assert titles('reader')==['Renamed issue']
        call(project,method='PUT',data={'wiki_access_level':'enabled'})
        assert titles('reader')==['Second Page','Renamed issue']
        assert titles('owner')==[]
        if browser_check:
            with sync_playwright() as pw:
                browser=pw.chromium.launch(executable_path=env.get('CHROMIUM'))
                page=browser.new_page(locale='en-US')
                page.goto(base+'/users/sign_in');page.get_by_test_id('username-field').fill('owner')
                page.get_by_test_id('password-field').fill(password);page.get_by_test_id('sign-in-button').click()
                page.wait_for_url(base+'/')
                with page.expect_response(lambda r:r.url==base+recent and r.request.method=='POST' and r.status==204):
                    page.goto(base+'/owner/recent/-/wikis/Second-Page')
                page.goto(base+'/dashboard/home')
                row=page.get_by_test_id('homepage-quick-access-widget').get_by_role('link',name='Second Page')
                expect(row).to_have_attribute('href','/owner/recent/-/wikis/Second-Page')
                row.click();expect(page).to_have_url(base+'/owner/recent/-/wikis/Second-Page')
                browser.close()
        call(project+'/wikis/Second-Page',method='DELETE',want=204)
        assert titles('reader')==['Renamed issue'] and titles('owner')==[]
        subprocess.run(['psql','-Xq',dsn,'-v','ON_ERROR_STOP=1','-c',
                        "UPDATE recently_viewed_items SET viewed_at=now()-interval '8 days'"],check=True)
        assert titles('reader')==[]
        visit('reader','issue',issue['iid']);assert titles('reader')==['Renamed issue']
    print('PASS: concurrent recent visits, confidential issue ACL, wiki rename/delete and feature policy, session isolation and 7-day expiry' + (', Chromium wiki visit and home navigation' if browser_check else ''))


if __name__=='__main__':
    parser=argparse.ArgumentParser();parser.add_argument('--api-only',action='store_true');args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='forge-recent-') as tmp:
        root=Path(tmp);env=os.environ.copy()
        with smoke.cluster(root,env) as dsn:check(root,env|{'DATABASE_URL':dsn},dsn,not args.api_only)
