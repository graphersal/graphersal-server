// Node tests of when the Databases tab shows the "Last unclean shutdown" banner
// (ui/admin-api.js `uncleanBannerShown`, `uncleanIdentity`, `loadUncleanDismissed`,
// `saveUncleanDismissed`) and of the template that uses them (ui/databases-tab.js): the report
// stays on the server as history, the banner shows only while it is news, and × hides that report
// for good (localStorage), while a new unclean shutdown shows again.
// Run: node --test crates/graphersal-server/ui/tests/*.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  uncleanBannerShown, uncleanIdentity, loadUncleanDismissed, saveUncleanDismissed, UNCLEAN_DISMISSED_KEY,
} from '../admin-api.js';

const STARTED = Date.UTC(2026, 11, 2, 10, 0, 0);
const OLD = {
  detected_at: new Date(STARTED - 3_600_000).toISOString(), previous_pid: 4242, databases_known: true, done: true,
  databases: [
    { name: 'acme', outcome: 'ok', state: 'loaded' },
    { name: 'beta', outcome: 'ok', state: 'unloaded' },
  ],
};
const ROWS = [{ name: 'acme', state: 'loaded' }, { name: 'beta', state: 'unloaded' }];

/** A localStorage stand-in that survives a "reload" (a new read of the same object). */
function memoryStorage() {
  const data = new Map();
  return {
    getItem: (k) => (data.has(k) ? data.get(k) : null),
    setItem: (k, v) => data.set(k, String(v)),
    removeItem: (k) => data.delete(k),
  };
}
/** A storage that refuses everything (a blocked or private window). */
const throwingStorage = {
  getItem() { throw new Error('blocked'); },
  setItem() { throw new Error('blocked'); },
  removeItem() { throw new Error('blocked'); },
};

test('an old report of an earlier run with every database ok shows no banner after a clean restart', () => {
  assert.equal(uncleanBannerShown(OLD, { serverStartedAtMs: STARTED, databases: ROWS }), false);
});

test('a report the running server found shows the banner', () => {
  const now = { ...OLD, detected_at: new Date(STARTED + 120).toISOString() };
  assert.equal(uncleanBannerShown(now, { serverStartedAtMs: STARTED, databases: ROWS }), true);
  assert.equal(uncleanBannerShown({ ...OLD, detected_at: new Date(STARTED).toISOString() }, { serverStartedAtMs: STARTED }), true);
});

test('a check still running shows the banner, even for an old report', () => {
  assert.equal(uncleanBannerShown({ ...OLD, done: false }, { serverStartedAtMs: STARTED, databases: ROWS }), true);
});

test('a damaged database still in maintenance shows the banner even for an old report', () => {
  const damaged = { ...OLD, databases: [...OLD.databases, { name: 'bad', outcome: 'damaged', state: 'maintenance' }] };
  const inMaintenance = [...ROWS, { name: 'bad', state: 'maintenance' }];
  assert.equal(uncleanBannerShown(damaged, { serverStartedAtMs: STARTED, databases: inMaintenance }), true);
  // repaired, swapped or reloaded since: no longer news
  assert.equal(uncleanBannerShown(damaged, { serverStartedAtMs: STARTED, databases: [...ROWS, { name: 'bad', state: 'loaded' }] }), false);
  // an alias row in maintenance does not count
  assert.equal(uncleanBannerShown(damaged, { serverStartedAtMs: STARTED, databases: [...ROWS, { name: 'bad', aliasOf: 'x', state: 'maintenance' }] }), false);
});

test('an unknown server start (an older server) keeps showing the banner as before', () => {
  assert.equal(uncleanBannerShown(OLD, { serverStartedAtMs: null, databases: ROWS }), true);
  assert.equal(uncleanBannerShown(OLD), true);
});

test('no report, no banner', () => {
  assert.equal(uncleanBannerShown(null, { serverStartedAtMs: STARTED }), false);
  assert.equal(uncleanBannerShown({}, { serverStartedAtMs: STARTED }), false);
});

test('a dismissed report stays hidden after a reload; a new unclean shutdown shows again', () => {
  const storage = memoryStorage();
  const report = { ...OLD, detected_at: new Date(STARTED + 50).toISOString() };
  assert.equal(uncleanIdentity(report), `${STARTED + 50}:4242`);
  // first page: shown, then ×
  assert.equal(uncleanBannerShown(report, { serverStartedAtMs: STARTED, dismissed: loadUncleanDismissed(storage) }), true);
  saveUncleanDismissed(storage, uncleanIdentity(report));
  assert.equal(storage.getItem(UNCLEAN_DISMISSED_KEY), `${STARTED + 50}:4242`);
  // a reload / re-mount reads the storage again: hidden, even while still checking
  const dismissed = loadUncleanDismissed(storage);
  assert.equal(uncleanBannerShown(report, { serverStartedAtMs: STARTED, dismissed }), false);
  assert.equal(uncleanBannerShown({ ...report, done: false }, { serverStartedAtMs: STARTED, dismissed }), false);
  // the next unclean shutdown has another identity: shown
  const next = { ...report, detected_at: new Date(STARTED + 90_000_000).toISOString(), previous_pid: 5151 };
  assert.equal(uncleanBannerShown(next, { serverStartedAtMs: STARTED + 90_000_000 - 10, dismissed }), true);
});

test('blocked or missing storage: nothing kept, nothing thrown', () => {
  assert.equal(loadUncleanDismissed(throwingStorage), '');
  assert.equal(loadUncleanDismissed(null), '');
  assert.doesNotThrow(() => saveUncleanDismissed(throwingStorage, '1:2'));
  assert.doesNotThrow(() => saveUncleanDismissed(null, '1:2'));
  assert.equal(uncleanIdentity(null), '');
  assert.equal(uncleanIdentity({ previous_pid: 1 }), '');
  assert.equal(uncleanIdentity({ detected_at: new Date(7).toISOString() }), '7:');
});

test('the Databases tab wires the rule, the server start time and the lasting ×', () => {
  const tab = readFileSync(new URL('../databases-tab.js', import.meta.url), 'utf8');
  assert.match(tab, /uncleanBannerShown\(report, \{/);
  // A finished report waits for the server's start time: an old one never flashes on load.
  assert.match(tab, /if \(!serverRead\.value && report && report\.done === true\) return null;/);
  assert.match(tab, /finally \{\s*serverRead\.value = true;/);
  assert.match(tab, /server\.started_at/);
  assert.match(tab, /loadUncleanDismissed\(localStore\(\)\)/);
  assert.match(tab, /saveUncleanDismissed\(localStore\(\), identity\)/);
  assert.match(tab, /@click="dismissUnclean"/);
  assert.doesNotMatch(tab, /hideUnclean/);
});
