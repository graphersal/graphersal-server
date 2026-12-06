// An alias row's menu in the Databases tab: Load / Unload of the database it names (the same
// rules as the database's own row, `aliasTargetActions`), "Go to" that database's row (also the
// database name shown beside the alias), and none of the other database actions.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { aliasTargetActions, rowActions } from '../admin-api.js';

const db = (name, state, extra = {}) => ({ name, state, kind: 'plain', role: 'normal', readOnly: false, autoLoad: false, ...extra });
const aliasOf = (name, target, rows) => {
  const real = rows.find((r) => r.name === target);
  return { ...(real || {}), name, aliasOf: target };
};

test('the alias load/unload actions equal the database row\'s in every state', () => {
  const rows = [
    db('loaded', 'loaded'), db('unloaded', 'unloaded'), db('loading', 'loading'),
    db('failed', 'failed'), db('broken', 'failed', { kind: undefined }), db('frozen', 'unloaded', { role: 'base', readOnly: true }),
    db('damaged', 'maintenance'), db('waiting', 'needs-model'),
  ];
  for (const target of rows) {
    const all = [...rows, aliasOf('cur', target.name, rows)];
    const alias = all[all.length - 1];
    for (const busy of [false, true]) {
      const got = aliasTargetActions(alias, all, { busyOf: (n) => busy && n === target.name });
      const own = rowActions(target, { busy });
      assert.equal(got.target, target, target.name);
      assert.deepEqual(got.load, own.load, `${target.name} load busy=${busy}`);
      assert.deepEqual(got.unload, own.unload, `${target.name} unload busy=${busy}`);
    }
  }
  // Only the database's busy state counts: an action on the alias itself does not.
  const all = [db('a', 'unloaded'), aliasOf('cur', 'a', [db('a', 'unloaded')])];
  assert.equal(aliasTargetActions(all[1], all, { busyOf: (n) => n === 'cur' }).load.enabled, true);
  // The alias row's own actions stay off (rowActions of an alias row).
  assert.equal(rowActions(all[1]).load.enabled, false);
});

test('a database row that is not in the list leaves both disabled, with a reason', () => {
  const alias = { name: 'cur', aliasOf: 'gone', state: 'loaded' };
  const got = aliasTargetActions(alias, [alias, { name: 'gone', aliasOf: 'x' }]);
  assert.equal(got.target, null);
  assert.equal(got.load.enabled, false);
  assert.equal(got.unload.enabled, false);
  assert.match(got.load.title, /gone/);
  assert.equal(aliasTargetActions({ name: 'a' }, []).load.enabled, false);
});

const tab = readFileSync(new URL('../databases-tab.js', import.meta.url), 'utf8');
const aliasMenu = tab.slice(tab.indexOf('function aliasItems(row)'), tab.indexOf('const rowItems'));

test('the alias menu: load, unload, go to, then the alias actions; no other database action', () => {
  const keys = [...aliasMenu.matchAll(/key: '([^']+)'/g)].map((m) => m[1]);
  assert.deepEqual(keys, ['loadTarget', 'unloadTarget', 'goTo', 'sep-target', 'settings', 'point', 'rename', 'sep-api', 'openapi', 'sep-remove', 'remove']);
  for (const piece of ['text: `Load "${db}"`', 'text: `Unload "${db}"…`', 'text: `Go to "${db}"`', 'loadDb(t.target)', 'unloadDb(t.target)', 'goToDatabase(db)', 'aliasTargetActions(row, list.rows, { busyOf: (name) => busy[name] })']) {
    assert.ok(aliasMenu.includes(piece), piece);
  }
  for (const key of ['delete', 'clone', 'promote', 'backups', 'export', 'verify', 'repair', 'readOnly', 'autoLoad', 'runs', 'resetLayer', 'default_model', 'attachModel']) {
    assert.ok(!keys.includes(key), key);
  }
});

test('go to: rows found by data-db, scrolled into view (reduced motion honoured), highlighted, focused', () => {
  assert.ok(tab.includes(':data-db="row.name"'), 'rows carry their name');
  assert.ok(tab.includes('tr[data-db="${quoted}"]:not(.alias-row)'), 'the database row, never the alias row');
  assert.ok(tab.includes("scrollIntoView({ block: 'center', behavior: reduced ? 'auto' : 'smooth' })"));
  assert.ok(tab.includes("matchMedia('(prefers-reduced-motion: reduce)')"));
  assert.ok(tab.includes("const ROW_FLASH = 'srv-row-flash'") && tab.includes('const ROW_FLASH_MS = 2500'));
  assert.ok(tab.includes('tr.classList.remove(ROW_FLASH);') && tab.includes('void tr.offsetWidth;'), 'a repeated go-to restarts it');
  assert.ok(tab.includes("tr.querySelector('[data-menu-button]')") && tab.includes('button.focus({ preventScroll: true })'));
  assert.ok(/notify\(\{ tone: 'warn', text: `The database "\$\{name\}" is not in the table\.`/.test(tab), 'a missing row is a warn toast');
  // The database name beside an alias (and in the Aliases table) goes there too.
  assert.ok(tab.includes('@click.prevent="goToDatabase(row.aliasOf)"'));
  assert.ok(tab.includes('@click.prevent="goToDatabase(a.target)"'));
  const css = readFileSync(new URL('../server-ui.css', import.meta.url), 'utf8');
  assert.match(css, /tr\.srv-row-flash > td \{ animation: srv-row-flash 2\.5s/);
  assert.match(css, /@keyframes srv-row-flash/);
  assert.match(css, /prefers-reduced-motion: reduce\) \{\s*\.srv-table tr\.srv-row-flash > td \{ animation: none/);
  assert.match(css, /var\(--accent\)/);
});
