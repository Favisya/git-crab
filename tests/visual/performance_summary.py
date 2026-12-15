"""Summarize paired navigation measurements and, optionally, a matching stack profile."""
import argparse
from hashlib import sha256
import json
import math
from pathlib import Path
from statistics import median


def stack(rows, names):
    totals = [sum(row['containers'][name]['rss_sum_mib'] for name in names) for row in rows]
    cpu = sum(rows[-1]['containers'][name]['cpu_seconds'] - rows[0]['containers'][name]['cpu_seconds'] for name in names)
    return {'containers': names, 'cpu_seconds_over_entire_run': round(cpu, 3),
            'summed_rss_mib': {'p50': round(median(totals), 2), 'p95': round(sorted(totals)[math.ceil(.95 * len(totals)) - 1], 2),
                               'peak_sample': round(max(totals), 2)}}


def matched_summary(report, profile=None, ce=None, forge=None):
    if 'completed_at' not in report or 'summary' not in report:
        raise ValueError('input is an incomplete capture checkpoint')
    result = {'revisions': report['revisions'], 'started_at': report['started_at'], 'completed_at': report['completed_at'],
              'chromium': report['chromium'], 'environment': report['environment'], 'fixture': report['fixture'],
              'ce_version': report.get('ce_version'), 'forge_executable_sha256': report.get('forge_executable_sha256'),
              'cpu_quota': report['cpu_quota'], 'memory_limit': report['memory_limit'],
              'samples_per_case': report['rounds'] * report['samples_per_round'],
              'warmup_failures': sum('failure' in v for v in report['warmups']), 'cases': []}
    for page in ['sign-in', 'project', 'issue']:
        for cache in ['cold', 'warm']:
            pair = {r['side']:r for r in report['summary'] if (r['page'],r['cache']) == (page,cache)}
            if set(pair) != {'ce','forge'} or any(r['attempted'] != result['samples_per_case'] for r in pair.values()):
                raise ValueError('incomplete matched case ' + page + '/' + cache)
            result['cases'].append({'page':page, 'cache':cache, 'ce':pair['ce'], 'forge':pair['forge']})
    if profile:
        if not profile['samples'] or not ce or not forge or set(ce) & set(forge) or set(ce+forge) != set(profile['containers']):
            raise ValueError('profile groups must partition the measured container stack')
        result['stack_profile'] = {'interval_s':profile['interval_s'], 'wall_s':profile['wall_s'], 'workload_exit':profile['exit'],
                                   'ce':stack(profile['samples'],ce), 'forge':stack(profile['samples'],forge),
                                   'method':profile['method']}
    return result


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('report', type=Path)
    parser.add_argument('--profile', type=Path)
    parser.add_argument('--ce-containers', nargs='+')
    parser.add_argument('--forge-containers', nargs='+')
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if bool(args.profile) != bool(args.ce_containers) or bool(args.profile) != bool(args.forge_containers):
        parser.error('supply the profile and both container groups together')
    summary = matched_summary(json.loads(args.report.read_text()),
                              json.loads(args.profile.read_text()) if args.profile else None,
                              args.ce_containers, args.forge_containers)
    summary['measurement_sha256'] = sha256(args.report.read_bytes()).hexdigest()
    if args.profile:
        summary['profile_sha256'] = sha256(args.profile.read_bytes()).hexdigest()
    args.output.write_text(json.dumps(summary, indent=2) + '\n')
