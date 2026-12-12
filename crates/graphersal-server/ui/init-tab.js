// The "Initialize" tab of the `server` profile: the only page of a server started with
// `serve --init-in-browser` on a directory that is not initialized (ui/profile-views.json
// `uninitialized`). One button runs `POST api/init`; the server answers the first admin's token
// once, shown here in a read-only box with a Copy button and the "shown once" sentence;
// "Continue" loads the root again, where the server now answers the "Sign in" tab. A server that
// is initialized already (another browser was first) says so instead. Model: ./init-api.js.

import { reactive, ref } from 'vue';
import {
  fetchInitialized, initialize, initialState, afterCheck, afterInitialize, initView, copyText,
  SHOWN_ONCE, ALREADY_TEXT,
} from './init-api.js';
import { rootHref } from './access-api.js';
import { ROOT, headers, errorNotice, FormError, announceApi } from './shared.js';

export default {
  components: { FormError },
  props: { api: { type: Object, required: true }, params: { type: Object, default: () => ({}) } },
  setup(props) {
    announceApi(props.api);
    const s = reactive(initialState());
    const box = ref(null);
    const options = { base: ROOT, fetch: (...a) => globalThis.fetch(...a), headers };

    fetchInitialized(options)
      .then((initialized) => Object.assign(s, afterCheck(s, initialized)))
      .catch(() => Object.assign(s, afterCheck(s, false)));

    async function run() {
      s.step = 'busy';
      s.error = null;
      try {
        Object.assign(s, afterInitialize(s, await initialize(options)));
      } catch (err) {
        Object.assign(s, afterInitialize(s, null, err));
      }
    }

    async function copy() {
      const select = () => {
        if (box.value) {
          box.value.focus();
          box.value.select();
        }
      };
      const clipboard = globalThis.navigator ? globalThis.navigator.clipboard : null;
      s.copied = await copyText(s.token, { clipboard, select });
    }

    function proceed() {
      // The token leaves the page's memory before the page goes.
      s.token = '';
      globalThis.location.assign(rootHref(ROOT));
    }

    return { s, box, run, copy, proceed, view: () => initView(s), errorNotice, SHOWN_ONCE, ALREADY_TEXT };
  },
  template: `
  <div class="srv-tab srv-init">
    <div class="srv-head"><h1>Initialize this server</h1></div>
    <template v-if="!view().token && !view().already">
      <p class="muted">This server was started with <span class="mono">--init-in-browser</span> and is not initialized yet: it has no users and serves nothing until it is.</p>
      <p class="muted">Initializing creates the server directory and its first admin, and shows the admin's token here, once. Whoever initializes the server owns it.</p>
      <div v-if="s.step === 'checking'" class="muted">Checking the server…</div>
      <div v-else class="store-dialog-buttons">
        <button type="button" class="btn primary" :disabled="view().busy" @click="run">{{ view().busy ? 'Initializing…' : 'Initialize' }}</button>
      </div>
      <form-error :error="s.error ? errorNotice(s.error) : null" :problems="[]"></form-error>
    </template>
    <template v-else-if="view().token">
      <p>The server is initialized. The first admin is <strong class="mono">{{ s.user }}</strong>; its token:</p>
      <div class="srv-form srv-narrow">
        <input ref="box" :value="s.token" readonly class="mono" aria-label="First admin token" spellcheck="false" @focus="$event.target.select()">
        <div class="store-dialog-buttons">
          <button type="button" class="btn" @click="copy">Copy</button>
          <span v-if="s.copied === 'copied'" class="muted">Copied.</span>
          <span v-else-if="s.copied === 'selected'" class="muted">Selected: copy it with your keyboard.</span>
        </div>
      </div>
      <p class="srv-warn"><strong>{{ SHOWN_ONCE }}</strong></p>
      <div class="store-dialog-buttons">
        <button type="button" class="btn primary" @click="proceed">Continue</button>
      </div>
    </template>
    <template v-else>
      <p>{{ ALREADY_TEXT }}</p>
      <div class="store-dialog-buttons">
        <button type="button" class="btn primary" @click="proceed">Continue</button>
      </div>
    </template>
  </div>
  `,
};
