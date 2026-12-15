'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const http = require('node:http');
const https = require('node:https');
const net = require('node:net');
const path = require('node:path');

const mode = process.argv[2];
assert(['ce', 'forge', 'switch'].includes(mode), 'edge.cjs ce|forge|switch');
const ce = mode === 'ce';
const loopback = '127.0.0.1';
const port = mode === 'forge' ? 18447 : 18446;
const host = loopback + ':' + port;
const runnerHost = loopback + ':' + (port + 12);
const origin = 'https://' + host;
const output = path.join(process.env.E7_RUN, ce ? 'ce' : 'forge', 'network.tsv');

// Edge sees encrypted traffic. The other counters measure the corresponding backends.
const counters = { edge: [0, 0], http: [0, 0], ssh: [0, 0], registry: [0, 0] };
const live = new Map();
function add(totals, kind, socket) {
  totals[kind][0] += kind === 'edge' ? socket.bytesRead : socket.bytesWritten;
  totals[kind][1] += kind === 'edge' ? socket.bytesWritten : socket.bytesRead;
}
function track(kind, socket) {
  if (live.has(socket)) return;
  live.set(socket, kind);
  socket.once('close', () => {
    live.delete(socket);
    add(counters, kind, socket);
  });
}
function snapshot() {
  const totals = structuredClone(counters);
  for (const [socket, kind] of live) add(totals, kind, socket);
  const rows = Object.entries(totals).map(([name, [rx, tx]]) => name + '\t' + rx + '\t' + tx + '\n');
  fs.writeFileSync(output + '.tmp', rows.join(''), { mode: 0o600 });
  fs.renameSync(output + '.tmp', output);
}
process.on('SIGUSR2', snapshot);
snapshot();

// A replay must select its restored CE explicitly, even when reusing the port.
function upstreamPort(service, original, restored) {
  if (process.env.E8_REPLAY !== '1') return original;
  const value = Number(process.env['E8_' + mode.toUpperCase() + '_' + service + '_PORT'] ?? restored);
  assert(Number.isInteger(value) && value > 0 && value <= 65535, service + ' port required');
  return value;
}
const httpPort = ce ? upstreamPort('HTTP', 3457) : upstreamPort('HTTP', 18450, 18558);
const sshPort = upstreamPort('SSH', ce ? 18455 : 18451, ce ? 18455 : 18451);
const registryPort = upstreamPort('REGISTRY', ce ? 18453 : 18454, ce ? 18453 : 18454);
const backend = ce || process.env.E8_REPLAY === '1' ? 'http://' + loopback + ':' + httpPort : 'https://127.0.0.1:18447';
function external(url) {
  for (const base of [backend, 'http://' + host]) {
    if (url === base || url.startsWith(base + '/')) return origin + url.slice(base.length);
  }
  return url;
}
assert.equal(external(backend + '/jwt/auth'), origin + '/jwt/auth');
assert.equal(external(backend + '@example.org/'), backend + '@example.org/');

function clean(headers) {
  for (const key of (headers.connection || '').toLowerCase().split(',')) delete headers[key.trim()];
  for (const key of ['connection', 'keep-alive', 'proxy-connection', 'transfer-encoding',
    'upgrade', 'te', 'trailer', 'proxy-authenticate', 'proxy-authorization']) delete headers[key];
}

https.createServer({
  key: fs.readFileSync(process.env.E7_KEY),
  cert: fs.readFileSync(process.env.E7_CA),
}, (req, res) => {
  const headers = req.headers;
  if (![host, runnerHost].includes(headers.host) || !req.url.startsWith('/') ||
      (headers.origin && headers.origin !== origin)) {
    return res.writeHead(403).end();
  }
  const registry = req.url.startsWith('/v2/');
  clean(headers);
  for (const key of Object.keys(headers)) {
    if (key === 'forwarded' || key.startsWith('x-forwarded-')) delete headers[key];
  }
  headers.host = headers['x-forwarded-host'] = host;
  headers['x-forwarded-for'] = headers['x-real-ip'] = loopback;
  headers['x-forwarded-port'] = String(port);
  headers['x-forwarded-proto'] = 'https';
  // Omnibus NGINX always sets X-Forwarded-Proto to http on this loopback listener.
  if (ce && !registry && headers.origin) headers.origin = 'http://' + host;
  const upstream = http.request({
    hostname: loopback, port: registry ? registryPort : httpPort,
    method: req.method, path: req.url, headers,
  }, reply => {
    const h = reply.headers;
    clean(h);
    if (h.location) h.location = external(h.location);
    if (h['www-authenticate']) {
      h['www-authenticate'] = h['www-authenticate'].replace(/\brealm="([^"]+)"/i, (_, url) => 'realm="' + external(url) + '"');
    }
    res.writeHead(reply.statusCode, h);
    reply.on('error', () => res.destroy());
    reply.pipe(res);
  });
  upstream.on('socket', socket => track(registry ? 'registry' : 'http', socket));
  upstream.on('error', () => {
    if (res.headersSent) res.destroy();
    else res.writeHead(502).end();
  });
  res.on('close', () => { if (!res.writableFinished) upstream.destroy(); });
  req.pipe(upstream);
}).on('connection', socket => track('edge', socket)).listen(port, loopback);

net.createServer(client => {
  const server = net.connect(sshPort, loopback);
  track('edge', client);
  track('ssh', server);
  for (const [a, b] of [[server, client], [client, server]]) {
    a.on('error', () => b.destroy());
    a.pipe(b);
  }
}).listen(port + 2, loopback);
