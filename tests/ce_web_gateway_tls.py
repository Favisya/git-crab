"""Verify Caddy TLS termination and forwarded client headers at the Rust gateway."""

import argparse
import http.client
from http.server import ThreadingHTTPServer
import json
import os
from pathlib import Path
import socket
import ssl
import subprocess
import tempfile
from threading import Thread
import time

from ce_web_gateway import Upstream, gateway


def wait_for_certificate(proc, log, root_cert, port):
    deadline = time.monotonic() + 12
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            log.seek(0)
            raise AssertionError(log.read().decode(errors='replace'))
        if root_cert.exists():
            try:
                with socket.create_connection(('127.0.0.1', port), timeout=.5):
                    return
            except OSError:
                pass
        time.sleep(.05)
    raise AssertionError('Caddy test did not start')


def verify_headers(public, tls_port, root_cert):
    client = http.client.HTTPSConnection('127.0.0.1', tls_port, timeout=5,
                                         context=ssl.create_default_context(cafile=str(root_cert)))
    try:
        client.request('POST', '/auth-check', body=b'Test TLS request', headers={
            'Origin': public, 'X-Forwarded-For': '192.0.2.50',
            'X-Forwarded-Host': 'incorrect.example.test', 'X-Forwarded-Proto': 'http',
            'Cookie': 'fixture=yes',
        })
        response = client.getresponse()
        assert response.status == 200 and response.getheader('X-Forge-Web') == 'gitlab-ce'
        headers = json.loads(response.read())['headers']
        assert headers['host'] == f'127.0.0.1:{tls_port}'
        assert headers['x-forwarded-proto'] == 'https' and headers['x-forwarded-port'] == str(tls_port)
        assert headers['x-forwarded-for'] == '127.0.0.1'
        assert headers['origin'] == public and headers['cookie'] == 'fixture=yes'
    finally:
        client.close()


def exercise(binary, caddy):
    with socket.socket() as listener:
        listener.bind(('127.0.0.1', 0))
        tls_port = listener.getsockname()[1]
    public = f'https://127.0.0.1:{tls_port}'
    with tempfile.TemporaryDirectory(prefix='forge-caddy-web-') as temp, \
            ThreadingHTTPServer(('127.0.0.1', 0), Upstream) as echo:
        root = Path(temp)
        thread = Thread(target=echo.serve_forever, daemon=True)
        thread.start()
        try:
            upstream = f'http://127.0.0.1:{echo.server_port}'
            with gateway(binary, upstream, public, trusted_proxy='127.0.0.1') as (port, _):
                caddyfile = root / 'Caddyfile'
                caddyfile.write_text(f'''{{
    admin off
    skip_install_trust
    auto_https disable_redirects
}}
{public} {{
    tls internal
    reverse_proxy 127.0.0.1:{port} {{
        header_up X-Forwarded-For {{remote_host}}
    }}
}}
''')
                env = os.environ | {'XDG_DATA_HOME': str(root / 'data'), 'XDG_CONFIG_HOME': str(root / 'config')}
                command = [str(caddy), 'run', '--config', str(caddyfile), '--adapter', 'caddyfile']
                with (root / 'caddy.log').open('w+b') as log, subprocess.Popen(
                    command, env=env, stdout=log, stderr=subprocess.STDOUT,
                ) as proc:
                    root_cert = root / 'data/caddy/pki/authorities/local/root.crt'
                    try:
                        wait_for_certificate(proc, log, root_cert, tls_port)
                        verify_headers(public, tls_port, root_cert)
                    finally:
                        proc.terminate()
                        proc.wait(timeout=5)
        finally:
            echo.shutdown()
            thread.join()


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary', type=Path)
    parser.add_argument('caddy', type=Path)
    args = parser.parse_args()
    exercise(args.binary.resolve(strict=True), args.caddy.resolve(strict=True))
    print('PASS: Caddy HTTPS with a verified lab certificate, correct origin and client address')
