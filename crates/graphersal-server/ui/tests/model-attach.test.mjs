// Node tests of "Add model…" in the Databases tab and the create form's models: the attach
// request, when it is enabled, the dialog's choices (the shared models the Store lacks), the
// outcome, and the create body's `models` / `defaultModel`.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  adminRequest, attachModelAction, attachModelChoices, attachModelOutcomeText, createBody, outcomeText, sharedModelRepos,
  CREATE_MODELS_REFUSED,
} from '../admin-api.js';

test('the attach request: POST the repository, default only when asked', () => {
  assert.deepEqual(adminRequest.attachModel('my kb', 'acme/tiny'), {
    method: 'POST', path: 'api/admin/databases/my%20kb/models', body: { repo: 'acme/tiny' },
  });
  assert.deepEqual(adminRequest.attachModel('kb', 'acme/tiny', true).body, { repo: 'acme/tiny', default: true });
});

test('"Add model…" follows the default model\'s rules, with its own read-only text', () => {
  const plain = { name: 'kb', kind: 'plain', role: 'normal', state: 'unloaded', readOnly: false };
  assert.equal(attachModelAction(plain).enabled, true);
  assert.equal(attachModelAction({ ...plain, state: 'loaded' }).enabled, true);
  assert.equal(attachModelAction({ ...plain, state: 'needs-model' }).enabled, true);
  const off = (row, words) => {
    const a = attachModelAction(row);
    assert.equal(a.enabled, false, JSON.stringify(row));
    assert.match(a.title, words);
  };
  off({ ...plain, kind: 'layer' }, /base's models/);
  off({ ...plain, role: 'base' }, /frozen/);
  off({ ...plain, readOnly: true }, /read-only off first, add the model, then/);
  off({ ...plain, state: 'unloading' }, /once it is loaded/);
  off({ ...plain, state: 'failed' }, /failed/);
  off({ name: 'cur', aliasOf: 'kb' }, /alias of kb/);
  assert.equal(attachModelAction(plain, { busy: true }).enabled, false);
});

test('the dialog offers the shared models the Store does not hold yet', () => {
  const shared = { models: [{ repo: 'acme/tiny' }, { repo: 'acme/other' }, { repo: 'acme/tiny' }, { blob: 'x' }] };
  assert.deepEqual(sharedModelRepos(shared), ['acme/other', 'acme/tiny']);
  assert.deepEqual(sharedModelRepos(null), []);
  assert.deepEqual(attachModelChoices(shared, { store: { models: ['acme/tiny'], default_model: 'acme/tiny' } }), {
    models: ['acme/other'], held: ['acme/tiny'], current: 'acme/tiny', error: null,
  });
  assert.deepEqual(attachModelChoices(shared, { store_error: 'gone' }).error, 'gone');
  assert.deepEqual(attachModelChoices({ models: [] }, { store: { models: [] } }).models, []);
});

test('the attach outcome says what changed and when it applies', () => {
  assert.equal(
    attachModelOutcomeText('kb', { name: 'kb', model: 'acme/tiny', attached: true, default_changed: true, loaded: true, warnings: [] }),
    'Added acme/tiny to "kb"; it is the default model now. Its next queries can use it.',
  );
  assert.equal(
    outcomeText('attachModel', 'kb', { model: 'acme/tiny', attached: true, loaded: false }),
    'Added acme/tiny to "kb". It applies at its next load.',
  );
  assert.equal(attachModelOutcomeText('kb', { model: 'acme/tiny', attached: false }), '"kb" holds acme/tiny already.');
  assert.match(attachModelOutcomeText('kb', { model: 'a/b', attached: true, warnings: ['copied, not linked'] }), /Note: copied, not linked$/);
});

test('the create body carries models and a default for a plain database only', () => {
  assert.deepEqual(createBody({ name: 'kb', models: ['acme/tiny', ' acme/tiny', ''], defaultModel: 'acme/tiny' }), {
    body: { name: 'kb', models: ['acme/tiny'], default_model: 'acme/tiny' },
  });
  assert.deepEqual(createBody({ name: 'kb', models: [], defaultModel: '' }), { body: { name: 'kb' } });
  assert.deepEqual(createBody({ name: 'kb', defaultModel: 'acme/tiny' }).body, { name: 'kb', default_model: 'acme/tiny' });
  assert.deepEqual(createBody({ name: 'b', role: 'base', models: ['acme/tiny'] }).problems, [CREATE_MODELS_REFUSED]);
  assert.deepEqual(createBody({ name: 'l', kind: 'layer', base: 'b', models: ['acme/tiny'] }).problems, [CREATE_MODELS_REFUSED]);
});

test('the Databases tab offers "Add model…" beside "Default model…" and the create form picks models', () => {
  const tab = readFileSync(new URL('../databases-tab.js', import.meta.url), 'utf8');
  assert.ok(tab.includes("key: 'attachModel', text: 'Add model…'"));
  assert.ok(tab.includes('admin.attachModel(subject, repo, makeDefault)'));
  assert.ok(tab.includes('attachModelChoices(shared, view)'));
  assert.ok(tab.includes('data-attach-model') && tab.includes('data-attach-default'));
  // A Store without models: the default dialog leads to "Add model…" as the default.
  assert.ok(tab.includes('data-default-attach') && tab.includes('makeDefault: true'));
  assert.ok(tab.includes('data-create-models') && tab.includes('data-create-default-model'));
  assert.ok(tab.includes('sharedModelRepos(await admin.models())'));
});
