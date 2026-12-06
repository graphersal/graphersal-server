// Node tests of the journal durability in the Settings tab (S3; ui/settings-api.js,
// ui/server-settings-api.js, ui/settings-tab.js): the modes and their refusal are the server's
// (src/durability.rs), the form's value and body, the view of a settings answer (in effect,
// reload needed, a base), the server default's check, and a round against a mock of
// `PUT /api/v1/admin/databases/<name>/settings` (node:http on port 0).
// Run: node --test crates/graphersal-server/ui/tests/*.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import http from 'node:http';
import { readFileSync } from 'node:fs';
import {
  createSettings, DURABILITY_MODES, DURABILITY_APPLY, MAX_INTERVAL_MS, durabilityReason, durabilityProblem,
  durabilityValue, durabilityBody, durabilityParts, durabilityText, durabilityView, changedText,
} from '../settings-api.js';
import { parseInput, newDatabaseText } from '../server-settings-api.js';

const DURABILITY_RS = readFileSync(new URL('../../src/durability.rs', import.meta.url), 'utf8');
const TAB = readFileSync(new URL('../settings-tab.js', import.meta.url), 'utf8');
const flat = (text) => text.replace(/\s*\\\n\s*/g, ' ').replace(/"\s*\n\s*"/g, '');

test('the modes, the bound and the texts are the server\'s', () => {
  assert.ok(DURABILITY_RS.includes(`pub const MAX_INTERVAL_MS: u64 = 3_600_000;`));
  assert.equal(MAX_INTERVAL_MS, 3600000);
  assert.deepEqual(DURABILITY_MODES.map((m) => m.mode), ['every-commit', 'os', 'interval']);
  const rs = flat(DURABILITY_RS);
  // The refusal (src/durability.rs `problem`) word for word, the bound filled in.
  const reason = durabilityReason('never');
  assert.ok(
    rs.includes(reason.replace(String(MAX_INTERVAL_MS), '{MAX_INTERVAL_MS}').replace("'never'", "'{text}'")),
    reason,
  );
  // When a change applies (src/durability.rs `DURABILITY_APPLY_TEXT`).
  const apply = DURABILITY_APPLY.charAt(0).toLowerCase() + DURABILITY_APPLY.slice(1, -1);
  assert.ok(rs.includes(apply), apply);
});

test('a mode is checked as the server checks it', () => {
  for (const ok of ['every-commit', 'os', 'interval-1', 'interval-1000', 'interval-3600000', ' os ']) {
    assert.equal(durabilityProblem(ok), null, ok);
  }
  for (const bad of ['', 'OS', 'never', 'interval', 'interval-', 'interval-0', 'interval-3600001', 'interval-1.5', 'interval--1', 'every_commit']) {
    assert.equal(durabilityProblem(bad), durabilityReason(bad.trim()), bad);
  }
  assert.deepEqual(durabilityValue('every-commit', ''), { value: 'every-commit' });
  assert.deepEqual(durabilityValue('os', '500'), { value: 'os' });
  assert.deepEqual(durabilityValue('interval', ' 1_000 '), { value: 'interval-1000' });
  assert.deepEqual(durabilityValue('interval', '0'), { problem: durabilityReason('interval-0') });
  assert.deepEqual(durabilityValue('interval', ''), { problem: durabilityReason('interval-') });
  assert.deepEqual(durabilityValue('interval', 'soon'), { problem: durabilityReason('interval-soon') });
  assert.deepEqual(durabilityBody('interval-250'), { durability: 'interval-250' });
  assert.deepEqual(durabilityParts('interval-250'), { mode: 'interval', ms: '250' });
  assert.deepEqual(durabilityParts('os'), { mode: 'os', ms: '' });
  assert.deepEqual(durabilityParts(undefined), { mode: 'every-commit', ms: '' });
  assert.equal(durabilityText('interval-250'), 'interval of 250 ms');
  assert.equal(durabilityText('os'), 'operating system');
  assert.equal(durabilityText('every-commit'), 'every commit');
});

