// Node tests of the database list model (ui/databases.js): the rows of `GET api/admin/databases`
// (moved with the list from the engine's playground, same assertions), its fetch with the host's
// headers against a mock server (node:http on port 0), the host headers, and the root info a
// profile module gets from the playground (`hostInfo`).
// Run: node --test crates/graphersal-server/ui/tests/*.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import http from 'node:http';
import {
  databaseHref, databaseRows, fetchDatabases, hostInfo, anyLoading, hostHeaders, DATABASE_STATES,
} from '../databases.js';

const DATABASES = {
  databases: [
    { name: 'zeta', state: 'failed', kind: 'plain', read_only: false, description: '', reason: 'bad file' },
    { name: 'acme', state: 'loaded', kind: 'plain', read_only: false, description: 'CRM' },
    { name: 'base', state: 'unloaded', kind: 'base', read_only: true, description: 'shared base' },
    { name: 'live', state: 'loaded', kind: 'plain', read_only: false, description: '', alias_of: 'acme' },
    { name: 'docs', state: 'needs-model', kind: 'plain', read_only: false, description: '' },
    { name: 'next', state: 'loading', kind: 'layer', read_only: false, description: '' },
    { name: 'future', state: 'hibernating', kind: 'plain' },
    { state: 'loaded' },
    'nonsense',
  ],
};

test('databaseHref: the page of a database relative to the server root', () => {
  assert.equal(databaseHref('acme'), 'db/acme/');
  assert.equal(databaseHref('a b/c'), 'db/a%20b%2Fc/');
});

test('databaseRows: sorted rows with state words, links and tones; malformed entries counted', () => {
  const { rows, skipped } = databaseRows(DATABASES);
  assert.equal(skipped, 2);
  assert.deepEqual(rows.map((r) => r.name), ['acme', 'base', 'docs', 'future', 'live', 'next', 'zeta']);
  const by = Object.fromEntries(rows.map((r) => [r.name, r]));
  assert.equal(by.acme.href, 'db/acme/');
  assert.equal(by.acme.stateText, DATABASE_STATES.loaded);
  assert.equal(by.acme.tone, 'ok');
  assert.equal(by.base.readOnly, true);
  assert.equal(by.docs.stateText, 'needs a model');
  assert.equal(by.zeta.tone, 'danger');
  assert.equal(by.zeta.reason, 'bad file');
  assert.equal(by.live.aliasOf, 'acme');
  assert.equal(by.acme.aliasOf, null);
  assert.equal(by.future.stateText, 'hibernating', 'a state of a newer server is shown as it is');
  assert.equal(anyLoading(rows), true);
  assert.equal(anyLoading(rows.filter((r) => r.state !== 'loading')), false);
  assert.throws(() => databaseRows({}), /no database list/);
});

test('hostHeaders: the host page\'s text headers, none without the global', () => {
  assert.deepEqual(hostHeaders({}), {});
  assert.deepEqual(hostHeaders({ GRAPHERSAL_ENGINE: { headers: { Authorization: 'Bearer t', Bad: 'a\nb', N: 1 } } }), { Authorization: 'Bearer t' });
  assert.deepEqual(hostHeaders(null), {});
});

