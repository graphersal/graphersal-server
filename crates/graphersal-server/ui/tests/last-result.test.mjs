// The result of an import or an export stays on its page (ui/toasts.js `lastResult`,
// shared.js `LastResult`, import-tab.js, export-tab.js): a toast hides itself and the form is
// cleared, so the page itself says how the action ended.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { lastResult } from '../toasts.js';

const source = (name) => readFileSync(new URL(`../${name}`, import.meta.url), 'utf8');

test('a result keeps the tone, the text, the help and the links, and says when it ended', () => {
  const run = () => {};
  const r = lastResult({ tone: 'warn', text: 'Imported "acme".', help: 'a note', links: [{ text: 'Databases', run }] });
  assert.equal(r.tone, 'warn');
  assert.equal(r.text, 'Imported "acme".');
  assert.equal(r.help, 'a note');
  assert.deepEqual(r.links, [{ text: 'Databases', run }]);
  assert.match(r.at, /\d/);
});

test('an unknown tone is an outcome; a missing help and links are empty', () => {
  const r = lastResult({ tone: 'whatever', text: 'Saved x.gsnap.' });
  assert.equal(r.tone, 'ok');
  assert.equal(r.help, '');
  assert.deepEqual(r.links, []);
  assert.equal(lastResult({ tone: 'error', text: 'failed' }).tone, 'error');
});

test('the import and export tabs show the last result above the form and keep it after the form is cleared', () => {
  for (const name of ['import-tab.js', 'export-tab.js']) {
    const text = source(name);
    assert.match(text, /<last-result :result="last" @dismiss="last = null"><\/last-result>/, name);
    assert.match(text, /last\.value = lastResult\(/, name);
  }
  // The import's form is reset after a success, the result is not part of the reset.
  const imp = source('import-tab.js');
  const reset = imp.slice(imp.indexOf('function reset()'), imp.indexOf('function pickFile'));
  assert.ok(!reset.includes('last'), reset);
  // A failure is recorded on the page as well as in the form.
  assert.match(imp, /Importing "\$\{subject\}" failed/);
  assert.match(source('export-tab.js'), /Exporting \$\{fileName\} failed/);
});
