// Node tests of the initialization in the browser (ui/init-api.js, ui/init-tab.js): the routes,
// the page's state model (checking -> ready -> busy -> done | initialized | failed), the client
// against a mock of `GET`/`POST /api/ui/init` (node:http on port 0, shaped after
// book/src/reference/admin_api.md "Initialization in the browser": exactly one POST gets the
// token, every later one 409 code 7512), the copy with its fallback, and the profile view
// `uninitialized` (ui/profile-views.json) with the tab's texts.
// Run: node --test crates/graphersal-server/ui/tests/*.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import http from 'node:http';
import { readFileSync, existsSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, join, resolve } from 'node:path';
import {
  initRequest, fetchInitialized, initialize, isAlreadyInitialized, initialState, afterCheck,
  afterInitialize, initView, copyText, ALREADY_INITIALIZED, SHOWN_ONCE, ALREADY_TEXT,
} from '../init-api.js';
import { apiPath } from '../admin-api.js';

const UI = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const TOKEN = 'c'.repeat(60) + 'd3e4';

/** A mock server waiting for its initialization: the first POST gets TOKEN, later ones 409. */
async function mockServer() {
  const log = [];
  let initialized = false;
  const server = http.createServer(async (req, res) => {
    for await (const _ of req) { /* drain */ }
    const url = new URL(req.url, 'http://x');
    log.push(`${req.method} ${url.pathname}`);
    const send = (status, body) => {
      res.writeHead(status, { 'Content-Type': status < 400 ? 'application/json' : 'application/problem+json' });
      res.end(JSON.stringify(body));
    };
    if (url.pathname === '/api/ui/init' && req.method === 'GET') return send(200, { initialized });
    if (url.pathname === '/api/ui/init' && req.method === 'POST') {
      if (initialized) {
        return send(409, {
          title: 'Server already initialized', status: 409, code: ALREADY_INITIALIZED,
          detail: 'the server is initialized already: its first admin exists', retryable: false,
        });
      }
      initialized = true;
      return send(200, { initialized: true, user: 'admin', token: TOKEN });
    }
    return send(503, { title: 'Server not initialized', status: 503, code: 7511, detail: 'not initialized' });
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const base = `http://127.0.0.1:${server.address().port}/`;
  return { base, log, close: () => new Promise((r) => server.close(r)) };
}

test('the routes go to /api/ui/init', () => {
  assert.deepEqual(initRequest.state(), { method: 'GET', path: 'api/init' });
  assert.deepEqual(initRequest.initialize(), { method: 'POST', path: 'api/init' });
  assert.equal(apiPath('GET', 'api/init'), 'api/ui/init');
  assert.equal(apiPath('POST', 'api/init'), 'api/ui/init');
});

test('the page state: checking, the button, the token once, or initialized already', () => {
  const start = initialState();
  assert.equal(start.step, 'checking');
  assert.deepEqual(initView(start), { button: false, busy: false, token: false, already: false });
  const ready = afterCheck(start, false);
  assert.deepEqual(initView(ready), { button: true, busy: false, token: false, already: false });
  assert.deepEqual(initView(afterCheck(start, true)), { button: false, busy: false, token: false, already: true });
  const busy = { ...ready, step: 'busy' };
  assert.deepEqual(initView(busy), { button: false, busy: true, token: false, already: false });
  const done = afterInitialize(busy, { user: 'admin', token: TOKEN });
  assert.equal(done.token, TOKEN);
  assert.equal(done.user, 'admin');
  assert.deepEqual(initView(done), { button: false, busy: false, token: true, already: false });
  // Another browser was first: no token, the "initialized already" text.
  const lost = afterInitialize(busy, null, { status: 409, code: ALREADY_INITIALIZED, message: 'x' });
  assert.equal(lost.step, 'initialized');
  assert.equal(lost.token, '');
  // Another failure: the error and the button again.
  const failed = afterInitialize(busy, null, { status: 500, code: 4502, message: 'disk full' });
  assert.equal(failed.step, 'failed');
  assert.equal(failed.error.message, 'disk full');
  assert.deepEqual(initView(failed), { button: true, busy: false, token: false, already: false });
  assert.equal(isAlreadyInitialized({ status: 409, code: 7512 }), true);
  assert.equal(isAlreadyInitialized({ status: 409, code: 7506 }), false);
  assert.equal(isAlreadyInitialized({ status: 503, code: 7511 }), false);
  assert.equal(isAlreadyInitialized(null), false);
});

test('against the server: one POST gets the token, a second one is refused with 409', async () => {
  const { base, log, close } = await mockServer();
  const options = { base, fetch: (...a) => globalThis.fetch(...a) };
  try {
    assert.equal(await fetchInitialized(options), false);
    const [a, b] = await Promise.allSettled([initialize(options), initialize(options)]);
    const won = [a, b].filter((r) => r.status === 'fulfilled');
    const lost = [a, b].filter((r) => r.status === 'rejected');
    assert.equal(won.length, 1);
    assert.deepEqual(won[0].value, { user: 'admin', token: TOKEN });
    assert.equal(lost.length, 1);
    assert.equal(lost[0].reason.status, 409);
    assert.ok(isAlreadyInitialized(lost[0].reason));
    assert.equal(await fetchInitialized(options), true);
    assert.deepEqual(log, ['GET /api/ui/init', 'POST /api/ui/init', 'POST /api/ui/init', 'GET /api/ui/init']);
  } finally {
    await close();
  }
});

test('Copy: the clipboard when it works, else the selection', async () => {
  const written = [];
  assert.equal(await copyText('t', { clipboard: { writeText: async (x) => { written.push(x); } } }), 'copied');
  assert.deepEqual(written, ['t']);
  let selected = 0;
  const select = () => { selected += 1; };
  const refused = { writeText: async () => { throw new Error('not allowed'); } };
  assert.equal(await copyText('t', { clipboard: refused, select }), 'selected');
  assert.equal(await copyText('t', { clipboard: null, select }), 'selected');
  assert.equal(selected, 2);
  assert.equal(await copyText('t'), 'selected');
});

test('the uninitialized view has the Initialize tab only, and the tab says what it must', () => {
  const profile = JSON.parse(readFileSync(join(UI, 'profile.json'), 'utf8'));
  const views = JSON.parse(readFileSync(join(UI, 'profile-views.json'), 'utf8'));
  const merged = { ...profile, ...views.uninitialized };
  assert.equal(merged.startTab, 'init');
  assert.deepEqual(merged.tabs.map((t) => t.id), ['init']);
  assert.ok(existsSync(join(UI, 'init-tab.js')));
  const tab = readFileSync(join(UI, 'init-tab.js'), 'utf8');
  for (const text of ['>{{ view().busy ? \'Initializing…\' : \'Initialize\' }}<', '>Copy<', '>Continue<', 'readonly', 'SHOWN_ONCE']) {
    assert.ok(tab.includes(text), text);
  }
  assert.match(SHOWN_ONCE, /shown once/);
  assert.match(ALREADY_TEXT, /delete its data directory/);
  // Only vue and the UI's own modules.
  for (const [, from] of tab.matchAll(/from '([^']+)';/g)) assert.match(from, /^(vue|\.\/[a-z-]+\.js)$/, from);
});
