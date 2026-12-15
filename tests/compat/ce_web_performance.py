"""Measure direct GitLab CE and the Rust gateway on the same server and assets."""
import argparse
from contextlib import closing
import gzip
import hashlib
import http.client
import json
import math
import os
from pathlib import Path
import platform
from statistics import median
import sys
import time
from urllib.parse import quote, urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from ce_web_gateway import gateway


def response(connection, path, host, token=None):
    headers = {'Host': host, 'Accept-Encoding': 'gzip'}
    if token:
        headers['PRIVATE-TOKEN'] = token
    start = time.perf_counter_ns()
    connection.request('GET', path, headers=headers)
    result = connection.getresponse()
    headers_at = time.perf_counter_ns()
    content = result.read()
    end = time.perf_counter_ns()
    if result.status != 200:
        raise RuntimeError(f'HTTP {result.status} on {path}')
    decoded = gzip.decompress(content) if result.getheader('Content-Encoding') == 'gzip' else content
    return decoded, {'headers_ms': round((headers_at - start) / 1e6, 3), 'body_ms': round((end - start) / 1e6, 3),
                     'wire_body_bytes': len(content)}, result.getheader('X-Forge-Web')


def percentiles(samples, key):
    values = sorted(sample[key] for sample in samples)
    return {'p50': round(median(values), 3), 'p95': values[math.ceil(.95 * len(values)) - 1]}


def exercise(args, config, fixture):
    url = urlsplit(config['base'])
    if url.scheme != 'http' or url.hostname not in ('127.0.0.1', 'localhost'):
        raise ValueError('use a local HTTP reference instance')
    path = '/api/v4/projects/' + quote(fixture['path'], safe='') + '/repository/commits?ref_name=main&per_page=20'
    rounds = {'commits-json': (path, config['token']), 'compiled-css': (args.asset, None)}
    with gateway(args.binary, config['base'], config['base'], args.assets) as (port, _):
        with closing(http.client.HTTPConnection(url.hostname, url.port, timeout=20)) as stock, \
             closing(http.client.HTTPConnection('127.0.0.1', port, timeout=20)) as rust:
            hosts = {'ce': stock, 'gateway': rust}
            version, _, _ = response(stock, '/api/v4/version', url.netloc, config['token'])
            version = json.loads(version)
            if version['version'] != '19.6.2' or version['enterprise'] or not version['revision'].startswith('1d622aeef06'):
                raise ValueError('expected the pinned stock GitLab CE')
            metrics = {}
            for name, (route, token) in rounds.items():
                values = {side: [] for side in hosts}
                baseline, _, _ = response(stock, route, url.netloc, token)
                expected_sha = hashlib.sha256(baseline).hexdigest()
                if name == 'commits-json':
                    assert json.loads(baseline)[0]['id'] == fixture['head']
                for index in range(args.samples + 4):
                    sides = ('gateway', 'ce') if index % 2 else ('ce', 'gateway')
                    for side in sides:
                        content, timing, origin = response(hosts[side], route, url.netloc, token)
                        if side == 'gateway':
                            assert origin == ('gitlab-ce-assets' if name == 'compiled-css' else 'gitlab-ce')
                        assert hashlib.sha256(content).hexdigest() == expected_sha
                        if index >= 4:
                            values[side].append(timing)
                metrics[name] = {'route': route, 'decoded_sha256': expected_sha, 'measurements': values,
                                 'summary': {side: {key: percentiles(samples, key)
                                                   for key in ('headers_ms', 'body_ms', 'wire_body_bytes')}
                                             for side, samples in values.items()}}
    return {'version': version, 'fixture': fixture['path'], 'fixture_head': fixture['head'],
            'gateway_sha256': hashlib.sha256(args.binary.read_bytes()).hexdigest(),
            'conditions': {'samples_per_side': args.samples, 'warmup_per_side': 4, 'concurrency': 1,
                           'gateway_build_profile': args.profile,
                           'transport': 'loopback HTTP/1.1, gzip, persistent connections',
                           'cpu_affinity_count': len(os.sched_getaffinity(0)), 'system': platform.system()},
            'benchmarks': metrics}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, required=True)
    parser.add_argument('--ce', type=Path, required=True)
    parser.add_argument('--fixture', type=Path, required=True)
    parser.add_argument('--assets', type=Path, required=True)
    parser.add_argument('--asset', required=True, help='a fingerprinted CSS URL emitted by this build')
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--samples', type=int, default=40)
    parser.add_argument('--profile', choices=('dev', 'release'), help='Cargo profile used to build the gateway')
    args = parser.parse_args()
    if args.samples < 1:
        parser.error('provide at least one sample per side')
    args.binary = args.binary.resolve(strict=True)
    report = exercise(args, json.loads(args.ce.read_text()), json.loads(args.fixture.read_text())['ce'])
    args.output.write_text(json.dumps(report, indent=2) + '\n')
    print(json.dumps({name: details['summary'] for name, details in report['benchmarks'].items()}, indent=2))
