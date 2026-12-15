// Node tests of the MCP tab's model (ui/mcp-api.js, round 3 B6): the requests (with the
// revision as If-Match), the status, the per-database rows, the usage tables, how to connect,
// and a round against a stateful mock of `/api/v1/admin/mcp` (node:http on port 0, shaped after
// book/src/reference/admin_api.md "MCP"): switch off, hide a database, make it read-only, a stale revision
// refused (409) and read again.
// Run: node --test crates/graphersal-server/ui/tests/*.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import http from 'node:http';
import { readFileSync } from 'node:fs';
import {
  mcpRequest, createMcp, statusOf, mcpRows, usageOf, usageText, connectInfo, exposedTitle,
  readOnlyTitle, readOnlyCell, READ_ONLY_REASONS, TOKEN_PLACEHOLDER, MCP_ROW_KINDS, MCP_OFF_CONFIRM,
} from '../mcp-api.js';
import { isConflict, refusalNotice } from '../admin-api.js';

test('requests: the state, the global switch and a name, each change with its revision', () => {
  assert.deepEqual(mcpRequest.state(), { method: 'GET', path: 'api/admin/mcp' });
  assert.deepEqual(mcpRequest.setEnabled(false), { method: 'PUT', path: 'api/admin/mcp', body: { enabled: false } });
  assert.deepEqual(mcpRequest.setEnabled(1, 'r1'), { method: 'PUT', path: 'api/admin/mcp', body: { enabled: true }, ifMatch: 'r1' });
  assert.deepEqual(mcpRequest.setName('a b', { exposed: false }, 'r2'), {
    method: 'PUT', path: 'api/admin/mcp/databases/a%20b', body: { exposed: false }, ifMatch: 'r2',
  });
  assert.deepEqual(mcpRequest.setName('acme', { readOnly: true, other: 1 }).body, { read_only: true });
});

test('status: on, switched off, or no endpoint because server.toml turns MCP off', () => {
  assert.equal(statusOf({ enabled: true, endpoint_built: true }).tone, 'ok');
  const off = statusOf({ enabled: false, endpoint_built: true });
  assert.equal(off.text, 'MCP is switched off');
  assert.match(off.help, /503/);
  assert.match(off.help, /kept/);
  const none = statusOf({ enabled: true, endpoint_built: false });
  assert.equal(none.text, 'MCP is off in server.toml');
  assert.match(none.help, /restart/);
});

test('rows: databases, aliases with their target, names left by deleted databases; titles', () => {
  const rows = mcpRows({ databases: [
    { name: 'acme', kind: 'database', exposed: true, read_only: false, effective_exposed: true, effective_read_only: true, sessions: 2, calls: 5, errors: 1 },
    { name: 'prod', kind: 'alias', target: 'acme', exposed: true, read_only: true, effective_exposed: false, effective_read_only: true },
    { name: 'gone', kind: 'missing', exposed: false, read_only: false },
    { kind: 'database' },
    null,
  ] });
  assert.deepEqual(MCP_ROW_KINDS, ['database', 'alias', 'missing']);
  assert.deepEqual(rows.map((r) => r.nameText), ['acme', 'prod → acme', 'gone (no such database)']);
  assert.equal(rows[0].sessions, 2);
  assert.equal(rows[1].sessions, 0, 'a missing count is 0');
  assert.equal(rows[2].exposed, false);
  assert.match(exposedTitle(rows[2]), /Hidden from MCP/);
  assert.match(exposedTitle(rows[1]), /its database acme is hidden/);
  assert.match(exposedTitle(rows[0]), /Offered/);
  assert.match(readOnlyTitle(rows[1]), /only read it/);
  assert.match(readOnlyTitle(rows[0]), /read-only for MCP anyway/i);
  assert.deepEqual(mcpRows({}), []);
});

test('usage: sessions, tool calls, users and the recent errors; null offline', () => {
  assert.equal(usageOf({ usage: null }), null);
  assert.equal(usageText(null), 'The statistics exist only while the server runs.');
  const usage = usageOf({ usage: {
    started_at: new Date(1).toISOString(),
    sessions: { open: 1, by_user: [{ user: 'bob', sessions: 1 }], by_database: [], without_database: 0 },
    calls: { total: 3, errors: 1, refused: 0 },
    tools: [{ tool: 'gql', calls: 2, errors: 0 }, { tool: 'use_graph', calls: 1, errors: 1 }],
    users: [{ user: 'bob', calls: 3, errors: 1 }],
    recent_errors: [{ at: new Date(Date.UTC(2026, 10, 26, 12, 0, 0)).toISOString(), tool: 'use_graph', user: 'bob', database: 'zz', message: "no database or alias 'zz'" }],
    recent_errors_max: 50,
  } });
  assert.deepEqual(usage.tools.map((t) => [t.name, t.calls]), [['gql', 2], ['use_graph', 1]]);
  assert.deepEqual(usage.sessionsByUser, [{ name: 'bob', sessions: 1 }]);
  assert.equal(usage.recentErrors[0].time, '2026-11-26 12:00:00 UTC');
  assert.equal(usage.recentErrors[0].database, 'zz');
  assert.equal(usageText(usage), '1 open session, 3 tool calls (1 error, 0 requests refused while off) since the server started');
});