test('the view: not loaded, in effect, reload needed, a base', () => {
  const unloaded = durabilityView({ durability: { value: 'os', loaded: false, in_effect: null, reload_needed: false, locked: false, help: null } });
  assert.equal(unloaded.mode, 'os');
  assert.equal(unloaded.loaded, false);
  assert.match(unloaded.note.text, /^Applies when it is loaded\./);
  const live = durabilityView({ durability: { value: 'interval-1000', loaded: true, in_effect: 'interval-1000', reload_needed: false } });
  assert.deepEqual([live.mode, live.ms, live.inEffectText, live.note.tone], ['interval', '1000', 'interval of 1000 ms', 'ok']);
  assert.match(live.note.text, /^In effect: interval of 1000 ms\./);
  const waiting = durabilityView({ durability: { value: 'os', loaded: true, in_effect: 'every-commit', reload_needed: true } });
  assert.equal(waiting.reloadNeeded, true);
  assert.equal(waiting.note.tone, 'warn');
  assert.equal(waiting.note.text, 'Loaded with every commit: the new mode (operating system) applies at its next load.');
  const base = durabilityView({ durability: { value: 'every-commit', loaded: true, in_effect: null, locked: true, help: 'a base database keeps durability every-commit' } });
  assert.equal(base.locked, true);
  assert.equal(base.note.text, 'a base database keeps durability every-commit');
  // An answer without the field (an older server) reads as the default.
  assert.equal(durabilityView({}).value, 'every-commit');
  assert.equal(durabilityView({ durability: { value: 'bogus' } }).value, 'every-commit');
  // The change's toast says when it applies.
  assert.equal(
    changedText('acme', { changed: ['durability'], durability: { reload_needed: true } }),
    'acme: changed durability. The durability applies at its next load.',
  );
  assert.equal(changedText('acme', { changed: ['durability'], durability: { reload_needed: false } }), 'acme: changed durability.');
});

test('the server default: checked in the server settings, named in the database settings', () => {
  const row = { key: 'defaults.durability', kind: 'text', choices: null };
  assert.deepEqual(parseInput(row, 'interval-1000'), { value: 'interval-1000' });
  assert.deepEqual(parseInput(row, 'os'), { value: 'os' });
  for (const bad of ['interval-0', 'interval-3600001', 'sometimes']) {
    assert.match(parseInput(row, bad).problem, /every-commit, os or interval-<ms> \(1 to 3600000\)/, bad);
  }
  assert.equal(newDatabaseText({ durability: 'os' }, 'durability'), 'A new database starts with the server default: os.');
  assert.equal(newDatabaseText({ error: 'broken' }, 'durability'), '');
});

test('the tab has the durability form, its reload and the base lock', () => {
  for (const hook of ['data-settings-durability', 'data-settings-durability-mode', 'data-settings-durability-ms', 'data-settings-durability-note', 'data-settings-durability-reload']) {
    assert.ok(TAB.includes(hook), hook);
  }
  assert.ok(TAB.includes('durabilityView(s.answer).locked'), 'a base cannot change it');
});

test('a round against the mock: the mode is sent, the view says when it applies', async () => {
  let file = 'every-commit';
  const inEffect = 'every-commit';
  const log = [];
  const view = () => ({
    name: 'acme', revision: `r-${file}`,
    durability: { value: file, loaded: true, in_effect: inEffect, reload_needed: inEffect !== file, applies: 'x', max_interval_ms: 3600000, locked: false, help: null },
  });
  const server = http.createServer((req, res) => {
    let body = '';
    req.on('data', (c) => { body += c; });
    req.on('end', () => {
      log.push({ method: req.method, url: req.url, body, ifMatch: req.headers['if-match'] });
      res.setHeader('Content-Type', 'application/json');
      if (req.method === 'PUT') {
        const parsed = JSON.parse(body);
        if (durabilityProblem(parsed.durability)) {
          res.statusCode = 400;
          res.end(JSON.stringify({ detail: durabilityReason(parsed.durability) }));
          return;
        }
        file = parsed.durability;
        res.end(JSON.stringify({ ...view(), changed: ['durability'] }));
        return;
      }
      res.end(JSON.stringify(view()));
    });
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  try {
    const settings = createSettings({ base: `http://127.0.0.1:${server.address().port}/`, fetch });
    let answer = await settings.view('acme');
    assert.equal(durabilityView(answer).reloadNeeded, false);
    const checked = durabilityValue('interval', '250');
    answer = await settings.change('acme', durabilityBody(checked.value), answer.revision);
    assert.deepEqual(answer.changed, ['durability']);
    const shown = durabilityView(answer);
    assert.equal(shown.value, 'interval-250');
    assert.equal(shown.inEffect, 'every-commit');
    assert.equal(shown.reloadNeeded, true);
    const put = log.find((e) => e.method === 'PUT');
    assert.deepEqual(JSON.parse(put.body), { durability: 'interval-250' });
    assert.ok(String(put.ifMatch).includes('r-every-commit'), put.ifMatch);
  } finally {
    server.close();
  }
});
