// Every handler a row menu item of the Databases tab calls must be declared in the tab's
// `setup()` scope: the `run` closures of `databaseItems` / `aliasItems` cannot see the keys of
// the returned object, so a handler that exists only there fails at the click with
// "<name> is not defined" (the Export… item did).

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const tab = readFileSync(new URL('../databases-tab.js', import.meta.url), 'utf8');

test('every function a row menu item runs is declared in the tab', () => {
  const called = new Set();
  for (const m of tab.matchAll(/run: \(\) => (?:[a-z.]+ && )?([A-Za-z_$][\w$]*)\(/g)) called.add(m[1]);
  assert.ok(called.size >= 10, `found the menu handlers: ${[...called]}`);
  for (const name of ['openExport', 'openSettings', 'openRuns', 'openBackups']) {
    assert.ok(called.has(name), `${name} is a menu handler`);
  }
  const imported = new Set();
  for (const m of tab.matchAll(/import \{([^}]*)\} from/g)) {
    for (const part of m[1].split(',')) imported.add(part.trim().split(/\s+as\s+/).pop());
  }
  for (const name of called) {
    const declared = new RegExp(`(?:function|const|let)\\s+${name}\\b`).test(tab) || imported.has(name);
    assert.ok(declared, `${name} is called by a row menu item but not declared`);
  }
});
