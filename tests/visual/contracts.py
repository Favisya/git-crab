"""Record request contracts for disposable CE fixtures without recording credentials or payloads."""

import re
from urllib.parse import unquote, urlsplit

from playwright.sync_api import Error


OPERATION = re.compile(r'^\s*(query|mutation|subscription)(?:\s+([_A-Za-z][_0-9A-Za-z]*))?\b')
NAME = re.compile(r'^[_A-Za-z][_0-9A-Za-z]*$')
NONCE = re.compile(r"'nonce-[^']+'")


def graphql_operations(request):
    if request.method != 'POST':
        return ()
    try:
        payload = request.post_data_json
    except (ValueError, TypeError):
        return ()
    operations = set()
    for item in payload if isinstance(payload, list) else [payload]:
        if not isinstance(item, dict):
            continue
        query = item.get('query')
        if not isinstance(query, str):
            continue
        document = '\n'.join(line for line in query.splitlines() if not line.lstrip().startswith('#'))
        match = OPERATION.match(document)
        name = item.get('operationName') or (match[2] if match else None)
        name = name if isinstance(name, str) and NAME.fullmatch(name) else ''
        if name and (not match or match[2] != name):
            match = re.search(rf'\b(query|mutation|subscription)\s+{name}\b', document)
        kind = match[1] if match else 'query' if document.lstrip().startswith('{') else 'unknown'
        operations.add((kind, name))
    return tuple(sorted(operations))


def origin(value):
    url = urlsplit(value)
    scheme = {'ws': 'http', 'wss': 'https'}.get(url.scheme, url.scheme)
    return scheme, url.hostname or '', url.port or {'http': 80, 'https': 443}.get(scheme, 0)


class Trace:
    def __init__(self, base, fixture):
        self.base = origin(base)
        self.fixture = fixture
        self.responses = set()
        self.assets = set()
        self.external = set()
        self.graphql_responses = []

    def observe(self, request):
        source = origin(request.url)
        if source != self.base:
            self.external.add(source)

    def receive(self, response):
        request = response.request
        source = origin(request.url)
        if source != self.base:
            self.external.add(source)
            return
        path = unquote(urlsplit(request.url).path)
        if path.startswith('/assets/'):
            headers = response.headers
            self.assets.add((path, response.status, headers.get('content-type', ''), headers.get('cache-control', '')))
            return
        project, username, project_id = self.fixture
        if project and (path == '/' + project or path.startswith('/' + project + '/')):
            path = '/$project' + path[len(project) + 1:]
            path = re.sub(r'(?<=/noteable/merge_request/)\d+(?=/|$)', '$merge_request_id', path)
        else:
            path = re.sub(rf'(?<=/){re.escape(username)}(?=/|$)', '$user', path)
            path = re.sub(rf'(?<=/projects/){project_id}(?=/|$)', '$project_id', path)
        operations = graphql_operations(request) if path == '/api/graphql' else ()
        if operations:
            self.graphql_responses.append((response, operations))
        self.responses.add((request.method, path, response.status, request.resource_type, operations))

    def report(self, page, response):
        headers = response.headers if response is not None else {}
        graphql_errors = set()
        for reply, operations in self.graphql_responses:
            try:
                body = reply.json()
            except (ValueError, Error):
                graphql_errors.update(operations)
                continue
            items = body if isinstance(body, list) else [body]
            if not items or any(not isinstance(item, dict) or item.get('errors') for item in items):
                graphql_errors.update(operations)
        return {
            'document': {key: NONCE.sub("'nonce-$request'", headers[key]) for key in (
                'content-type', 'cache-control', 'content-security-policy', 'x-content-type-options',
            ) if key in headers},
            'bootstrap': page.evaluate('''() => ({
              locale: document.documentElement.lang,
              csrf_meta: Boolean(document.querySelector('meta[name="csrf-token"]')),
              gon: typeof window.gon === 'object',
              preload_links: document.querySelectorAll('link[rel="preload"]').length
            })''') if response is not None else {},
            'assets': sorted(self.assets),
            'requests': sorted(self.responses),
            'graphql_errors': sorted(graphql_errors),
            'external_origins': sorted(self.external),
        }