test('connect: the endpoint URL and the claude mcp add command with a placeholder token', () => {
  const info = connectInfo('http://127.0.0.1:8484/', '/mcp');
  assert.equal(info.url, 'http://127.0.0.1:8484/mcp');
  assert.equal(info.command, `claude mcp add --transport http --header "Authorization: Bearer ${TOKEN_PLACEHOLDER}" graphersal http://127.0.0.1:8484/mcp`);
  assert.ok(info.database('acme').endsWith(' acme http://127.0.0.1:8484/db/acme/mcp'));
  assert.equal(connectInfo('https://db.example.com/proxy').url, 'https://db.example.com/proxy/mcp');
});

test('connect: the anonymous command has no token and no header, for a copy and paste', () => {
  const info = connectInfo('http://127.0.0.1:8484/', '/mcp');
  assert.equal(info.anonymousCommand, 'claude mcp add --transport http graphersal http://127.0.0.1:8484/mcp');
  assert.ok(!info.anonymousCommand.includes('Authorization') && !info.anonymousCommand.includes(TOKEN_PLACEHOLDER));
});

/** A stateful mock of the MCP routes (acme and the alias prod). */
async function mockServer() {
  const state = { enabled: true, names: {}, n: 0 };
  const revision = () => `rev${state.n}`;
  const answer = () => ({
    enabled: state.enabled, endpoint_built: true, serving: state.enabled, online: true, endpoint: '/mcp',
    revision: revision(),
    databases: [['acme', 'database', null], ['prod', 'alias', 'acme']].map(([name, kind, target]) => {
      const own = state.names[name] || { exposed: true, read_only: false };
      return { name, kind, target, ...own, effective_exposed: own.exposed, effective_read_only: own.read_only, sessions: 0, calls: 0, errors: 0 };
    }),
    usage: { sessions: { open: 0, by_user: [] }, calls: { total: 0, errors: 0, refused: 0 }, tools: [], users: [], recent_errors: [] },
  });
  const log = [];
  const server = http.createServer((req, res) => {
    let body = '';
    req.on('data', (c) => { body += c; });
    req.on('end', () => {
      const send = (status, value) => {
        res.writeHead(status, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify(value));
      };
      const url = new URL(req.url, 'http://x');
      log.push({ method: req.method, path: url.pathname, ifMatch: req.headers['if-match'] || '' });
      if (req.method === 'GET' && url.pathname === '/api/v1/admin/mcp') return send(200, answer());
      if (req.method !== 'PUT') return send(405, { detail: 'method' });
      const expected = (req.headers['if-match'] || '').replace(/"/g, '');
      if (expected && expected !== revision()) {
        return send(412, { detail: 'the MCP settings changed', help: 'changed by someone else: reload', details: { revision: revision() } });
      }
      const parsed = JSON.parse(body || '{}');
      if (url.pathname === '/api/v1/admin/mcp') {
        state.enabled = parsed.enabled;
      } else {
        const name = decodeURIComponent(url.pathname.split('/').pop());
        const own = state.names[name] || { exposed: true, read_only: false };
        if (typeof parsed.exposed === 'boolean') own.exposed = parsed.exposed;
        if (typeof parsed.read_only === 'boolean') own.read_only = parsed.read_only;
        state.names[name] = own;
      }
      state.n++;
      return send(200, answer());
    });
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  return {
    base: `http://127.0.0.1:${server.address().port}/`,
    log,
    close: () => new Promise((resolve) => server.close(resolve)),
  };
}

test('a round against the mock: off and on, hide, read-only, a stale revision refused and read again', async () => {
  const srv = await mockServer();
  try {
    const mcp = createMcp({ base: srv.base, fetch });
    let state = await mcp.state();
    assert.equal(statusOf(state).tone, 'ok');
    const first = state.revision;
    state = await mcp.setEnabled(false, first);
    assert.equal(statusOf(state).text, 'MCP is switched off');
    // Another browser's change based on the old revision: refused, a warning that reads again.
    await assert.rejects(mcp.setName('acme', { exposed: false }, first), (err) => {
      assert.ok(isConflict(err));
      assert.equal(refusalNotice(err).tone, 'warn');
      return true;
    });
    state = await mcp.state();
    state = await mcp.setName('acme', { exposed: false }, state.revision);
    state = await mcp.setName('prod', { readOnly: true }, state.revision);
    const rows = mcpRows(state);
    assert.equal(rows.find((r) => r.name === 'acme').exposed, false);
    assert.equal(rows.find((r) => r.name === 'prod').readOnly, true);
    state = await mcp.setEnabled(true, state.revision);
    assert.equal(state.enabled, true);
    assert.deepEqual(srv.log.filter((e) => e.method === 'PUT').map((e) => e.ifMatch), ['"rev0"', '"rev0"', '"rev1"', '"rev2"', '"rev3"']);
  } finally {
    await srv.close();
  }
});

test('the tab: reads its state on every visit, sorts every table, sends the revision', () => {
  const src = readFileSync(new URL('../mcp-tab.js', import.meta.url), 'utf8');
  assert.ok(src.includes('useFreshData(refresh)'), 'fresh on every visit');
  assert.ok(src.includes('s.revision'), 'changes carry the revision');
  for (const id of ['data-mcp-switch', 'data-mcp-exposed', 'data-mcp-read-only', 'data-mcp-status']) {
    assert.ok(src.includes(id), id);
  }
  const profile = JSON.parse(readFileSync(new URL('../profile.json', import.meta.url), 'utf8'));
  assert.deepEqual(profile.tabs.find((t) => t.id === 'mcp'), { id: 'mcp', title: 'MCP', module: 'mcp-tab.js' });
});

test('the switch-off question says exactly what happens to connected agents', () => {
  // The router answers every MCP request 503 while off and leaves the session table alone, so
  // a connected agent continues with the same session id and selection when MCP is on again.
  assert.match(MCP_OFF_CONFIRM, /^Switch MCP off for the whole server\?/);
  assert.match(MCP_OFF_CONFIRM, /every MCP request is refused with 503, also the requests of agents that are connected now/);
  assert.match(MCP_OFF_CONFIRM, /sessions are not ended/);
  assert.match(MCP_OFF_CONFIRM, /continue with the same session id and the same selected database, without connecting again/);
  assert.ok(!/are kept\b/.test(MCP_OFF_CONFIRM), 'no ambiguous "kept"');
  const src = readFileSync(new URL('../mcp-tab.js', import.meta.url), 'utf8');
  assert.ok(src.includes('window.confirm(MCP_OFF_CONFIRM)'));
  const off = statusOf({ enabled: false, endpoint_built: true });
  assert.match(off.help, /also to the agents connected before/);
});

test('read-only cell: a base (or a read-only database) shows checked and locked, with the reason', () => {
  const [base, flagged, alias, own, plain, ownOnBase, odd] = mcpRows({ databases: [
    { name: 'products', kind: 'database', read_only: false, effective_read_only: true, read_only_reason: 'base' },
    { name: 'frozen', kind: 'database', read_only: false, effective_read_only: true, read_only_reason: 'flag' },
    { name: 'cur', kind: 'alias', target: 'acme', read_only: false, effective_read_only: true, read_only_reason: 'database' },
    { name: 'acme', kind: 'database', read_only: true, effective_read_only: true, read_only_reason: null },
    { name: 'w', kind: 'database', read_only: false, effective_read_only: false, read_only_reason: null },
    { name: 'b2', kind: 'database', read_only: true, effective_read_only: true, read_only_reason: 'base' },
    { name: 'x', kind: 'database', read_only: false, effective_read_only: false, read_only_reason: 'nonsense' },
  ] });
  assert.deepEqual(readOnlyCell(base), { checked: true, disabled: true, text: 'yes' });
  assert.equal(readOnlyTitle(base), READ_ONLY_REASONS.base);
  assert.match(readOnlyTitle(base), /a base is always read-only/i);
  assert.deepEqual(readOnlyCell(flagged), { checked: true, disabled: true, text: 'yes' });
  assert.match(readOnlyTitle(flagged), /Read-only flag/);
  assert.deepEqual(readOnlyCell(alias), { checked: true, disabled: true, text: 'yes' });
  assert.deepEqual(readOnlyCell(own), { checked: true, disabled: false, text: 'yes' });
  assert.deepEqual(readOnlyCell(plain), { checked: false, disabled: false, text: 'no' });
  // An own setting on a base can still be cleared; the title says both.
  assert.deepEqual(readOnlyCell(ownOnBase), { checked: true, disabled: false, text: 'yes' });
  assert.match(readOnlyTitle(ownOnBase), /own setting.*base is always/s);
  assert.equal(odd.readOnlyReason, '', 'an unknown reason is ignored');
  // Never "yes" beside an unchecked box.
  for (const r of [base, flagged, alias, own, plain, ownOnBase, odd]) {
    const c = readOnlyCell(r);
    assert.equal(c.text === 'yes', c.checked, r.name);
  }
});
