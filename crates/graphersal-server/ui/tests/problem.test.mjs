// The UI reads the server's errors as RFC 9457 problem documents (`title`, `detail`, `code`,
// `help`, `details.*`; book/src/reference/errors.md): AdminError, the stale-revision 412 and
// the 503 of a database that is still loading.
import test from 'node:test';
import assert from 'node:assert/strict';
import {
  AdminError, parseAdminError, isConflict, refusalNotice, CONFLICT_RELOADED, instantMs, instantText,
} from '../admin-api.js';

const problem = (status, code, title, detail, extra = {}) => JSON.stringify({
  type: `https://server.graphersal.dev/docs/reference/errors.html#${String(code).padStart(4, '0')}`,
  title, status, detail, code, retryable: false, ...extra,
});

test('detail is the message, help and code are kept, title is the fallback', () => {
  const e = parseAdminError(404, problem(404, 7501, 'Database not found', "no database or alias 'x' on this server", { help: 'GET /api/v1/databases lists them' }));
  assert.ok(e instanceof AdminError);
  assert.equal(e.message, "no database or alias 'x' on this server");
  assert.equal(e.help, 'GET /api/v1/databases lists them');
  assert.equal(e.code, 7501);
  assert.equal(e.status, 404);
  assert.equal(e.revision, '');
  assert.equal(parseAdminError(500, JSON.stringify({ title: 'Internal error', status: 500, code: 1 })).message, 'Internal error');
});

test('a body that is no problem document names the status', () => {
  assert.equal(parseAdminError(502, '<html>bad gateway</html>').message, 'HTTP 502');
  assert.equal(parseAdminError(500, '').message, 'HTTP 500');
  assert.equal(parseAdminError(500, '{"error": "old shape"}').message, 'HTTP 500');
  assert.equal(parseAdminError(500, '').code, 0);
});

test('412 with details.revision is a stale change; 409 and 412 without a revision are not', () => {
  const stale = parseAdminError(412, problem(412, 5009, 'Revision mismatch', 'changed by someone else', { details: { revision: 'r7' } }));
  assert.equal(stale.revision, 'r7');
  assert.equal(stale.code, 5009);
  assert.equal(isConflict(stale), true);
  const notice = refusalNotice(stale);
  assert.equal(notice.tone, 'warn');
  assert.match(notice.help, new RegExp(CONFLICT_RELOADED.slice(0, 20)));
  assert.equal(isConflict(parseAdminError(409, problem(409, 7507, 'Database busy', 'loaded', { details: { revision: 'r7' } }))), false, '409 is a refusal now');
  assert.equal(isConflict(parseAdminError(412, problem(412, 5009, 'Revision mismatch', 'x'))), false);
  assert.equal(refusalNotice(parseAdminError(409, problem(409, 7507, 'Database busy', 'loaded'))).tone, 'error');
});

test('details.state of a loading database (503) and details.login of a 401', () => {
  const loading = parseAdminError(503, problem(503, 7002, 'Loading', "'acme' is loading", { retryable: true, details: { state: 'loading' } }));
  assert.equal(loading.state, 'loading');
  assert.equal(loading.status, 503);
  const login = parseAdminError(401, problem(401, 2501, 'Not authenticated', 'log in first', { details: { login: '/' } }));
  assert.equal(login.login, '/');
  assert.equal(parseAdminError(401, problem(401, 2501, 'Not authenticated', 'log in first', { login: '/' })).login, '/', 'the top-level login kept for the playground');
});

test('instants are RFC 3339 text', () => {
  assert.equal(instantMs('2026-12-06T10:00:00.123Z'), Date.UTC(2026, 11, 6, 10, 0, 0, 123));
  assert.equal(instantMs('2026-12-06T10:00:00Z'), Date.UTC(2026, 11, 6, 10, 0, 0));
  assert.equal(instantMs(''), null);
  assert.equal(instantMs(null), null);
  assert.equal(instantMs('yesterday'), null);
  assert.equal(instantMs(1700000000000), null);
  assert.equal(instantText('2026-12-06T10:00:00.123Z'), '2026-12-06T10:00:00Z');
  assert.equal(instantText(undefined), '');
});
