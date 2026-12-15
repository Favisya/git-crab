"""Compare accessible action names and states from two rendered Chromium sessions."""
import argparse
from collections import Counter
import json
from pathlib import Path


ROLES = {'button', 'link', 'textbox', 'searchbox', 'checkbox', 'combobox', 'radio', 'tab',
         'switch', 'spinbutton', 'slider', 'menuitem', 'menuitemcheckbox', 'menuitemradio',
         'option', 'treeitem', 'DisclosureTriangle', 'DisclosureTriangleGrouped', 'listbox'}
STATES = {'checked', 'disabled', 'expanded', 'multiselectable', 'pressed', 'readonly', 'required', 'selected'}


def extract(page):
    session = page.context.new_cdp_session(page)
    try:
        tree = session.send('Accessibility.getFullAXTree')['nodes']
    finally:
        session.detach()
    controls = []
    for node in tree:
        role = node.get('role', {}).get('value')
        if node.get('ignored') or role not in ROLES:
            continue
        name = ' '.join(node.get('name', {}).get('value', '').split())
        state = {prop['name']: prop['value']['value'] for prop in node.get('properties', [])
                 if prop['name'] in STATES and 'value' in prop['value']}
        # Do not include editable values, form data, private URLs or browser session data.
        controls.append({'role': role, 'name': name, 'state': state})
    return controls


def key(action, include_state=False):
    values = [action['role'], action['name']]
    if include_state:
        values.append(tuple(sorted(action['state'].items())))
    return tuple(values)


def differences(left, right):
    def counts(actions, state=False):
        return Counter(key(action, state) for action in actions)

    ref, cand = counts(left), counts(right)
    equal = (ref & cand).total()
    equal_state = (counts(left, True) & counts(right, True)).total()
    def details(values):
        return [{'role': role, 'name': name, 'count': n} for (role, name), n in sorted(values.items())]
    return {'reference_controls': len(left), 'candidate_controls': len(right),
            'matching_role_and_name': equal, 'matching_role_name_and_state': equal_state,
            'missing_role_and_name': details(ref - cand), 'additional_role_and_name': details(cand - ref)}


def compare(reference, candidate):
    ref = json.loads(reference.read_text())
    cand = json.loads(candidate.read_text())
    if ref['side'] != 'ce' or cand['side'] != 'forge':
        raise ValueError('expected CE and Forge capture manifests')
    for field in ('fixture', 'account', 'chromium', 'settings'):
        if ref[field] != cand[field]:
            raise ValueError('incomparable ' + field)
    rows = []
    def indexed(report):
        return {(r['page'], r['viewport']): r for r in report['results']}
    refs, cands = indexed(ref), indexed(cand)
    if set(refs) != set(cands) or not refs:
        raise ValueError('capture page sets differ or are empty')
    for (page, viewport), first in refs.items():
        second = cands[page, viewport]
        row = {'page': page, 'viewport': viewport, 'reference_result': first['result'], 'candidate_result': second['result']}
        if first['result'] == second['result'] == 'observed':
            row.update(differences(first['controls'], second['controls']))
        rows.append(row)
    return {'reference': ref['revision'], 'candidate': cand['revision'], 'fixture': ref['fixture'],
            'chromium': ref['chromium'], 'results': rows}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--reference', type=Path, required=True)
    parser.add_argument('--candidate', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    args.output.write_text(json.dumps(compare(args.reference, args.candidate), indent=2, ensure_ascii=False) + '\n')
