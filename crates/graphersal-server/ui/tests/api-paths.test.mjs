// The versioned paths of the server's own API in the UI (`admin-api.js` `apiPath`): when the root
// info announces `api_paths` (./shared.js `announceApi` with `api.info.host`), every request goes
// out at `api/v1/...`, or `api/ui/...` for the endpoints only this UI uses, never at the removed
// unversioned aliases; without them at the default prefixes. The table
// is the server's (`src/api_version.rs`): checked here against both OpenAPI files
// (`openapi/server.json` public, `openapi/server-ui.json` the UI's) and against the requests the
// UI's own client sends to a mock server that knows only the versioned form.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import http from 'node:http';
import { readFileSync } from 'node:fs';
import { apiPath, setApiPaths, announcedApiPaths, sendAdmin, adminRequest, uploadImport, fetchServerBackup } from '../admin-api.js';
import { accessRequest, login, logout, fetchMine } from '../access-api.js';
import { initRequest } from '../init-api.js';
import { fetchDatabases } from '../databases.js';
import { settingsRequest } from '../settings-api.js';
import { profileRequest } from '../mcp-profile-api.js';

const read = (file) => JSON.parse(readFileSync(new URL(`../../${file}`, import.meta.url), 'utf8'));
const METHODS = ['get', 'put', 'post', 'delete'];
/** The prefixes the server announces (`api_paths` of the root info, fixture root-info.json). */
const PATHS = read('ui/tests/root-info.json').api_paths;
/** `apiPath` with the announced prefixes. */
const versioned = (method, path) => apiPath(method, path, PATHS);

test('apiPath places every endpoint as the server does, with the announced prefixes', () => {
  const apiPath = versioned;
  assert.equal(apiPath('GET', 'api/admin/databases'), 'api/v1/admin/databases');
  assert.equal(apiPath('POST', 'api/admin/import?name=a&format=gsnap'), 'api/v1/admin/import?name=a&format=gsnap');
  assert.equal(apiPath('GET', 'api/databases'), 'api/v1/databases');
  assert.equal(apiPath('POST', 'api/login'), 'api/ui/login');
  assert.equal(apiPath('POST', 'api/logout'), 'api/ui/logout');
  assert.equal(apiPath('GET', 'api/init'), 'api/ui/init');
  assert.equal(apiPath('POST', 'api/init'), 'api/ui/init');
  assert.equal(apiPath('GET', 'api/admin/databases/a%20b/settings'), 'api/ui/admin/databases/a%20b/settings');
  assert.equal(apiPath('PUT', 'api/admin/databases/a/settings'), 'api/v1/admin/databases/a/settings');
  assert.equal(apiPath('GET', 'api/admin/mcp/builtin'), 'api/ui/admin/mcp/builtin');
  assert.equal(apiPath('POST', 'api/admin/mcp/preview'), 'api/ui/admin/mcp/preview');
  assert.equal(apiPath('GET', 'api/admin/mcp/profile'), 'api/v1/admin/mcp/profile');
  // The discovery endpoint, versioned paths and other paths stay.
  assert.equal(apiPath('GET', 'api/info'), 'api/info');
  assert.equal(apiPath('GET', 'api/v1/admin/databases'), 'api/v1/admin/databases');
  assert.equal(apiPath('GET', 'db/acme/api/execute'), 'db/acme/api/execute');
  assert.equal(apiPath('GET', 'openapi.json'), 'openapi.json');
  assert.equal(apiPath('GET', '/api/admin/server'), '/api/v1/admin/server');
});

