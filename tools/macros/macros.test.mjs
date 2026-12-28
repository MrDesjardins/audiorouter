import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { promisify } from 'node:util';
import { fileURLToPath } from 'node:url';
import { childEnvironment } from '../quality/verify.mjs';

test('Windows macro buttons send authenticated, unique local requests', { skip: process.platform !== 'win32' }, async t => {
  const root = await mkdtemp(join(tmpdir(), 'AR macro '));
  t.after(() => rm(root, { recursive: true, force: true }));
  const requests = [];
  const server = createServer(async (req, res) => {
    let data = '';
    req.setEncoding('utf8');
    for await (const chunk of req) data += chunk;
    requests.push([req.method, req.url, req.headers.authorization, JSON.parse(data)]);
    if (requests.length === 5) res.writeHead(307, { Location: '/unexpected' });
    if (requests.length === 6 || requests.length === 9) res.writeHead(403);
    if (req.url === '/api/v1/sessions/summary') return res.end(JSON.stringify({ playing: requests.length === 7, sessionId: 'voice' }));
    res.end('{}');
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(() => server.close());
  const port = String(server.address().port);
  const script = fileURLToPath(new URL('AudioRouter.ps1', import.meta.url));
  // Actions runs Node under pwsh. Let Windows PowerShell discover its own
  // Microsoft.PowerShell.Security module for the DPAPI round trip.
  const shell = 'powershell.exe';
  const run = (...args) => promisify(execFile)(shell, ['-NoProfile', '-NonInteractive', ...args], {
    env: { ...childEnvironment(shell), LOCALAPPDATA: root, AR_SCRIPT: script }, timeout: 15000,
  });
  const press = (...args) => run('-File', script, '-Port', port, '-Action', ...args);
  await assert.rejects(press('PlayStop'), /Setup/);
  await run('-Command', `function Read-Host { ConvertTo-SecureString ('a' * 64) -AsPlainText -Force }; & $env:AR_SCRIPT -Action Setup -Port ${port}`);
  const saved = await readFile(join(root, 'AudioRouter', `macro-${port}.dpapi`), 'utf8');
  assert.ok(!saved.includes('a'.repeat(64)));
  await press('PlayStop');
  await press('PlayStop');
  await press('Set', '-Node', 'Mic gain', '-Setting', 'gainDb', '-Value', '-3.5');
  await press('Mute');
  await assert.rejects(press('Stop'), /307/);
  await press('PlayStop');
  await assert.rejects(press('PlayStop'), /403/);
  assert.equal(new Set(requests.map(r => r[3].idempotencyKey).filter(Boolean)).size, 8);
  assert.deepEqual(requests.map(([method, url, auth, { idempotencyKey, ...params }]) => {
    assert.equal(method, 'POST');
    assert.equal(auth, `Bearer ${'a'.repeat(64)}`);
    if (!url.endsWith('/summary')) assert.match(idempotencyKey, /^macro-/);
    return [url, params];
  }), [
    ['/api/v1/sessions/togglePlay', {}], ['/api/v1/sessions/togglePlay', {}],
    ['/api/v1/nodes/set', { node: 'Mic gain', parameters: { gainDb: -3.5 } }],
    ['/api/v1/safety/setPrivacyMute', { muted: true }], ['/api/v1/session/stop', {}],
    ['/api/v1/sessions/togglePlay', {}], ['/api/v1/sessions/summary', {}], ['/api/v1/session/stop', { sessionId: 'voice' }],
    ['/api/v1/sessions/togglePlay', {}], ['/api/v1/sessions/summary', {}],
  ]);
});
