"""Use CE's unmodified pipeline and job lists with a scheduled GitCrab pipeline."""
import os
from pathlib import Path
import tempfile

from playwright.sync_api import expect, sync_playwright

from native_schedule_browser import INACTIVE, forge_backend, operation, project, wait_for, work_item_session


def exercise(page, base, user, fixture):
    work_item_session.sign_in(page, base, user['username'], user['password'])
    scope = fixture['scope']
    call = fixture['call']
    call(f"{fixture['schedules']}/{fixture['standby']}/play", 'POST', status=201)
    wait_for(lambda: call(scope + '/pipelines'), 'scheduled pipeline was not created')
    pipeline = call(scope + '/pipelines')[0]
    root = base + '/' + fixture['path'] + '/-/'
    with page.expect_response(lambda r: operation(r.request) == 'getPipelines') as pending:
        assert page.goto(root + 'pipelines').ok
    response = pending.value.json()
    assert not response.get('errors'), response.get('errors')
    nodes = response['data']['project']['pipelines']['nodes']
    assert len(nodes) == 1 and nodes[0]['id'].endswith('/' + str(pipeline['id']))
    expect(page.get_by_text(fixture['sha'][:8], exact=True).first).to_be_visible()
    expect(page.get_by_text(INACTIVE, exact=True).first).to_be_visible()
    expect(page.get_by_role('link', name='New pipeline')).to_be_visible()
    page.get_by_role('tab', name='Finished').click()
    expect(page.get_by_text(fixture['sha'][:8], exact=True)).to_have_count(0)
    page.get_by_role('tab', name='All').first.click()
    expect(page.get_by_text(fixture['sha'][:8], exact=True).first).to_be_visible()

    job = call(scope + f"/pipelines/{pipeline['id']}/jobs")[0]
    with page.expect_response(lambda r: operation(r.request) == 'getJobs') as pending:
        assert page.goto(root + 'jobs').ok
    response = pending.value.json()
    assert not response.get('errors'), response.get('errors')
    nodes = response['data']['project']['jobs']['nodes']
    assert len(nodes) == 1 and nodes[0]['name'] == job['name']
    assert nodes[0]['pipeline']['commit']['sha'] == fixture['sha']
    expect(page.locator(f'main a[href$="/-/jobs/{job["id"]}"]').first).to_be_visible()
    with page.expect_response(lambda r: operation(r.request) == 'cancelJob') as pending:
        page.get_by_test_id('cancel-button').click()
    response = pending.value.json()
    assert not response.get('errors') and not response['data']['jobCancel']['errors']
    wait_for(lambda: call(scope + f"/jobs/{job['id']}")['status'] == 'canceled', 'job was not canceled')
    expect(page.get_by_test_id('cancel-button')).to_have_count(0)


if __name__ == '__main__':
    env = os.environ.copy()
    with tempfile.TemporaryDirectory(prefix='ci-lists-') as temp, sync_playwright() as driver:
        root = Path(temp)
        with forge_backend(root, env) as (base, (owner, peer)), project(
            root, env, base, owner, peer, 'pipeline-list-ui',
        ) as fixture, driver.chromium.launch(executable_path=env.get('CHROMIUM')) as browser:
            exercise(browser.new_page(), base, owner, fixture)
    print('PASS: CE pipeline list, schedule details, filters, job list and cancellation')