test('apiPath agrees with both OpenAPI files: every described endpoint is where the table puts it', () => {
  const apiPath = versioned;
  let checked = 0;
  for (const file of ['openapi/server.json', 'openapi/server-ui.json']) {
    const spec = read(file);
    for (const [path, item] of Object.entries(spec.paths)) {
      for (const method of METHODS) {
        const op = item[method];
        if (!op || path === '/api/info' || path === '/api/v1/info' || path.endsWith('/openapi.json')) continue;
        const concrete = (p) => p.replace(/\{[^}]+\}/g, 'x').replace(/^\//, '');
        // The builders name the endpoint unversioned; the table places it at the described path.
        const builder = concrete(path).replace(/^api\/(v1|ui)\//, 'api/');
        assert.equal(apiPath(method.toUpperCase(), builder), concrete(path), `${file} ${method} ${path}`);
        checked += 1;
      }
    }
  }
  assert.ok(checked > 50, `${checked}`);
});

test('without announced prefixes the default ones apply; a malformed announcement is none', () => {
  assert.equal(apiPath('GET', 'api/admin/databases', null), 'api/admin/databases');
  assert.equal(apiPath('POST', 'api/login', null), 'api/login');
  setApiPaths({ v1: 1 });
  assert.equal(announcedApiPaths(), null);
  assert.equal(apiPath('GET', 'api/admin/databases'), 'api/v1/admin/databases');
  assert.equal(apiPath('POST', 'api/login'), 'api/ui/login');
  setApiPaths(PATHS);
  assert.deepEqual(announcedApiPaths(), { v1: '/api/v1', ui: '/api/ui' });
  assert.equal(apiPath('GET', 'api/admin/databases'), 'api/v1/admin/databases');
  // The values are joined as announced (another prefix, a relative builder path stays relative).
  assert.equal(apiPath('GET', 'api/admin/databases', { v1: '/api/v7', ui: '/api/internal/' }), 'api/v7/admin/databases');
  assert.equal(apiPath('POST', 'api/login', { v1: '/api/v7', ui: '/api/internal/' }), 'api/internal/login');
  setApiPaths(null);
});

test('the builders\' requests are all served at a versioned path', () => {
  const apiPath = versioned;
  const requests = [
    ...Object.values(adminRequest).map((build) => build('acme', 'x', 'y')),
    ...Object.values(accessRequest).map((build) => build('t')),
    ...Object.values(initRequest).map((build) => build()),
    ...Object.values(settingsRequest).map((build) => build('acme', {}, 'r')),
    ...Object.values(profileRequest).map((build) => build('acme', {}, 'r')),
  ];
  assert.ok(requests.length > 40, `${requests.length}`);
  for (const r of requests) {
    const sent = apiPath(r.method, r.path);
    assert.ok(sent === 'api/info' || /^api\/(v1|ui)\//.test(sent), `${r.method} ${r.path} -> ${sent}`);
  }
});

/** A mock server answering ONLY versioned paths (the unversioned form is 404): the URLs it saw. */
async function onlyOneForm() {
  const seen = [];
  const server = http.createServer((req, res) => {
    let body = '';
    req.on('data', (c) => { body += c; });
    req.on('end', () => {
      seen.push(`${req.method} ${req.url}`);
      const path = new URL(req.url, 'http://x').pathname;
      const versioned = /^\/api\/(v1|ui)\//.test(path);
      const ok = path === '/api/info' || versioned;
      res.writeHead(ok ? 200 : 404, { 'Content-Type': ok && path.endsWith('server-backup') ? 'application/zip' : 'application/json' });
      res.end(ok && path.endsWith('server-backup') ? 'PK' : JSON.stringify(ok ? { databases: [], aliases: [], principal: { id: 'bob', kind: 'user', admin: false } } : { error: `unknown endpoint ${path}` }));
    });
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const base = `http://127.0.0.1:${server.address().port}/`;
  return { server, base, seen };
}

/** Every client of the UI once against `base`; the mock's URLs in order. */
async function everyClient(base) {
  const options = { base, fetch: (...a) => globalThis.fetch(...a) };
  await sendAdmin(options, adminRequest.list());
  await sendAdmin(options, settingsRequest.view('acme'));
  await sendAdmin(options, settingsRequest.change('acme', { description: 'x' }));
  await sendAdmin(options, profileRequest.builtin());
  await sendAdmin(options, profileRequest.preview({}));
  await fetchDatabases(options);
  await login(options, 'token');
  await fetchMine(options);
  await logout(options);
  await fetchServerBackup({ base, withDatabases: true });
}

test('announced prefixes: the UI\'s clients call the versioned paths only', async () => {
  const { server, base, seen } = await onlyOneForm();
  setApiPaths(PATHS);
  try {
    await everyClient(base);
    assert.deepEqual(seen, [
      'GET /api/v1/admin/databases',
      'GET /api/ui/admin/databases/acme/settings',
      'PUT /api/v1/admin/databases/acme/settings',
      'GET /api/ui/admin/mcp/builtin',
      'POST /api/ui/admin/mcp/preview',
      'GET /api/v1/admin/databases',
      'POST /api/ui/login',
      'GET /api/v1/databases',
      'POST /api/ui/logout',
      'GET /api/v1/admin/server-backup?with_databases=1',
    ]);
  } finally {
    setApiPaths(null);
    server.close();
  }
});

test('no prefixes announced: the UI\'s clients call the versioned paths of the default prefixes', async () => {
  const { server, base, seen } = await onlyOneForm();
  setApiPaths(null);
  try {
    await everyClient(base);
    assert.deepEqual(seen, [
      'GET /api/v1/admin/databases',
      'GET /api/ui/admin/databases/acme/settings',
      'PUT /api/v1/admin/databases/acme/settings',
      'GET /api/ui/admin/mcp/builtin',
      'POST /api/ui/admin/mcp/preview',
      'GET /api/v1/admin/databases',
      'POST /api/ui/login',
      'GET /api/v1/databases',
      'POST /api/ui/logout',
      'GET /api/v1/admin/server-backup?with_databases=1',
    ]);
  } finally {
    server.close();
  }
});

test('every tab and the header take the prefixes from the root info', () => {
  const files = ['backups-tab.js', 'databases-tab.js', 'export-tab.js', 'import-tab.js', 'login-tab.js', 'mcp-tab.js',
    'mine-tab.js', 'models-tab.js', 'runs-tab.js', 'settings-tab.js', 'users-tab.js', 'header.js'];
  for (const file of files) {
    const text = readFileSync(new URL(`../${file}`, import.meta.url), 'utf8');
    assert.match(text, /setup\(props[^)]*\) \{\n {4}announceApi\(props\.api\);/, file);
  }
});

test('an upload goes to the versioned path, announced or by default', () => {
  const opened = [];
  class FakeXHR {
    open(method, url) { opened.push(`${method} ${url}`); }
    setRequestHeader() {}
    send() {}
  }
  setApiPaths(PATHS);
  uploadImport({ base: 'http://h/', XHR: FakeXHR }, { path: 'api/admin/import?name=a', size: 1 }, 'x');
  setApiPaths(null);
  uploadImport({ base: 'http://h/', XHR: FakeXHR }, { path: 'api/admin/import?name=a', size: 1 }, 'x');
  assert.deepEqual(opened, ['POST http://h/api/v1/admin/import?name=a', 'POST http://h/api/v1/admin/import?name=a']);
});