/** A mock server: the admin list, which requires the host's header. */
async function mockServer() {
  const server = http.createServer((req, res) => {
    const send = (status, body) => {
      res.writeHead(status, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify(body));
    };
    if (req.url === '/api/v1/admin/databases') {
      if (req.headers.authorization !== 'Bearer t') return send(401, { detail: 'a token is required', help: 'send it' });
      return send(200, DATABASES);
    }
    return send(404, { detail: 'not found' });
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  return { server, base: `http://127.0.0.1:${server.address().port}/` };
}

test('fetchDatabases against a mock server, with the host headers', async () => {
  const { server, base } = await mockServer();
  try {
    const { rows } = await fetchDatabases({ base, fetch: globalThis.fetch, headers: { Authorization: 'Bearer t' } });
    assert.equal(rows.length, 7);
    assert.equal(new URL(rows[0].href, base).href, `${base}db/acme/`);
    await assert.rejects(fetchDatabases({ base, fetch: globalThis.fetch }), (e) => /a token is required/.test(e.message) && e.help === 'send it');
  } finally {
    server.close();
  }
});

test('hostInfo: the root info from api.info.host, {} when the playground passes none', () => {
  const host = { server: 'graphersal-server', upload_bytes: 1024, mcp: null };
  assert.equal(hostInfo({ info: { host } }).upload_bytes, 1024);
  assert.deepEqual(hostInfo({ info: { host: null } }), {});
  assert.deepEqual(hostInfo({ info: {} }), {});
  assert.deepEqual(hostInfo(undefined), {});
});

test('sizes: on disk and in memory, human-readable with the exact bytes in the tooltip', async () => {
  const { exactBytes } = await import('../admin-api.js');
  const { diskTitle, memoryText, memoryTitle } = await import('../databases.js');
  assert.equal(exactBytes(0), '0 bytes');
  assert.equal(exactBytes(1), '1 byte');
  assert.equal(exactBytes(1572864), '1,572,864 bytes');
  assert.equal(exactBytes(null), '');
  const { rows } = databaseRows({
    databases: [
      { name: 'acme', state: 'loaded', kind: 'plain', size_bytes: 9728, memory_bytes: 1572864 },
      { name: 'idle', state: 'unloaded', kind: 'plain', size_bytes: 100, memory_bytes: null },
      { name: 'l1', state: 'loaded', kind: 'layer', base: 'prod', size_bytes: 50, memory_bytes: 2048, shared_memory_bytes: 4096 },
      { name: 'old', state: 'loaded', kind: 'plain', size_bytes: 1 },
    ],
  });
  const by = Object.fromEntries(rows.map((r) => [r.name, r]));
  assert.equal(by.acme.memoryReported, true);
  assert.equal(by.idle.memoryReported, true, 'null is still a reported field');
  assert.equal(by.old.memoryReported, false, 'an older server sends no memory');
  assert.equal(memoryText(by.acme), '1.5 MB');
  assert.match(memoryTitle(by.acme), /^1,572,864 bytes: the graph's data/);
  assert.equal(memoryText(by.idle), '', 'not loaded: no memory');
  assert.equal(memoryTitle(by.idle), '');
  assert.equal(by.l1.sharedMemoryBytes, 4096);
  assert.match(memoryTitle(by.l1), /^2,048 bytes: this layer's own changes; its base "prod" takes 4\.0 KB \(4,096 bytes\)/);
  assert.match(diskTitle(by.acme), /^9,728 bytes in the database's directory/);
});

test('sizes: the On disk and In memory columns sort numerically, unloaded last', async () => {
  const { sortRows } = await import('../sort.js');
  const { SIZE_COLUMNS } = await import('../databases.js');
  const { rows } = databaseRows({
    databases: [
      { name: 'a', state: 'loaded', size_bytes: 1048576, memory_bytes: 10 },
      { name: 'b', state: 'unloaded', size_bytes: 9, memory_bytes: null },
      { name: 'c', state: 'loaded', size_bytes: 2048, memory_bytes: 1048576 },
      { name: 'd', state: 'loaded', size_bytes: 100, memory_bytes: 900 },
    ],
  });
  const names = (key, dir) => sortRows(rows, { key, dir }, SIZE_COLUMNS).map((r) => r.name);
  assert.deepEqual(names('size', 'asc'), ['b', 'd', 'c', 'a']);
  assert.deepEqual(names('size', 'desc'), ['a', 'c', 'd', 'b']);
  assert.deepEqual(names('memory', 'asc'), ['a', 'd', 'c', 'b']);
  assert.deepEqual(names('memory', 'desc'), ['c', 'd', 'a', 'b'], 'not loaded: last both ways');
});

test('memoryRows: the server memory summary on one line, free under the limit or on the machine', async () => {
  const { memoryRows } = await import('../databases.js');
  assert.deepEqual(memoryRows({}), []);
  assert.deepEqual(memoryRows(null), []);
  const GiB = 1024 ** 3;
  const rows = memoryRows({
    memory: {
      process_bytes: 150 * 1024 * 1024, live_bytes: null, databases_bytes: 2 * 1024 * 1024,
      models_bytes: 0, models: [],
      machine_total_bytes: 16 * GiB, machine_available_bytes: 8 * GiB,
      limit_bytes: 12 * GiB, limit_source: 'physical', configured_limit: null, headroom_bytes: null,
      available_bytes: 12 * GiB, free_bytes: 12 * GiB - 150 * 1024 * 1024, free_basis: 'limit',
    },
  });
  assert.deepEqual(rows.map((r) => r.key), ['process', 'databases', 'models', 'limit', 'machine']);
  const by = Object.fromEntries(rows.map((r) => [r.key, r]));
  assert.equal(by.process.text, '150 MB');
  assert.match(by.process.title, /^157,286,400 bytes: the resident memory/);
  assert.equal(by.databases.text, '2.0 MB');
  assert.match(by.databases.title, /embedding models not included$/);
  assert.equal(by.models.text, 'none');
  assert.equal(by.machine.text, '8.0 GB of 16 GB available');
  assert.match(by.limit.text, /^12 GB · [\d.]+ GB free$/);
  assert.match(by.limit.title, /\(80 % of the machine's memory\)/);
  assert.match(by.limit.title, /Free [\d,]+ bytes: the limit minus/);
  assert.match(by.limit.title, /memory_limit not set \("auto"\)\.$/);

  const none = Object.fromEntries(memoryRows({
    memory: {
      process_bytes: null, databases_bytes: 0, machine_total_bytes: null, machine_available_bytes: 4096,
      limit_bytes: null, limit_source: 'none', configured_limit: 'none', headroom_bytes: 1024,
      free_bytes: 4096, free_basis: 'machine',
    },
  }).map((r) => [r.key, r]));
  assert.equal(none.process.text, 'unknown');
  assert.match(none.process.title, /not known on this platform/);
  assert.equal(none.models, undefined, 'an older server sends no modelsBytes');
  assert.equal(none.machine.text, '4.0 KB of unknown available');
  assert.match(none.machine.title, /no limit is set, so this is what is free$/);
  assert.equal(none.limit.text, 'none');
  assert.match(none.limit.title, /memory_limit = "none", memory_headroom = 1024\.$/);
  const configured = memoryRows({ memory: { configured_limit: 8589934592, limit_bytes: 8589934592, limit_source: 'configured', free_bytes: GiB, free_basis: 'limit' } })
    .find((r) => r.key === 'limit');
  assert.equal(configured.text, '8.0 GB · 1.0 GB free');
  assert.match(configured.title, /^8,589,934,592 bytes \(set in server\.toml\)/);
});

test('memoryRows: the loaded embedding models, each named in the title', async () => {
  const { memoryRows } = await import('../databases.js');
  const models = memoryRows({
    memory: {
      process_bytes: 1024, databases_bytes: 0, models_bytes: 3 * 1024 * 1024,
      models: [
        { model: 'minishlab/a', bytes: 2 * 1024 * 1024, exact: true },
        { model: 'minishlab/b', bytes: 1024 * 1024, exact: false },
      ],
    },
  }).find((r) => r.key === 'models');
  assert.equal(models.text, '3.0 MB');
  assert.match(models.title, /^3,145,728 bytes: the embedding models loaded in the process, each once/);
  assert.match(models.title, /\nminishlab\/a: 2\.0 MB\nminishlab\/b: 1\.0 MB \(estimated\)$/);
});

test('memoryRows: free is capped by what the machine has available', async () => {
  const { memoryRows } = await import('../databases.js');
  const limit = memoryRows({
    memory: {
      process_bytes: 1024, databases_bytes: 0, machine_total_bytes: 8192, machine_available_bytes: 2048,
      limit_bytes: 6144, limit_source: 'configured', configured_limit: 6144, headroom_bytes: null,
      free_bytes: 2048, free_basis: 'machine-below-limit',
    },
  }).find((r) => r.key === 'limit');
  assert.equal(limit.text, '6.0 KB · 2.0 KB free (machine)');
  assert.match(limit.title, /Free 2,048 bytes: the machine's available memory, less than the limit/);
});
