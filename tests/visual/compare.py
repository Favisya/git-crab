"""Compare two lossless Chromium captures without ignoring branding, text or layout."""
import argparse
from collections import Counter
from hashlib import sha256
import json
from pathlib import Path

import numpy as np
from PIL import Image


def read(directory):
    doc = json.loads((directory / 'capture.json').read_text())
    rows = {}
    for row in doc['results']:
        key = (row['viewport'], row['page'])
        if key in rows:
            raise ValueError(f'duplicate capture: {key}')
        rows[key] = row
    if not rows:
        raise ValueError('empty capture')
    return doc, rows


def rgb(directory, row):
    with Image.open(directory / row['image']) as image:
        image = image.convert('RGB')
        if sha256(image.tobytes()).hexdigest() != row['rgb_sha256']:
            raise ValueError('capture image does not match its manifest: ' + row['image'])
        return np.asarray(image, dtype=np.int16)


def diff(a, b, filename):
    if a.shape != b.shape:
        return {'dimensions_match': False}
    delta = np.abs(a - b)
    maximum = delta.max(axis=2)
    changed = maximum > 0
    visible = maximum > 16
    # Indexed PNG: white is identical, grey indicates small changes, red exceeds tolerance.
    mask = np.zeros(maximum.shape, dtype=np.uint8)
    mask[changed] = 1
    mask[visible] = 2
    image = Image.frombytes('P', (mask.shape[1], mask.shape[0]), mask.tobytes())
    image.putpalette([255, 255, 255, 197, 197, 197, 192, 24, 54])
    image.save(filename, bits=2, optimize=True)
    return {'dimensions_match': True, 'pixels': int(changed.size), 'different_pixels': int(changed.sum()),
            'pixels_over_16': int(visible.sum()), 'over_16_percent': round(float(visible.mean()) * 100, 3),
            'mean_absolute_channel_delta': round(float(delta.mean()), 4), 'difference_image': filename.name}


def compare(reference, candidate, output, repeat_reference=False):
    refdoc, refs = read(reference)
    canddoc, cands = read(candidate)
    for key in ['fixture', 'account', 'chromium', 'settings']:
        if refdoc[key] != canddoc[key]:
            raise ValueError(f'incomparable {key}: reference and candidate differ')
    if refdoc['side'] != 'ce' or canddoc['side'] != ('ce' if repeat_reference else 'forge'):
        raise ValueError('capture side differs from the selected comparison mode')
    if repeat_reference and refdoc['revision'] != canddoc['revision']:
        raise ValueError('stability control requires the same reference revision')
    if refs.keys() != cands.keys():
        raise ValueError('different page or viewport selections')
    output.mkdir(parents=True, exist_ok=True)
    results = []
    for key, ref in refs.items():
        cand = cands[key]
        if ref['entry'] != cand['entry']:
            raise ValueError(f'different entry paths: {key}')
        item = {'viewport': key[0], 'page': key[1], 'entry': ref['entry'], 'reference_result': ref['result'],
                'candidate_result': cand['result'], 'reference_status': ref['status'], 'candidate_status': cand['status'],
                'reference_url': ref['destination'], 'candidate_url': cand['destination'],
                'matching_url': ref['destination'] == cand['destination']}
        if 'image' in ref and 'image' in cand:
            item.update(diff(rgb(reference, ref), rgb(candidate, cand), output / f'{key[0]}-{key[1]}-diff.png'))
        if ref['result'] != 'observed':
            grade = 'reference-unverified'
        elif cand['result'] != 'observed':
            grade = 'candidate-unverified'
        elif not item['matching_url']:
            grade = 'different-destination'
        elif item.get('different_pixels') == 0:
            grade = 'exact'
        else:
            grade = 'visually-different'
        item['grade'] = grade
        results.append(item)
    return {'reference': refdoc['revision'], 'candidate': canddoc['revision'], 'repeat_reference': repeat_reference,
            'fixture': refdoc['fixture'],
            'chromium': refdoc['chromium'], 'settings': refdoc['settings'],
            'counts': dict(Counter(x['grade'] for x in results)), 'results': results}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--reference', required=True, type=Path)
    parser.add_argument('--candidate', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('--repeat-reference', action='store_true', help='Measure repeatability on the same CE build')
    parser.add_argument('--require-exact', action='store_true', help='Fail if any requested viewport/page lacks exact reproduction')
    args = parser.parse_args()
    report = compare(args.reference, args.candidate, args.output, args.repeat_reference)
    (args.output / 'comparison.json').write_text(json.dumps(report, indent=2, ensure_ascii=False) + '\n')
    print(json.dumps(report['counts']))
    if args.require_exact and any(item['grade'] != 'exact' for item in report['results']):
        raise SystemExit(1)
