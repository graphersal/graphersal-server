// The initialization in the browser (pure, tested under Node by ui/tests/init.test.mjs): a server
// started with `serve --init-in-browser` (or GRAPHERSAL_SERVER_INIT_IN_BROWSER=1) on a directory
// that is not initialized answers its root with the "Initialize" tab only (ui/profile-views.json
// `uninitialized`; the view is ./init-tab.js). `GET api/init` says whether it is initialized;
// `POST api/init` initializes it (as `graphersal-server init`) and answers the first admin's token
// ONCE; any later POST is 409 (code 7512, `already_initialized`). The contract is
// book/src/reference/admin_api.md ("Initialization in the browser").

import { sendAdmin } from './admin-api.js';

/** The routes of this model, relative to the server root (sent to `/api/ui/init`). */
export const initRequest = Object.freeze({
  state: () => ({ method: 'GET', path: 'api/init' }),
  initialize: () => ({ method: 'POST', path: 'api/init' }),
});

/** The code of the `409` of a server that is initialized already. */
export const ALREADY_INITIALIZED = 7512;

/** The sentence shown with the token. */
export const SHOWN_ONCE = 'This token is shown once and never again: store it now (in a password manager or a secret store).';

/** The text of a server another request initialized first. */
export const ALREADY_TEXT = 'This server is initialized already. Sign in with an admin token. '
  + 'If you did not initialize it yourself, someone else did: you cannot sign in; '
  + 'delete its data directory (volume) and start it again.';

/**
 * Whether the server is initialized: `GET api/init` -> `{initialized}`.
 * @param {{base: URL|string, fetch: Function, headers?: Object<string,string>}} options
 */
export async function fetchInitialized(options) {
  const answer = await sendAdmin(options, initRequest.state());
  return answer.initialized === true;
}

/**
 * Initializes the server: `POST api/init`; resolves to `{user, token}` (the token once). Rejects
 * with the server's AdminError (a 409 with code 7512: initialized already).
 */
export async function initialize(options) {
  const answer = await sendAdmin(options, initRequest.initialize());
  const token = typeof answer.token === 'string' ? answer.token : '';
  if (!token) throw new Error('The server answered no token.');
  return { user: typeof answer.user === 'string' ? answer.user : 'admin', token };
}

/** Whether `err` is the refusal of a server that is initialized already. */
export function isAlreadyInitialized(err) {
  return !!err && err.status === 409 && (err.code === ALREADY_INITIALIZED || !err.code);
}

/**
 * The page's state: `checking` (reading `GET api/init`), `ready` (the button), `busy` (the POST
 * runs), `done` (the token, once), `initialized` (another request or an earlier start did it),
 * `failed` (the POST failed; the button again).
 */
export function initialState() {
  return { step: 'checking', user: '', token: '', error: null, copied: '' };
}

/** The state after `GET api/init` answered `initialized`. */
export function afterCheck(state, initialized) {
  return { ...state, step: initialized ? 'initialized' : 'ready' };
}

/** The state after the POST resolved to `answer` (`{user, token}`) or rejected with `err`. */
export function afterInitialize(state, answer, err = null) {
  if (err) {
    if (isAlreadyInitialized(err)) return { ...state, step: 'initialized', error: null };
    return { ...state, step: 'failed', error: err };
  }
  return { ...state, step: 'done', user: answer.user, token: answer.token, error: null };
}

/** What the page shows for `state`: `{button, busy, token, already}`. */
export function initView(state) {
  return {
    button: state.step === 'ready' || state.step === 'failed',
    busy: state.step === 'busy',
    token: state.step === 'done',
    already: state.step === 'initialized',
  };
}

/**
 * Copies `text`: the clipboard when the browser offers it (`clipboard.writeText`), else `select()`
 * (selects the token's box: the user copies it by hand). Resolves to `copied` or `selected`.
 */
export async function copyText(text, { clipboard = null, select = null } = {}) {
  if (clipboard && typeof clipboard.writeText === 'function') {
    try {
      await clipboard.writeText(text);
      return 'copied';
    } catch {
      // Refused (no secure context, no permission): fall back to the selection.
    }
  }
  if (typeof select === 'function') select();
  return 'selected';
}
