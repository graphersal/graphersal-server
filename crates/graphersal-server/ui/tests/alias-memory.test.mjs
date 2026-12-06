// Node tests: an alias row of the database list (ui/databases.js) shows no "On disk" and no "In
// memory" figure (an alias is only a name: the figures belong to its database's row), its
// tooltips name the database, it sorts as no value, and the memory summary of `GET
// api/admin/server` (`memoryRows`) is taken as the server sends it (the server counts loaded
// databases, never aliases).
// Run: node --test crates/graphersal-server/ui/tests/*.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  databaseRows, diskText, diskTitle, memoryText, memoryTitle, memoryRows, SIZE_COLUMNS,
} from '../databases.js';
import { sortRows } from '../sort.js';

// As the server sends it: an alias row carries its database's fields, sizes included.
const LISTING = {
  databases: [
    { name: 'acme', state: 'loaded', kind: 'plain', size_bytes: 9728, memory_bytes: 1572864 },
    { name: 'cur', state: 'loaded', kind: 'plain', alias_of: 'acme', size_bytes: 9728, memory_bytes: 1572864 },
    { name: 'idle', state: 'unloaded', kind: 'plain', size_bytes: 100, memory_bytes: null },
    { name: 'l1', state: 'loaded', kind: 'layer', base: 'prod', size_bytes: 50, memory_bytes: 2048, shared_memory_bytes: 4096 },
    { name: 'top', state: 'loaded', kind: 'layer', base: 'prod', alias_of: 'l1', size_bytes: 50, memory_bytes: 2048, shared_memory_bytes: 4096 },
  ],
  aliases: { cur: 'acme', top: 'l1' },
};
const rows = databaseRows(LISTING).rows;
const by = Object.fromEntries(rows.map((r) => [r.name, r]));

test('an alias row shows no memory and no disk figure; its tooltips name its database', () => {
  assert.equal(memoryText(by.acme), '1.5 MB');
  assert.equal(diskText(by.acme), '9.5 KB');
  assert.equal(memoryText(by.cur), '');
  assert.equal(diskText(by.cur), '');
  assert.equal(memoryTitle(by.cur), 'An alias of "acme": its memory is shown once, on the row of "acme"');
  assert.equal(diskTitle(by.cur), 'An alias of "acme": its disk use is shown once, on the row of "acme"');
  assert.equal(memoryText(by.top), '', 'an alias of a layer: no own or shared figure');
  assert.doesNotMatch(memoryTitle(by.top), /bytes/);
  assert.match(memoryTitle(by.top), /alias of "l1"/);
  assert.equal(diskText(by.idle), '100 B');
  assert.equal(memoryText(by.idle), '');
});

test('alias rows sort as no value in both size columns, last both ways', () => {
  const names = (key, dir) => sortRows(rows, { key, dir }, SIZE_COLUMNS).map((r) => r.name);
  for (const dir of ['asc', 'desc']) {
    const mem = names('memory', dir);
    assert.deepEqual(mem.slice(0, 2), dir === 'asc' ? ['l1', 'acme'] : ['acme', 'l1']);
    assert.deepEqual(new Set(mem.slice(2)), new Set(['cur', 'idle', 'top']));
    const size = names('size', dir);
    assert.deepEqual(size.slice(0, 3), dir === 'asc' ? ['l1', 'idle', 'acme'] : ['acme', 'idle', 'l1']);
    assert.deepEqual(new Set(size.slice(3)), new Set(['cur', 'top']));
  }
});

test('the figures of the visible rows add up to each database once', () => {
  const memory = rows.map((r) => SIZE_COLUMNS.memory.value(r)).filter((v) => v !== null);
  assert.equal(memory.reduce((a, b) => a + b, 0), 1572864 + 2048);
  const disk = rows.map((r) => SIZE_COLUMNS.size.value(r)).filter((v) => v !== null);
  assert.equal(disk.reduce((a, b) => a + b, 0), 9728 + 100 + 50);
});

test('the memory summary is the server\'s figure, not a sum over rows', () => {
  const summary = memoryRows({ memory: { process_bytes: 8 << 20, databases_bytes: 1574912, models_bytes: 0 } });
  assert.equal(summary.find((m) => m.key === 'databases').text, '1.5 MB');
});

test('the tab shows the size cells through diskText/memoryText and ignores alias rows for the columns', () => {
  const tab = readFileSync(new URL('../databases-tab.js', import.meta.url), 'utf8');
  assert.ok(tab.includes('{{ diskText(row) }}'), 'On disk cell');
  assert.ok(tab.includes('{{ memoryText(row) }}'), 'In memory cell');
  assert.ok(!tab.includes('bytesText(row.sizeBytes)'), 'no raw size of a row');
  assert.ok(tab.includes('!r.aliasOf && r.sizeBytes !== null'), 'showSize leaves alias rows out');
  assert.ok(tab.includes('!r.aliasOf && (r.memoryReported'), 'showMemory leaves alias rows out');
});
