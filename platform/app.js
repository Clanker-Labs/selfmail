// selfmail platform — a single-page control panel over the /v1 API.
// No framework and no build step: it ships inside the binary.
'use strict';

/* ---------- basics ---------- */

const KEY = 'selfmail.key';
let apiKey = localStorage.getItem(KEY) || '';
const S = { settings: null, setup: null, health: null };
const root = () => document.getElementById('root');
const $ = (sel, el = document) => el.querySelector(sel);
const $$ = (sel, el = document) => [...el.querySelectorAll(sel)];

// Everything dynamic goes through esc(): inbound mail, contact names and
// subjects are written by strangers.
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

async function api(method, path, body) {
  const headers = {};
  if (apiKey) headers.Authorization = 'Bearer ' + apiKey;
  if (body !== undefined) headers['content-type'] = 'application/json';
  const res = await fetch('/v1' + path, { method, headers, body: body !== undefined ? JSON.stringify(body) : undefined });
  const text = await res.text();
  let data = null;
  try { data = text ? JSON.parse(text) : null; } catch { data = text; }
  if (res.status === 401 && apiKey) { signOut(); throw new Error('Your API key was rejected — sign in again.'); }
  if (!res.ok) throw new Error((data && data.error) || `HTTP ${res.status}`);
  return data;
}
const get = (p) => api('GET', p);
const post = (p, b) => api('POST', p, b ?? {});
const put = (p, b) => api('PUT', p, b);
const patch = (p, b) => api('PATCH', p, b);
const del = (p) => api('DELETE', p);

function toast(msg, kind = '') {
  const t = document.createElement('div');
  t.className = 'toast ' + kind;
  t.textContent = msg;
  document.body.appendChild(t);
  setTimeout(() => t.remove(), kind === 'bad' ? 7000 : 3500);
}

// Run an action from a button: disable it meanwhile, report failures.
async function act(btn, fn) {
  if (btn) btn.disabled = true;
  try { return await fn(); } catch (e) { toast(e.message, 'bad'); } finally { if (btn) btn.disabled = false; }
}

async function copy(text) {
  try { await navigator.clipboard.writeText(text); toast('Copied', 'ok'); } catch {
    const ta = document.createElement('textarea'); ta.value = text; document.body.appendChild(ta); ta.select();
    document.execCommand('copy'); ta.remove(); toast('Copied', 'ok');
  }
}

// Downloads need the API key, so they go through fetch, not a plain link.
async function download(path, filename) {
  const res = await fetch('/v1' + path, { headers: { Authorization: 'Bearer ' + apiKey } });
  if (!res.ok) { toast('Download failed: HTTP ' + res.status, 'bad'); return; }
  const url = URL.createObjectURL(await res.blob());
  const a = document.createElement('a'); a.href = url; a.download = filename; a.click();
  setTimeout(() => URL.revokeObjectURL(url), 2000);
}

const when = (s) => {
  if (!s) return '';
  const d = new Date(s.replace(' ', 'T') + (s.endsWith('Z') || s.includes('+') ? '' : 'Z'));
  return isNaN(d) ? s : d.toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });
};
const ago = (s) => {
  if (!s) return '';
  const d = new Date(s.replace(' ', 'T') + 'Z');
  const m = Math.round((Date.now() - d) / 60000);
  if (m < 1) return 'just now';
  if (m < 60) return m + ' min ago';
  if (m < 1440) return Math.round(m / 60) + ' h ago';
  return when(s);
};
const size = (n) => n < 1024 ? n + ' B' : n < 1048576 ? (n / 1024).toFixed(1) + ' KB' : (n / 1048576).toFixed(1) + ' MB';
const num = (n) => Number(n || 0).toLocaleString();
const PILL = {
  sent: 'ok', delivered: 'ok', verified: 'ok', received: 'ok',
  queued: 'info', sending: 'info', scheduled: 'info', pending: 'warn', draft: '',
  deferred: 'warn', failed: 'bad', bounced: 'bad', suppressed: '', canceled: '',
};
const pill = (s, label) => `<span class="pill ${PILL[s] ?? ''}">${esc(label || s)}</span>`;
const tags = (list) => (list || []).map((t) => `<span class="tag">${esc(t)}</span>`).join('');
const addrs = (list) => esc((list || []).join(', '));
const on = (el, sel, ev, fn) => $$(sel, el).forEach((n) => n.addEventListener(ev, (e) => fn(e, n)));
const val = (el, sel) => ($(sel, el)?.value ?? '').trim();
const go = (hash) => { location.hash = hash; };

function signOut() {
  apiKey = '';
  localStorage.removeItem(KEY);
  boot();
}

/* ---------- overlays ---------- */

function modal(html, { wide = false } = {}) {
  const shade = document.createElement('div');
  shade.className = 'shade center';
  shade.innerHTML = `<div class="modal" style="${wide ? 'width:min(900px,100%)' : ''}">${html}</div>`;
  shade.addEventListener('click', (e) => { if (e.target === shade) shade.remove(); });
  document.body.appendChild(shade);
  on(shade, '[data-close]', 'click', () => shade.remove());
  return shade;
}

function drawer(html) {
  const shade = document.createElement('div');
  shade.className = 'shade';
  shade.innerHTML = `<div class="drawer">${html}</div>`;
  shade.addEventListener('click', (e) => { if (e.target === shade) shade.remove(); });
  document.body.appendChild(shade);
  on(shade, '[data-close]', 'click', () => shade.remove());
  return shade;
}

// Show a secret once, with a copy button and a clear warning.
function showSecret(title, secret, note) {
  const m = modal(`<h2>${esc(title)}</h2><p class="muted">${esc(note)}</p>
    <div class="secret">${esc(secret)}</div>
    <div class="row"><button class="fit" data-copy>Copy</button><button class="ghost fit" data-close>I've saved it</button></div>`);
  on(m, '[data-copy]', 'click', () => copy(secret));
  return m;
}

// HTML mail shown safely: sandboxed (no scripts), and remote images blocked
// unless asked for — they are how senders learn you opened something.
function mailFrame(html, allowImages = false) {
  const csp = allowImages
    ? "default-src 'none'; img-src * data: cid:; style-src 'unsafe-inline'; font-src *"
    : "default-src 'none'; img-src data: cid:; style-src 'unsafe-inline'";
  const doc = `<meta http-equiv="Content-Security-Policy" content="${csp}"><base target="_blank">${html || ''}`;
  return `<iframe class="preview" sandbox="allow-popups allow-popups-to-escape-sandbox" srcdoc="${esc(doc)}"></iframe>`;
}

/* ---------- boot, sign-in, first key ---------- */

async function boot() {
  try { S.setup = await fetch('/v1/setup').then((r) => r.json()); } catch { root().innerHTML = '<div class="gate">Cannot reach the selfmail API.</div>'; return; }
  if (!apiKey) return gate();
  try { S.settings = await get('/settings'); } catch (e) { return gate(e.message); }
  if (!S.settings.setup_complete) return wizard();
  shell();
}

function gate(error) {
  const first = !S.setup.has_keys;
  root().innerHTML = `<div class="gate">
    <div class="brand" style="padding:0 0 14px"><span class="dot">✉</span>selfmail</div>
    <div class="card">
      ${first ? `
        <h2>Welcome</h2>
        <p class="muted">This is a fresh install. Create the admin API key — the platform and your apps use it to talk to selfmail.</p>
        <label>Name</label><input id="kname" value="admin" />
        <div style="margin-top:14px"><button id="mk">Create admin key</button></div>`
      : `
        <h2>Sign in</h2>
        <p class="muted">Paste an API key. On a fresh install the bootstrap key is in <code>.env</code> as <code>SELFMAIL_BOOTSTRAP_API_KEY</code> — <code>install.sh</code> printed it.</p>
        <label>API key</label><input id="key" type="password" placeholder="smk_…" autocomplete="current-password" />
        <div style="margin-top:14px"><button id="go">Sign in</button></div>`}
      ${error ? `<div class="notice bad" style="margin:14px 0 0">${esc(error)}</div>` : ''}
    </div>
    <p class="faint small">The key stays in this browser only.</p></div>`;
  if (first) {
    $('#mk').onclick = (e) => act(e.target, async () => {
      const r = await post('/setup/first-key', { name: val(root(), '#kname') || 'admin' });
      apiKey = r.api_key; localStorage.setItem(KEY, apiKey);
      const m = showSecret('Your admin key', r.api_key, 'Copy it somewhere safe. It is shown once; selfmail only keeps a hash.');
      $('[data-close]', m).addEventListener('click', boot);
    });
  } else {
    const submit = (e) => act(e.target, async () => {
      apiKey = val(root(), '#key');
      if (!apiKey) return;
      localStorage.setItem(KEY, apiKey);
      await boot();
    });
    $('#go').onclick = submit;
    $('#key').onkeydown = (e) => { if (e.key === 'Enter') submit({ target: $('#go') }); };
    $('#key').focus();
  }
}

/* ---------- setup wizard ---------- */

const W = { step: 0, domain: null };

function relayFields(s) {
  return `<div class="row">
      <div><label>SMTP host</label><input name="smtp_host" value="${esc(s.smtp_host)}" placeholder="smtp.example.com" /></div>
      <div class="fit" style="width:110px"><label>Port</label><input name="smtp_port" type="number" value="${esc(s.smtp_port)}" /></div></div>
    <div class="row">
      <div><label>Username</label><input name="smtp_username" value="${esc(s.smtp_username)}" autocomplete="off" /></div>
      <div><label>Password</label><input name="smtp_password" type="password" placeholder="${s.smtp_password_set ? '•••••••• (saved — leave empty to keep)' : ''}" autocomplete="new-password" /></div></div>
    <label class="inline"><input type="checkbox" name="smtp_insecure" ${s.smtp_insecure ? 'checked' : ''} /> Accept an untrusted certificate (a LAN relay you control only)</label>
    <div class="row"><button class="ghost fit" type="button" data-test-relay>Test connection</button><span class="small muted" data-relay-result></span></div>
    <p class="hint">Port 587 uses STARTTLS, 465 implicit TLS. Any provider works: Gmail/Workspace, Fastmail, Brevo, Mailgun, SES, Postmark…</p>`;
}

function readRelay(el) {
  const out = {
    smtp_host: val(el, '[name=smtp_host]'),
    smtp_port: Number(val(el, '[name=smtp_port]') || 587),
    smtp_username: val(el, '[name=smtp_username]'),
    smtp_insecure: $('[name=smtp_insecure]', el).checked,
  };
  const pw = $('[name=smtp_password]', el).value;
  if (pw) out.smtp_password = pw;
  return out;
}

function bindRelayTest(el) {
  on(el, '[data-test-relay]', 'click', (e, btn) => act(btn, async () => {
    const out = $('[data-relay-result]', el);
    out.textContent = 'Connecting…';
    const r = await post('/settings/test-relay', readRelay(el));
    out.innerHTML = r.ok ? `<span style="color:var(--ok)">✓ ${esc(r.detail)}</span>` : `<span style="color:var(--bad)">✗ ${esc(r.detail)}</span>`;
  }));
}

function recordsTable(d) {
  return `<div class="table-wrap"><table>
    <tr><th>Type</th><th>Name</th><th>Value</th><th></th><th>Status</th></tr>
    ${d.records.map((r) => `<tr>
      <td><b>${esc(r.type)}</b>${r.priority != null ? `<div class="faint small">prio ${r.priority}</div>` : ''}</td>
      <td class="nm"><span class="rec">${esc(r.name)}</span></td>
      <td class="val"><span class="rec">${esc(r.value)}</span>${r.found ? `<div class="small" style="color:var(--warn)">Found instead: <span class="mono">${esc(r.found)}</span></div>` : ''}
        <div class="faint small" style="margin-top:4px">${esc(r.purpose)}</div></td>
      <td><button class="ghost sm" data-copy="${esc(r.value)}">Copy</button></td>
      <td>${r.ok ? pill('verified', '✓ found') : pill(r.required ? 'pending' : 'draft', r.required ? 'missing' : 'optional')}</td></tr>`).join('')}
  </table></div>`;
}

async function wizard() {
  const s = S.settings;
  const steps = ['Sending', 'Receiving', 'Domain', 'Test', 'Done'];
  const bar = `<div class="steps">${steps.map((_, i) => `<span class="${i <= W.step ? 'on' : ''}"></span>`).join('')}</div>`;
  const head = `<div class="brand" style="padding:0"><span class="dot">✉</span>selfmail setup</div>${bar}
    <h3>Step ${W.step + 1} of ${steps.length} · ${steps[W.step]}</h3>`;
  const nav = (next = 'Continue', skip = false) => `<div class="between" style="margin-top:18px">
      <div>${W.step > 0 ? '<button class="ghost" data-back>Back</button>' : ''}</div>
      <div class="row" style="justify-content:flex-end">${skip ? '<button class="ghost fit" data-skip>Skip for now</button>' : ''}<button class="fit" data-next>${next}</button></div></div>`;
  let body = '';

  if (W.step === 0) {
    body = `<div class="card"><h2>How should selfmail send mail?</h2>
      <div class="grid g2">
        <label class="choice"><input type="radio" name="mode" value="relay" ${s.delivery_mode !== 'direct' ? 'checked' : ''}/><b>Through a relay</b> <span class="pill ok">recommended</span>
          <p class="small muted" style="margin:6px 0 0">Hand mail to an SMTP provider that already has a good reputation. Works from a home connection.</p></label>
        <label class="choice"><input type="radio" name="mode" value="direct" ${s.delivery_mode === 'direct' ? 'checked' : ''}/><b>Directly</b>
          <p class="small muted" style="margin:6px 0 0">selfmail delivers to each recipient's mail server itself. Needs a server with a clean static IP and port 25 open.</p></label>
      </div>
      <div data-relay class="${s.delivery_mode === 'direct' ? 'hidden' : ''}" style="margin-top:8px">${relayFields(s)}</div>
      <div data-direct class="${s.delivery_mode === 'direct' ? '' : 'hidden'}" style="margin-top:14px">
        <div class="notice warn">Direct delivery only reaches inboxes when <b>all</b> of these hold:
          <ul style="margin:6px 0 0 18px;padding:0"><li>outbound port 25 is open (most home ISPs and many clouds block it)</li>
          <li>the IP is static and not on a blocklist</li><li>its reverse DNS (PTR) is the hostname below</li></ul></div></div>
      <label>Hostname of this server</label><input name="hostname" value="${esc(s.hostname)}" placeholder="mail.example.com" />
      <p class="hint">Its HELO name and the target of your domains' MX records. A real DNS name pointing at this machine.</p>
      <label>Default sender</label><input name="default_from" value="${esc(s.default_from)}" placeholder="App &lt;hello@example.com&gt;" />
      ${nav()}</div>`;
  } else if (W.step === 1) {
    body = `<div class="card"><h2>Public links</h2>
      <p class="muted">Unsubscribe links, open tracking and click tracking live in your emails, so recipients must be able to reach them.
      selfmail serves them on a separate port (<code>8111</code> by default) that holds nothing else — the platform you're using now stays private.</p>
      <label>Public URL</label><input name="public_url" value="${esc(s.public_url)}" placeholder="https://mail.example.com" />
      <p class="hint">Where port 8111 is reachable from the internet, usually through your reverse proxy. Needed for broadcasts; optional for one-off emails.</p>
      <div class="notice info small" style="margin-top:14px">Receiving mail: selfmail listens for SMTP on port <code>2525</code>.
      To receive from the internet, forward port 25 to it and point your domain's MX record at <b>${esc(s.hostname)}</b> — the next step lists the exact records.</div>
      ${nav('Continue', true)}</div>`;
  } else if (W.step === 2) {
    const d = W.domain;
    body = `<div class="card"><h2>Add your domain</h2>
      <p class="muted">selfmail creates a DKIM key for it and tells you exactly which DNS records to publish, so receivers trust mail from it.</p>
      ${d ? `<div class="between" style="margin:14px 0 8px"><div><b style="font-size:1.1rem">${esc(d.name)}</b> ${pill(d.status)}</div>
          <div class="row" style="justify-content:flex-end"><button class="ghost fit sm" data-zone>Download zone file</button><button class="fit sm" data-verify>Check DNS</button></div></div>
          ${recordsTable(d)}
          <p class="hint">DNS changes can take a few minutes to an hour to show up. You can continue now and check later from Domains.</p>`
        : `<div class="row"><div><label>Domain</label><input name="domain" placeholder="example.com" /></div><button class="fit" data-add>Add domain</button></div>`}
      ${nav('Continue', !d)}</div>`;
  } else if (W.step === 3) {
    const from = W.domain ? `hello@${W.domain.name}` : s.default_from;
    body = `<div class="card"><h2>Send a test email</h2>
      <p class="muted">Goes through the real queue, so this checks the whole path.</p>
      <div class="row"><div><label>To</label><input name="to" type="email" placeholder="you@example.com" /></div>
      <div><label>From</label><input name="from" value="${esc(from)}" /></div></div>
      <div style="margin-top:12px"><button data-send>Send test</button></div>
      <div data-result style="margin-top:14px"></div>
      ${nav('Continue', true)}</div>`;
  } else {
    body = `<div class="card"><h2>You're set</h2>
      <p class="muted">Send from any app with your API key:</p>
      <pre>${esc(curlSnippet())}</pre>
      <p class="muted" style="margin-top:12px">Everything you set here can be changed later in Settings.</p>
      ${nav('Open selfmail')}</div>`;
  }
  root().innerHTML = `<div class="wizard">${head}${body}</div>`;
  const el = root();

  on(el, '[data-back]', 'click', () => { W.step--; wizard(); });
  on(el, '[data-skip]', 'click', () => { W.step++; wizard(); });
  on(el, '[data-copy]', 'click', (e, b) => copy(b.dataset.copy));
  bindRelayTest(el);
  on(el, '[name=mode]', 'change', () => {
    const direct = $('[name=mode]:checked', el).value === 'direct';
    $('[data-relay]', el).classList.toggle('hidden', direct);
    $('[data-direct]', el).classList.toggle('hidden', !direct);
  });
  on(el, '[data-add]', 'click', (e, b) => act(b, async () => {
    W.domain = await post('/domains', { name: val(el, '[name=domain]') });
    wizard();
  }));
  on(el, '[data-verify]', 'click', (e, b) => act(b, async () => { W.domain = await post(`/domains/${W.domain.id}/verify`); wizard(); }));
  on(el, '[data-zone]', 'click', () => download(`/domains/${W.domain.id}/zone`, `${W.domain.name}.zone`));
  on(el, '[data-send]', 'click', (e, b) => act(b, async () => {
    const out = $('[data-result]', el);
    const r = await post('/emails', { to: val(el, '[name=to]'), from: val(el, '[name=from]'), subject: 'selfmail test', html: '<p>It works. This came through <b>selfmail</b>.</p>' });
    out.innerHTML = `<div class="notice info">Queued as #${r.id}. Waiting for the result…</div>`;
    for (let i = 0; i < 25; i++) {
      await new Promise((res) => setTimeout(res, 1500));
      const m = await get('/emails/' + r.id);
      if (['sent', 'delivered', 'failed', 'bounced', 'suppressed', 'deferred'].includes(m.status)) {
        const good = m.status === 'sent' || m.status === 'delivered';
        out.innerHTML = `<div class="notice ${good ? 'ok' : 'bad'}"><b>${esc(m.status)}</b> — ${esc(m.detail || '')}
          ${good ? '<div class="small muted" style="margin-top:4px">Check the inbox (and the spam folder, until DNS is verified).</div>' : ''}</div>`;
        return;
      }
    }
    out.innerHTML = '<div class="notice warn">Still in the queue. Follow it under Emails.</div>';
  }));
  on(el, '[data-next]', 'click', (e, b) => act(b, async () => {
    if (W.step === 0) {
      const direct = $('[name=mode]:checked', el).value === 'direct';
      const patchBody = { delivery_mode: direct ? 'direct' : 'relay', hostname: val(el, '[name=hostname]'), default_from: val(el, '[name=default_from]') };
      if (!direct) Object.assign(patchBody, readRelay(el));
      S.settings = await put('/settings', patchBody);
    } else if (W.step === 1) {
      S.settings = await put('/settings', { public_url: val(el, '[name=public_url]') });
    } else if (W.step === 4) {
      S.settings = await put('/settings', { setup_complete: true });
      W.step = 0;
      return shell();
    }
    W.step++;
    wizard();
  }));
}

function curlSnippet() {
  return `curl -X POST ${location.origin}/v1/emails \\
  -H "Authorization: Bearer $SELFMAIL_API_KEY" \\
  -H "Content-Type: application/json" \\
  -d '{"from": "${(S.settings?.default_from || 'you@example.com').replace(/'/g, '')}",
       "to": "someone@example.com",
       "subject": "Hello",
       "html": "<p>Sent with selfmail</p>"}'`;
}

/* ---------- shell + router ---------- */

const NAV = [
  ['overview', 'Overview'], ['emails', 'Emails'], ['inbound', 'Inbox'], 'sep',
  ['audiences', 'Audiences'], ['broadcasts', 'Broadcasts'], ['templates', 'Templates'], 'sep',
  ['domains', 'Domains'], ['webhooks', 'Webhooks'], ['suppressions', 'Suppressions'], ['keys', 'API keys'], ['settings', 'Settings'],
];

function shell() {
  root().innerHTML = `<div class="app">
    <aside class="side">
      <div class="brand"><span class="dot">✉</span>selfmail</div>
      <nav class="nav">${NAV.map((n) => n === 'sep' ? '<div class="sep"></div>'
        : `<a href="#/${n[0]}" data-nav="${n[0]}">${n[1]}<span data-count="${n[0]}"></span></a>`).join('')}</nav>
      <div class="foot" id="health"></div>
    </aside>
    <main class="main"><div class="wrap" id="page"></div></main></div>`;
  window.onhashchange = route;
  route();
  refreshHealth();
}

async function refreshHealth() {
  try {
    const [h, st] = await Promise.all([fetch('/health').then((r) => r.json()), get('/stats')]);
    S.health = h;
    const el = $('#health');
    if (el) el.innerHTML = `${h.can_send ? '<span style="color:var(--ok)">●</span>' : '<span style="color:var(--bad)">●</span>'}
      ${h.delivery_mode === 'direct' ? 'Direct delivery' : h.smtp_configured ? 'Relay: ' + esc(h.smtp_host) : 'No relay set'}
      <div>v${esc(h.version)}</div>`;
    const badge = $('[data-count=inbound]');
    if (badge) badge.innerHTML = st.inbound_unread ? `<span class="count">${st.inbound_unread}</span>` : '';
  } catch { /* the page itself will report */ }
}

const PAGES = {};

async function route() {
  if (!$('#page')) return;
  const [name, ...rest] = (location.hash.replace(/^#\/?/, '') || 'overview').split('/');
  $$('[data-nav]').forEach((a) => a.classList.toggle('on', a.dataset.nav === name));
  $$('.shade').forEach((s) => s.remove());
  // A fresh element per page: listeners a page attaches die with it.
  const stale = $('#page');
  const page = stale.cloneNode(false);
  stale.replaceWith(page);
  page.innerHTML = '<p class="muted">Loading…</p>';
  try { await (PAGES[name] || PAGES.overview)(page, rest); } catch (e) {
    page.innerHTML = `<div class="notice bad">${esc(e.message)}</div>`;
  }
}

const header = (title, sub, actions = '') => `<div class="head"><div><h1>${esc(title)}</h1>${sub ? `<p class="sub">${sub}</p>` : ''}</div><div class="row" style="justify-content:flex-end">${actions}</div></div>`;

/* ---------- overview ---------- */

PAGES.overview = async (el) => {
  const [st, domains, hooks] = await Promise.all([get('/stats'), get('/domains'), get('/webhooks')]);
  const s = S.settings;
  const l30 = st.last_30_days || {};
  const delivered = (l30.sent || 0) + (l30.delivered || 0);
  const failed = (l30.failed || 0) + (l30.bounced || 0);
  const byDay = Object.fromEntries(st.daily.map((d) => [d.day, d]));
  const days = [...Array(14)].map((_, i) => {
    const day = new Date(Date.now() - (13 - i) * 86400000).toISOString().slice(0, 10);
    return byDay[day] || { day, delivered: 0, failed: 0, opened: 0 };
  });
  const max = Math.max(1, ...days.map((d) => d.delivered + d.failed));
  const checks = [
    [s.delivery_mode === 'direct' || !!s.smtp_host, 'Delivery configured', s.delivery_mode === 'direct' ? 'Direct delivery' : s.smtp_host ? 'Relay: ' + s.smtp_host : 'Set a relay or switch to direct', '#/settings'],
    [domains.length > 0, 'A sending domain added', domains.length ? domains.map((d) => d.name).join(', ') : 'Add one to get DKIM signing', '#/domains'],
    [domains.some((d) => d.status === 'verified'), 'DNS verified (SPF + DKIM)', 'So receivers trust your mail', '#/domains'],
    [!!s.public_url, 'Public URL set', s.public_url || 'Needed for broadcasts, unsubscribe and tracking', '#/settings'],
    [hooks.length > 0, 'A webhook (optional)', 'Get delivery, bounce and inbound events pushed to your app', '#/webhooks'],
  ];
  el.innerHTML = header('Overview', 'Last 30 days', '<button data-compose>Send an email</button>') + `
    ${st.webhook_failures ? `<div class="notice warn">${st.webhook_failures} webhook deliveries failed this week. <a href="#/webhooks">See webhooks</a></div>` : ''}
    <div class="grid g4" style="margin-bottom:16px">
      <div class="stat"><div class="n">${num(delivered)}</div><div class="l">Delivered</div></div>
      <div class="stat"><div class="n" style="color:${failed ? 'var(--bad)' : 'inherit'}">${num(failed)}</div><div class="l">Failed or bounced</div></div>
      <div class="stat"><div class="n">${num(st.queue)}</div><div class="l">In the queue${st.scheduled ? ` · ${num(st.scheduled)} scheduled` : ''}</div></div>
      <div class="stat"><div class="n">${num(st.inbound_7_days)}</div><div class="l">Received this week${st.inbound_unread ? ` · <a href="#/inbound">${st.inbound_unread} unread</a>` : ''}</div></div>
    </div>
    <div class="grid g2">
      <div class="card"><h3>Last 14 days</h3>
        ${st.daily.length ? `<div class="bars">${days.map((d) => `<div class="b" title="${esc(d.day)}: ${d.delivered} delivered, ${d.failed} failed, ${d.opened} opened">
          <div class="seg" style="height:${(d.delivered / max) * 100}%;background:var(--ok)"></div>
          <div class="seg" style="height:${(d.failed / max) * 100}%;background:var(--bad)"></div></div>`).join('')}</div>
          <div class="legend"><span><i style="background:var(--ok)"></i>delivered</span><span><i style="background:var(--bad)"></i>failed</span></div>`
          : '<div class="empty">Nothing sent yet.</div>'}
      </div>
      <div class="card"><h3>Setup</h3><ul class="check-list">${checks.map(([ok, t, d, href]) => `<li>
        <span class="ic ${ok ? 'ok' : 'todo'}">${ok ? '✓' : ''}</span>
        <div><a href="${href}" style="color:inherit;text-decoration:none"><b>${esc(t)}</b></a><div class="small muted">${esc(d)}</div></div></li>`).join('')}</ul></div>
    </div>
    <div class="grid g3">
      <div class="stat"><div class="n">${num(st.contacts)}</div><div class="l">Subscribed contacts · ${num(st.audiences)} ${st.audiences === 1 ? 'audience' : 'audiences'}</div></div>
      <div class="stat"><div class="n">${num(st.broadcasts_sent)}</div><div class="l">Broadcasts sent</div></div>
      <div class="stat"><div class="n">${num(st.suppressed)}</div><div class="l">Suppressed addresses</div></div>
    </div>
    <div class="card"><div class="between"><h3>Send from your app</h3><button class="ghost sm" data-copy-curl>Copy</button></div><pre>${esc(curlSnippet())}</pre></div>`;
  on(el, '[data-compose]', 'click', () => compose());
  on(el, '[data-copy-curl]', 'click', () => copy(curlSnippet()));
};

/* ---------- emails ---------- */

async function compose(prefill = {}) {
  const templates = await get('/templates').catch(() => []);
  const m = modal(`<h2>Send an email</h2>
    <div class="row"><div><label>From</label><input name="from" value="${esc(prefill.from || S.settings.default_from)}" /></div>
      <div><label>To</label><input name="to" value="${esc(prefill.to || '')}" placeholder="a@example.com, b@example.com" /></div></div>
    <label>Template (optional)</label><select name="template"><option value="">— none —</option>${templates.map((t) => `<option value="${t.id}">${esc(t.name)}</option>`).join('')}</select>
    <div data-vars class="hidden"><label>Variables (JSON)</label><textarea name="variables" class="code" style="min-height:80px">{}</textarea></div>
    <label>Subject</label><input name="subject" />
    <label>Body (HTML)</label><textarea name="html" class="code" style="min-height:160px" placeholder="<p>Hello</p>"></textarea>
    <div class="row"><div><label>Send at (optional)</label><input name="at" type="datetime-local" /></div>
      <label class="inline fit"><input type="checkbox" name="opens" /> Track opens</label>
      <label class="inline fit"><input type="checkbox" name="clicks" /> Track clicks</label></div>
    <div class="row" style="margin-top:16px"><button class="fit" data-go>Send</button><button class="ghost fit" data-close>Cancel</button></div>`);
  on(m, '[name=template]', 'change', (e, s) => $('[data-vars]', m).classList.toggle('hidden', !s.value));
  on(m, '[data-go]', 'click', (e, b) => act(b, async () => {
    const body = {
      from: val(m, '[name=from]'), to: val(m, '[name=to]').split(',').map((s) => s.trim()).filter(Boolean),
      subject: val(m, '[name=subject]') || undefined, html: val(m, '[name=html]') || undefined,
      track_opens: $('[name=opens]', m).checked, track_clicks: $('[name=clicks]', m).checked,
    };
    const t = val(m, '[name=template]');
    if (t) { body.template = Number(t); body.variables = JSON.parse(val(m, '[name=variables]') || '{}'); }
    const at = val(m, '[name=at]');
    if (at) body.scheduled_at = new Date(at).toISOString();
    const r = await post('/emails', body);
    m.remove();
    toast(`Email #${r.id} ${r.status}`, 'ok');
    if (location.hash.startsWith('#/emails')) route(); else go('#/emails');
  }));
}

PAGES.emails = async (el) => {
  const q = { status: '', q: '' };
  el.innerHTML = header('Emails', 'Everything sent through selfmail, with what happened to it.', '<button data-compose>Send an email</button>') + `
    <div class="card" style="padding:12px"><div class="row">
      <div><input data-q placeholder="Search address or subject" /></div>
      <div class="fit"><select data-status>${['', 'queued', 'scheduled', 'deferred', 'sent', 'delivered', 'failed', 'bounced', 'suppressed', 'canceled']
        .map((s) => `<option value="${s}">${s || 'Any status'}</option>`).join('')}</select></div></div></div>
    <div class="card tight"><div class="table-wrap"><table><thead><tr><th>To</th><th>Subject</th><th>Status</th><th class="right">Opens · Clicks</th><th>When</th></tr></thead><tbody data-rows></tbody></table></div>
      <div data-more class="empty hidden"><button class="ghost sm">Load more</button></div></div>`;
  let before = null;
  const load = async (reset) => {
    if (reset) { before = null; $('[data-rows]', el).innerHTML = ''; }
    const p = new URLSearchParams({ limit: 50 });
    if (q.status) p.set('status', q.status);
    if (q.q) p.set('q', q.q);
    if (before) p.set('before', before);
    const r = await get('/emails?' + p);
    const rows = $('[data-rows]', el);
    if (reset && !r.data.length) rows.innerHTML = '<tr><td colspan="5" class="empty">No emails yet.</td></tr>';
    rows.insertAdjacentHTML('beforeend', r.data.map((m) => `<tr class="click" data-id="${m.id}">
      <td>${addrs(m.to.concat(m.cc))}${m.broadcast_id ? ' <span class="pill">broadcast</span>' : ''}</td>
      <td>${esc(m.subject)}</td><td>${pill(m.status)}</td>
      <td class="right muted">${m.track_opens || m.opens ? m.opens : '–'} · ${m.track_clicks || m.clicks ? m.clicks : '–'}</td>
      <td class="muted small" title="${esc(when(m.created_at))}">${esc(ago(m.created_at))}</td></tr>`).join(''));
    before = r.next_before;
    $('[data-more]', el).classList.toggle('hidden', !before);
  };
  let t;
  $('[data-q]', el).oninput = (e) => { clearTimeout(t); t = setTimeout(() => { q.q = e.target.value.trim(); load(true); }, 250); };
  $('[data-status]', el).onchange = (e) => { q.status = e.target.value; load(true); };
  $('[data-more] button', el).onclick = () => load(false);
  el.addEventListener('click', (e) => { const tr = e.target.closest('tr[data-id]'); if (tr) emailDetail(tr.dataset.id); });
  on(el, '[data-compose]', 'click', () => compose());
  await load(true);
};

async function emailDetail(id) {
  const m = await get('/emails/' + id);
  const d = drawer(`<div class="between"><h2 style="margin:0">${esc(m.subject)}</h2><button class="ghost sm" data-close>Close</button></div>
    <p style="margin:8px 0 16px">${pill(m.status)} <span class="muted small">#${m.id}</span></p>
    ${m.detail ? `<div class="notice ${['failed', 'bounced'].includes(m.status) ? 'bad' : m.status === 'deferred' ? 'warn' : 'info'} small">${esc(m.detail)}</div>` : ''}
    <dl class="kv">
      <dt>From</dt><dd>${esc(m.from)}</dd><dt>To</dt><dd>${addrs(m.to)}</dd>
      ${m.cc.length ? `<dt>Cc</dt><dd>${addrs(m.cc)}</dd>` : ''}${m.bcc.length ? `<dt>Bcc</dt><dd>${addrs(m.bcc)}</dd>` : ''}
      ${m.reply_to.length ? `<dt>Reply-To</dt><dd>${addrs(m.reply_to)}</dd>` : ''}
      <dt>Created</dt><dd>${esc(when(m.created_at))}</dd>
      ${m.scheduled_at ? `<dt>Scheduled</dt><dd>${esc(when(m.scheduled_at))}</dd>` : ''}
      ${m.sent_at ? `<dt>Handed off</dt><dd>${esc(when(m.sent_at))}</dd>` : ''}
      ${m.next_attempt_at && m.status === 'deferred' ? `<dt>Next attempt</dt><dd>${esc(when(m.next_attempt_at))}</dd>` : ''}
      <dt>Attempts</dt><dd>${m.attempts}</dd>
      ${m.message_id ? `<dt>Message-ID</dt><dd class="mono">${esc(m.message_id)}</dd>` : ''}
      ${m.tags.length ? `<dt>Tags</dt><dd>${m.tags.map((t) => `<span class="tag">${esc(t.name)}${t.value ? '=' + esc(t.value) : ''}</span>`).join('')}</dd>` : ''}
      ${m.track_opens || m.track_clicks ? `<dt>Engagement</dt><dd>${m.opens} opens · ${m.clicks} clicks</dd>` : ''}
    </dl>
    <div class="row" style="margin:16px 0">
      ${['scheduled', 'queued', 'deferred'].includes(m.status) ? '<button class="danger fit" data-cancel>Cancel</button>' : ''}
      ${m.status === 'deferred' ? '<button class="fit" data-retry>Retry now</button>' : ''}</div>
    <h3>Timeline</h3>
    <ul class="timeline">${m.events.map((e) => `<li><b>${esc(e.type.replace('email.', '').replace('contact.', ''))}</b>
      <span class="muted small">${esc(when(e.created_at))}</span>
      ${e.data.reason || e.data.detail || e.data.link ? `<div class="small muted">${esc(e.data.reason || e.data.detail || e.data.link)}</div>` : ''}</li>`).join('') || '<li class="muted">No events recorded.</li>'}</ul>
    ${m.html ? `<h3 style="margin-top:18px">Content</h3>${mailFrame(m.html, true)}` : m.text ? `<h3 style="margin-top:18px">Content</h3><pre>${esc(m.text)}</pre>` : ''}
    ${!m.html && !m.text && ['sent', 'delivered', 'failed', 'bounced'].includes(m.status) ? '<p class="faint small" style="margin-top:14px">The body is dropped once an email is done — this is a log, not an archive.</p>' : ''}`);
  on(d, '[data-cancel]', 'click', (e, b) => act(b, async () => { await post(`/emails/${id}/cancel`); d.remove(); toast('Canceled', 'ok'); route(); }));
  on(d, '[data-retry]', 'click', (e, b) => act(b, async () => { await post(`/emails/${id}/retry`); d.remove(); toast('Retrying', 'ok'); setTimeout(route, 1500); }));
}

/* ---------- inbox ---------- */

PAGES.inbound = async (el) => {
  const domains = await get('/domains');
  const inbound = domains.filter((d) => d.inbound);
  el.innerHTML = header('Inbox', 'Mail received over SMTP for your domains.') + `
    ${inbound.length ? '' : '<div class="notice info">No domain receives mail yet. Add one under <a href="#/domains">Domains</a> and point its MX record here.</div>'}
    <div class="card" style="padding:12px"><input data-q placeholder="Search sender, recipient or subject" /></div>
    <div class="card tight"><div class="table-wrap"><table><thead><tr><th>From</th><th>To</th><th>Subject</th><th class="right">Size</th><th>Received</th></tr></thead><tbody data-rows></tbody></table></div>
    <div data-more class="empty hidden"><button class="ghost sm">Load more</button></div></div>`;
  let before = null; let q = '';
  const load = async (reset) => {
    if (reset) { before = null; $('[data-rows]', el).innerHTML = ''; }
    const p = new URLSearchParams({ limit: 50 });
    if (q) p.set('q', q);
    if (before) p.set('before', before);
    const r = await get('/inbound?' + p);
    if (reset && !r.data.length) $('[data-rows]', el).innerHTML = '<tr><td colspan="5" class="empty">Nothing received yet.</td></tr>';
    $('[data-rows]', el).insertAdjacentHTML('beforeend', r.data.map((m) => `<tr class="click" data-id="${m.id}" style="${m.read ? '' : 'font-weight:650'}">
      <td>${esc(m.from || m.mail_from || '(unknown)')}</td><td>${addrs(m.rcpt_to)}</td><td>${esc(m.subject || '(no subject)')}</td>
      <td class="right muted">${size(m.size)}</td><td class="muted small" title="${esc(when(m.created_at))}">${esc(ago(m.created_at))}</td></tr>`).join(''));
    before = r.next_before;
    $('[data-more]', el).classList.toggle('hidden', !before);
  };
  let t;
  $('[data-q]', el).oninput = (e) => { clearTimeout(t); t = setTimeout(() => { q = e.target.value.trim(); load(true); }, 250); };
  $('[data-more] button', el).onclick = () => load(false);
  el.addEventListener('click', (e) => { const tr = e.target.closest('tr[data-id]'); if (tr) inboundDetail(tr.dataset.id, tr); });
  await load(true);
};

async function inboundDetail(id, row) {
  const m = await get('/inbound/' + id);
  if (row) row.style.fontWeight = '';
  refreshHealth();
  const d = drawer(`<div class="between"><h2 style="margin:0">${esc(m.subject || '(no subject)')}</h2><button class="ghost sm" data-close>Close</button></div>
    <dl class="kv" style="margin:14px 0">
      <dt>From</dt><dd>${esc(m.from || '')} <span class="faint small">envelope: ${esc(m.mail_from || '<>')}</span></dd>
      <dt>To</dt><dd>${esc(m.to || '')}</dd>${m.cc ? `<dt>Cc</dt><dd>${esc(m.cc)}</dd>` : ''}
      <dt>Delivered to</dt><dd>${addrs(m.rcpt_to)}</dd>
      <dt>Received</dt><dd>${esc(when(m.created_at))} from ${esc(m.helo || '?')} (${esc(m.remote_addr || '?')}) ${m.tls ? pill('sent', 'TLS') : pill('deferred', 'no TLS')}</dd>
      <dt>Size</dt><dd>${size(m.size)}</dd>
    </dl>
    ${m.attachments?.length ? `<h3>Attachments</h3><div style="margin-bottom:14px">${m.attachments.map((a) =>
      `<button class="ghost sm" data-att="${a.index}" data-name="${esc(a.filename || 'attachment')}">${esc(a.filename || 'attachment')} · ${size(a.size)}</button> `).join('')}</div>` : ''}
    <div class="tabs"><button class="on" data-tab="html">HTML</button><button data-tab="text">Text</button><button data-tab="headers">Headers</button></div>
    <div data-pane="html">${m.html ? `<label class="inline small"><input type="checkbox" data-imgs /> Load remote images <span class="faint">(tells the sender you opened it)</span></label><div data-frame>${mailFrame(m.html)}</div>` : '<p class="muted">No HTML part.</p>'}</div>
    <div data-pane="text" class="hidden"><pre>${esc(m.text || '(no text part)')}</pre></div>
    <div data-pane="headers" class="hidden"><pre>${esc((m.headers || []).map((h) => h.name + ': ' + h.value).join('\n'))}</pre></div>
    <div class="row" style="margin-top:16px"><button class="ghost fit" data-eml>Download .eml</button><button class="ghost fit" data-reply>Reply</button><button class="danger fit" data-del>Delete</button></div>`);
  on(d, '[data-tab]', 'click', (e, b) => {
    $$('[data-tab]', d).forEach((x) => x.classList.toggle('on', x === b));
    $$('[data-pane]', d).forEach((p) => p.classList.toggle('hidden', p.dataset.pane !== b.dataset.tab));
  });
  on(d, '[data-imgs]', 'change', (e, c) => { $('[data-frame]', d).innerHTML = mailFrame(m.html, c.checked); });
  on(d, '[data-att]', 'click', (e, b) => download(`/inbound/${id}/attachments/${b.dataset.att}`, b.dataset.name));
  on(d, '[data-eml]', 'click', () => download(`/inbound/${id}/raw`, `message-${id}.eml`));
  on(d, '[data-reply]', 'click', () => { d.remove(); compose({ to: m.from || m.mail_from, from: (m.rcpt_to || [])[0] }); });
  on(d, '[data-del]', 'click', (e, b) => act(b, async () => {
    if (!confirm('Delete this message?')) return;
    await del('/inbound/' + id); d.remove(); route();
  }));
}

/* ---------- domains ---------- */

PAGES.domains = async (el) => {
  const list = await get('/domains');
  const s = S.settings;
  el.innerHTML = header('Domains', 'Each domain gets its own DKIM key. Publish the records below and receivers can verify your mail.') + `
    <div class="card"><div class="row"><div><label>Add a domain</label><input data-name placeholder="example.com" /></div>
      <label class="inline fit"><input type="checkbox" data-in checked /> Receive mail for it</label>
      <button class="fit" data-add>Add</button></div></div>
    ${s.delivery_mode === 'direct' ? `<div class="notice warn small">Direct delivery also needs <b>reverse DNS</b>: ask your host to set the PTR record of this server's IP to <code>${esc(s.hostname)}</code>. It cannot be set from your domain's DNS.</div>` : ''}
    ${list.map((d) => `<div class="card" data-domain="${d.id}">
      <div class="between"><div><b style="font-size:1.1rem">${esc(d.name)}</b> ${pill(d.status)}
        <span class="small muted" style="margin-left:6px">${['spf', 'dkim', 'dmarc', 'mx'].map((k) => `${d.checks[k] ? '✓' : '·'} ${k.toUpperCase()}`).join('&nbsp;&nbsp;')}</span></div>
        <div class="row" style="justify-content:flex-end">
          <label class="inline fit small" style="margin:0"><input type="checkbox" data-inbound ${d.inbound ? 'checked' : ''} /> Receive</label>
          <button class="ghost sm fit" data-zone>Zone file</button><button class="sm fit" data-verify>Check DNS</button><button class="danger sm fit" data-del>Remove</button></div></div>
      <p class="faint small" style="margin:6px 0 12px">${d.last_checked_at ? 'Last checked ' + esc(ago(d.last_checked_at)) : 'Not checked yet'}</p>
      ${recordsTable(d)}</div>`).join('') || '<div class="card empty">No domains yet. Add the one you send from.</div>'}`;
  on(el, '[data-copy]', 'click', (e, b) => copy(b.dataset.copy));
  on(el, '[data-add]', 'click', (e, b) => act(b, async () => {
    const d = await post('/domains', { name: val(el, '[data-name]'), inbound: $('[data-in]', el).checked });
    toast(`${d.name} added — now publish its records`, 'ok'); route();
  }));
  const id = (n) => n.closest('[data-domain]').dataset.domain;
  on(el, '[data-verify]', 'click', (e, b) => act(b, async () => {
    const d = await post(`/domains/${id(b)}/verify`);
    toast(d.status === 'verified' ? `${d.name} is verified` : `${d.name}: some records are still missing`, d.status === 'verified' ? 'ok' : '');
    route();
  }));
  on(el, '[data-zone]', 'click', (e, b) => {
    const d = list.find((x) => String(x.id) === id(b));
    download(`/domains/${d.id}/zone`, `${d.name}.zone`);
  });
  on(el, '[data-inbound]', 'change', (e, c) => act(null, async () => { await patch(`/domains/${id(c)}`, { inbound: c.checked }); route(); }));
  on(el, '[data-del]', 'click', (e, b) => act(b, async () => {
    if (!confirm('Remove this domain? Its DKIM key is deleted and mail for it is no longer accepted.')) return;
    await del('/domains/' + id(b)); route();
  }));
};

/* ---------- audiences & contacts ---------- */

PAGES.audiences = async (el, [aid]) => {
  if (aid) return audience(el, aid);
  const list = await get('/audiences');
  el.innerHTML = header('Audiences', 'Lists of contacts you send broadcasts to.') + `
    <div class="card"><div class="row"><div><label>New audience</label><input data-name placeholder="Newsletter" /></div><button class="fit" data-add>Create</button></div></div>
    <div class="card tight"><table><thead><tr><th>Name</th><th class="right">Subscribed</th><th class="right">Total</th><th>Created</th></tr></thead><tbody>
    ${list.map((a) => `<tr class="click" data-href="#/audiences/${a.id}"><td><b>${esc(a.name)}</b></td><td class="right">${num(a.subscribed)}</td>
      <td class="right muted">${num(a.contacts)}</td><td class="muted small">${esc(when(a.created_at))}</td></tr>`).join('')
      || '<tr><td colspan="4" class="empty">No audiences yet.</td></tr>'}</tbody></table></div>`;
  on(el, '[data-href]', 'click', (e, tr) => go(tr.dataset.href));
  on(el, '[data-add]', 'click', (e, b) => act(b, async () => { const a = await post('/audiences', { name: val(el, '[data-name]') }); go('#/audiences/' + a.id); }));
};

async function audience(el, aid) {
  const [list, tagList] = await Promise.all([get('/audiences'), get(`/audiences/${aid}/tags`)]);
  const a = list.find((x) => String(x.id) === String(aid));
  if (!a) throw new Error('No such audience.');
  el.innerHTML = header(a.name, `${num(a.subscribed)} subscribed · ${num(a.contacts)} total · <a href="#/audiences">all audiences</a>`,
    '<button class="ghost" data-export>Export CSV</button><button class="ghost" data-import>Import</button><button data-new>Add contact</button>') + `
    <div class="card" style="padding:12px"><div class="row">
      <div><input data-q placeholder="Search email or name" /></div>
      <div class="fit"><select data-tag><option value="">Any tag</option>${tagList.map((t) => `<option>${esc(t.tag)}</option>`).join('')}</select></div>
      <div class="fit"><select data-status><option value="">Everyone</option><option value="subscribed">Subscribed</option><option value="unsubscribed">Unsubscribed</option></select></div></div></div>
    <div class="card tight"><div class="table-wrap"><table><thead><tr><th>Email</th><th>Name</th><th>Tags</th><th>Status</th><th>Added</th><th></th></tr></thead><tbody data-rows></tbody></table></div>
    <div data-more class="empty hidden"><button class="ghost sm">Load more</button></div></div>
    <div class="row"><button class="ghost fit sm" data-rename>Rename</button><button class="danger fit sm" data-del>Delete audience</button></div>`;
  const f = { q: '', tag: '', status: '' }; let before = null;
  const load = async (reset) => {
    if (reset) { before = null; $('[data-rows]', el).innerHTML = ''; }
    const p = new URLSearchParams({ limit: 100 });
    Object.entries(f).forEach(([k, v]) => v && p.set(k, v));
    if (before) p.set('before', before);
    const r = await get(`/audiences/${aid}/contacts?` + p);
    if (reset && !r.data.length) $('[data-rows]', el).innerHTML = '<tr><td colspan="6" class="empty">No contacts here.</td></tr>';
    $('[data-rows]', el).insertAdjacentHTML('beforeend', r.data.map((c) => `<tr data-cid="${c.id}">
      <td>${esc(c.email)}</td><td>${esc([c.first_name, c.last_name].filter(Boolean).join(' '))}</td><td>${tags(c.tags)}</td>
      <td>${c.unsubscribed ? pill('canceled', 'unsubscribed') : pill('sent', 'subscribed')}</td><td class="muted small">${esc(when(c.created_at))}</td>
      <td class="right"><button class="ghost sm" data-toggle="${c.unsubscribed ? 0 : 1}">${c.unsubscribed ? 'Resubscribe' : 'Unsubscribe'}</button>
        <button class="ghost sm" data-rm>Delete</button></td></tr>`).join(''));
    before = r.next_before;
    $('[data-more]', el).classList.toggle('hidden', !before);
  };
  let t;
  $('[data-q]', el).oninput = (e) => { clearTimeout(t); t = setTimeout(() => { f.q = e.target.value.trim(); load(true); }, 250); };
  $('[data-tag]', el).onchange = (e) => { f.tag = e.target.value; load(true); };
  $('[data-status]', el).onchange = (e) => { f.status = e.target.value; load(true); };
  $('[data-more] button', el).onclick = () => load(false);
  el.addEventListener('click', (e) => {
    const b = e.target.closest('button'); const tr = e.target.closest('[data-cid]');
    if (!b || !tr) return;
    if (b.dataset.toggle !== undefined) act(b, async () => {
      if (b.dataset.toggle === '0' && !confirm('Resubscribe this contact? Only do this if they asked to be added back.')) return;
      await patch(`/audiences/${aid}/contacts/${tr.dataset.cid}`, { unsubscribed: b.dataset.toggle === '1' }); load(true);
    });
    if (b.dataset.rm !== undefined) act(b, async () => { if (!confirm('Delete this contact?')) return; await del(`/audiences/${aid}/contacts/${tr.dataset.cid}`); tr.remove(); });
  });
  on(el, '[data-export]', 'click', () => download(`/audiences/${aid}/export`, `${a.name}.csv`));
  on(el, '[data-new]', 'click', () => {
    const m = modal(`<h2>Add contact</h2>
      <label>Email</label><input name="email" type="email" />
      <div class="row"><div><label>First name</label><input name="first" /></div><div><label>Last name</label><input name="last" /></div></div>
      <label>Tags</label><input name="tags" placeholder="vip, beta" />
      <label>Extra fields (JSON, usable as template variables)</label><textarea name="data" class="code" style="min-height:70px">{}</textarea>
      <div class="row" style="margin-top:14px"><button class="fit" data-go>Add</button><button class="ghost fit" data-close>Cancel</button></div>`);
    on(m, '[data-go]', 'click', (e, b) => act(b, async () => {
      await post(`/audiences/${aid}/contacts`, {
        email: val(m, '[name=email]'), first_name: val(m, '[name=first]') || undefined, last_name: val(m, '[name=last]') || undefined,
        tags: val(m, '[name=tags]').split(',').map((s) => s.trim()).filter(Boolean), data: JSON.parse(val(m, '[name=data]') || '{}'),
      });
      m.remove(); route();
    }));
  });
  on(el, '[data-import]', 'click', () => importContacts(aid));
  on(el, '[data-rename]', 'click', (e, b) => act(b, async () => {
    const name = prompt('New name', a.name); if (!name) return;
    await patch('/audiences/' + aid, { name }); route();
  }));
  on(el, '[data-del]', 'click', (e, b) => act(b, async () => {
    if (!confirm(`Delete "${a.name}" and all ${a.contacts} contacts in it?`)) return;
    await del('/audiences/' + aid); go('#/audiences');
  }));
  await load(true);
}

// A small CSV reader: quoted fields, escaped quotes, commas or semicolons.
function parseCSV(text) {
  const firstLine = text.split(/\r?\n/, 1)[0] || '';
  const sep = (firstLine.match(/;/g) || []).length > (firstLine.match(/,/g) || []).length ? ';' : ',';
  const rows = []; let row = []; let field = ''; let quoted = false;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (quoted) {
      if (c === '"' && text[i + 1] === '"') { field += '"'; i++; } else if (c === '"') quoted = false; else field += c;
    } else if (c === '"') quoted = true;
    else if (c === sep) { row.push(field); field = ''; }
    else if (c === '\n' || c === '\r') { if (c === '\r' && text[i + 1] === '\n') i++; row.push(field); rows.push(row); row = []; field = ''; }
    else field += c;
  }
  if (field || row.length) { row.push(field); rows.push(row); }
  return rows.filter((r) => r.some((x) => x.trim()));
}

function csvToContacts(text) {
  const rows = parseCSV(text);
  if (!rows.length) return [];
  const norm = (h) => h.trim().toLowerCase().replace(/[\s-]+/g, '_');
  let head = rows[0].map(norm);
  const hasHeader = head.some((h) => ['email', 'e_mail', 'email_address', 'mail'].includes(h));
  if (!hasHeader) head = ['email', 'first_name', 'last_name'];
  const pick = (h) => ({ e_mail: 'email', email_address: 'email', mail: 'email', firstname: 'first_name', first: 'first_name', given_name: 'first_name',
    lastname: 'last_name', last: 'last_name', surname: 'last_name', family_name: 'last_name' }[h] || h);
  return rows.slice(hasHeader ? 1 : 0).map((r) => {
    const c = {}; const data = {};
    head.forEach((h, i) => {
      const k = pick(h); const v = (r[i] ?? '').trim();
      if (!v) return;
      if (['email', 'first_name', 'last_name'].includes(k)) c[k] = v;
      else if (k === 'tags') c.tags = v.split(/[;|,]/).map((s) => s.trim()).filter(Boolean);
      // Columns from our own export. An old export must never resubscribe
      // anyone, so only "unsubscribed: yes" is carried over.
      else if (k === 'unsubscribed') { if (/^(true|1|yes)$/i.test(v)) c.unsubscribed = true; }
      else if (k === 'created_at') { /* set by selfmail */ }
      else data[k] = v;
    });
    // Sending `data` replaces a contact's saved fields, so only send it when
    // the file has some.
    if (Object.keys(data).length) c.data = data;
    return c;
  }).filter((c) => c.email);
}

function importContacts(aid) {
  const m = modal(`<h2>Import contacts</h2>
    <p class="muted small">CSV with a header row. Recognised columns: <code>email</code>, <code>first_name</code>, <code>last_name</code>, <code>tags</code> (separated by <code>;</code>). Any other column becomes a template variable.
    Existing contacts are updated; unsubscribed ones stay unsubscribed.</p>
    <input type="file" accept=".csv,text/csv" data-file />
    <label>…or paste</label><textarea data-text class="code" style="min-height:140px" placeholder="email,first_name,last_name,tags&#10;ada@example.com,Ada,Lovelace,vip;beta"></textarea>
    <p data-preview class="small muted"></p>
    <div class="row" style="margin-top:12px"><button class="fit" data-go disabled>Import</button><button class="ghost fit" data-close>Cancel</button></div>`, { wide: true });
  let contacts = [];
  const refresh = () => {
    contacts = csvToContacts($('[data-text]', m).value);
    $('[data-preview]', m).textContent = contacts.length ? `${contacts.length} contacts ready — first: ${contacts[0].email}` : '';
    $('[data-go]', m).disabled = !contacts.length;
  };
  $('[data-text]', m).oninput = refresh;
  $('[data-file]', m).onchange = async (e) => { $('[data-text]', m).value = await e.target.files[0].text(); refresh(); };
  on(m, '[data-go]', 'click', (e, b) => act(b, async () => {
    const r = await post(`/audiences/${aid}/contacts`, contacts);
    m.remove();
    toast(`${r.created} added, ${r.updated} updated${r.skipped.length ? `, ${r.skipped.length} skipped (bad address)` : ''}`, 'ok');
    route();
  }));
}

/* ---------- broadcasts ---------- */

PAGES.broadcasts = async (el, [bid]) => {
  if (bid) return broadcast(el, bid);
  const list = await get('/broadcasts');
  el.innerHTML = header('Broadcasts', 'One email to an audience, personalised for each contact.', '<button data-new>New broadcast</button>') + `
    <div class="card tight"><div class="table-wrap"><table><thead><tr><th>Name</th><th>Audience</th><th>Status</th><th class="right">Delivered</th><th class="right">Opened</th><th class="right">Clicked</th><th>Date</th></tr></thead><tbody>
    ${list.map((b) => `<tr class="click" data-href="#/broadcasts/${b.id}"><td><b>${esc(b.name)}</b><div class="small muted">${esc(b.subject)}</div></td>
      <td>${esc(b.audience || '—')}${b.tag ? ` <span class="tag">${esc(b.tag)}</span>` : ''}</td><td>${pill(b.status)}</td>
      <td class="right">${num(b.stats.delivered)}</td><td class="right">${b.stats.delivered ? b.stats.open_rate + '%' : '–'}</td>
      <td class="right">${b.stats.delivered ? b.stats.click_rate + '%' : '–'}</td>
      <td class="muted small">${esc(when(b.finished_at || b.scheduled_at || b.updated_at))}</td></tr>`).join('')
      || '<tr><td colspan="7" class="empty">No broadcasts yet.</td></tr>'}</tbody></table></div></div>`;
  on(el, '[data-href]', 'click', (e, tr) => go(tr.dataset.href));
  on(el, '[data-new]', 'click', (e, b) => act(b, async () => { const r = await post('/broadcasts', { name: 'Untitled broadcast' }); go('#/broadcasts/' + r.id); }));
};

const SAMPLE = { first_name: 'Ada', last_name: 'Lovelace', email: 'ada@example.com', unsubscribe_url: '#unsubscribe' };

async function broadcast(el, id) {
  const b = await get('/broadcasts/' + id);
  if (b.status !== 'draft') return broadcastReport(el, b);
  const [auds, templates] = await Promise.all([get('/audiences'), get('/templates')]);
  el.innerHTML = header(b.name, '<a href="#/broadcasts">All broadcasts</a> · draft') + `
    ${S.settings.public_url ? '' : '<div class="notice warn">Set a <b>public URL</b> in <a href="#/settings">Settings</a> before sending: every broadcast carries an unsubscribe link and it must be reachable.</div>'}
    <div class="grid g2">
      <div class="card">
        <label>Name (internal)</label><input name="name" value="${esc(b.name)}" />
        <div class="row"><div><label>Audience</label><select name="audience"><option value="">Choose…</option>${auds.map((a) => `<option value="${a.id}" ${a.id === b.audience_id ? 'selected' : ''}>${esc(a.name)} (${num(a.subscribed)})</option>`).join('')}</select></div>
          <div><label>Only contacts tagged</label><select name="tag"><option value="">Everyone</option></select></div></div>
        <div class="row"><div><label>From</label><input name="from" value="${esc(b.from)}" /></div><div><label>Reply-To</label><input name="reply_to" value="${esc(b.reply_to || '')}" /></div></div>
        <label>Subject</label><input name="subject" value="${esc(b.subject)}" placeholder="Hi {{first_name | there}}" />
        <div class="between"><label>HTML</label>${templates.length ? `<select name="tpl" style="width:auto;margin-top:8px"><option value="">Start from a template…</option>${templates.map((t) => `<option value="${t.id}">${esc(t.name)}</option>`).join('')}</select>` : ''}</div>
        <textarea name="html" class="code">${esc(b.html || '')}</textarea>
        <p class="hint">Variables: <code>{{first_name}}</code> <code>{{last_name}}</code> <code>{{email}}</code>, any imported column, and <code>{{unsubscribe_url}}</code> (added as a footer if you leave it out).
          Fallbacks: <code>{{first_name | there}}</code>.</p>
        <label class="inline"><input type="checkbox" name="opens" ${b.track_opens ? 'checked' : ''} /> Track opens</label>
        <label class="inline"><input type="checkbox" name="clicks" ${b.track_clicks ? 'checked' : ''} /> Track clicks</label>
      </div>
      <div class="card"><div class="between"><h3>Preview</h3><span class="small faint">as ${esc(SAMPLE.first_name)}</span></div>
        <p data-psubj style="font-weight:650"></p><div data-pv></div></div>
    </div>
    <div class="card"><div class="row">
      <button class="ghost fit" data-save>Save draft</button><button class="ghost fit" data-test>Send a test</button>
      <div class="fit" style="flex:1"></div>
      <input type="datetime-local" name="at" class="fit" style="width:auto" /><button class="ghost fit" data-schedule>Schedule</button>
      <button class="fit" data-send>Send now</button><button class="danger fit sm" data-del>Delete</button></div></div>`;
  const loadTags = async () => {
    const aid = val(el, '[name=audience]'); const sel = $('[name=tag]', el);
    sel.innerHTML = '<option value="">Everyone</option>';
    if (!aid) return;
    (await get(`/audiences/${aid}/tags`)).forEach((t) => sel.insertAdjacentHTML('beforeend', `<option ${t.tag === b.tag ? 'selected' : ''}>${esc(t.tag)}</option>`));
  };
  let pt;
  const preview = () => { clearTimeout(pt); pt = setTimeout(async () => {
    const r = await post('/templates/render', { subject: val(el, '[name=subject]'), html: $('[name=html]', el).value, variables: SAMPLE }).catch(() => null);
    if (!r) return;
    $('[data-psubj]', el).textContent = r.subject;
    $('[data-pv]', el).innerHTML = mailFrame(r.html || '<p style="color:#999;font-family:sans-serif">Nothing to preview yet.</p>', true);
  }, 300); };
  const body = () => ({
    name: val(el, '[name=name]'), audience_id: Number(val(el, '[name=audience]')) || undefined, tag: val(el, '[name=tag]'),
    from: val(el, '[name=from]'), reply_to: val(el, '[name=reply_to]'), subject: val(el, '[name=subject]'), html: $('[name=html]', el).value,
    track_opens: $('[name=opens]', el).checked, track_clicks: $('[name=clicks]', el).checked,
  });
  const save = () => patch('/broadcasts/' + id, body());
  $('[name=audience]', el).onchange = loadTags;
  $('[name=html]', el).oninput = preview;
  $('[name=subject]', el).oninput = preview;
  on(el, '[name=tpl]', 'change', (e, s) => act(null, async () => {
    if (!s.value) return;
    const t = await get('/templates/' + s.value);
    if ($('[name=html]', el).value && !confirm('Replace the current content with this template?')) return;
    $('[name=html]', el).value = t.html || ''; if (t.subject) $('[name=subject]', el).value = t.subject; preview();
  }));
  on(el, '[data-save]', 'click', (e, btn) => act(btn, async () => { await save(); toast('Saved', 'ok'); }));
  on(el, '[data-test]', 'click', (e, btn) => act(btn, async () => {
    const to = prompt('Send a test to', localStorage.getItem('selfmail.testTo') || ''); if (!to) return;
    localStorage.setItem('selfmail.testTo', to);
    await save(); const r = await post(`/broadcasts/${id}/test`, { to }); toast(`Test queued (#${r.id})`, 'ok');
  }));
  on(el, '[data-schedule]', 'click', (e, btn) => act(btn, async () => {
    const at = val(el, '[name=at]'); if (!at) { toast('Pick a date and time first', 'bad'); return; }
    await save(); const r = await post(`/broadcasts/${id}/send`, { scheduled_at: new Date(at).toISOString() });
    toast(`Scheduled for ${r.recipients} contacts`, 'ok'); route();
  }));
  on(el, '[data-send]', 'click', (e, btn) => act(btn, async () => {
    await save();
    if (!confirm('Send this broadcast now? It cannot be unsent.')) return;
    const r = await post(`/broadcasts/${id}/send`, {}); toast(`Sending to ${r.recipients} contacts`, 'ok'); route();
  }));
  on(el, '[data-del]', 'click', (e, btn) => act(btn, async () => { if (!confirm('Delete this draft?')) return; await del('/broadcasts/' + id); go('#/broadcasts'); }));
  await loadTags();
  preview();
}

function broadcastReport(el, b) {
  const s = b.stats;
  el.innerHTML = header(b.name, `<a href="#/broadcasts">All broadcasts</a> · ${pill(b.status)} ${b.scheduled_at && b.status === 'scheduled' ? 'for ' + esc(when(b.scheduled_at)) : ''}`,
    ['scheduled', 'sending'].includes(b.status) ? '<button class="danger" data-cancel>Cancel</button>' : '<button class="ghost" data-del>Delete</button>') + `
    <div class="grid g4" style="margin-bottom:16px">
      <div class="stat"><div class="n">${num(b.recipients)}</div><div class="l">Recipients${s.pending ? ` · ${num(s.pending)} in the queue` : ''}</div></div>
      <div class="stat"><div class="n">${num(s.delivered)}</div><div class="l">Delivered${s.failed ? ` · <span style="color:var(--bad)">${num(s.failed)} failed</span>` : ''}</div></div>
      <div class="stat"><div class="n">${b.track_opens ? s.open_rate + '%' : '–'}</div><div class="l">Opened (${num(s.opened)})</div></div>
      <div class="stat"><div class="n">${b.track_clicks ? s.click_rate + '%' : '–'}</div><div class="l">Clicked (${num(s.clicked)})</div></div>
    </div>
    <div class="grid g2">
      <div class="card"><dl class="kv"><dt>Audience</dt><dd>${esc(b.audience || '—')}${b.tag ? ` <span class="tag">${esc(b.tag)}</span>` : ''}</dd>
        <dt>From</dt><dd>${esc(b.from)}</dd><dt>Subject</dt><dd>${esc(b.subject)}</dd>
        <dt>Started</dt><dd>${esc(when(b.started_at) || '—')}</dd><dt>Finished</dt><dd>${esc(when(b.finished_at) || '—')}</dd>
        <dt>Unsubscribed</dt><dd>${num(s.unsubscribed)}</dd><dt>Suppressed</dt><dd>${num(s.suppressed)}</dd></dl>
        <p style="margin-top:14px"><a href="#/emails" data-emails>See the individual emails →</a></p>
        <p class="faint small">Opens are approximate: some mail apps load images for privacy, others block them.</p></div>
      <div class="card"><h3>Content</h3>${mailFrame(b.html || `<pre>${esc(b.text || '')}</pre>`, true)}</div></div>`;
  on(el, '[data-cancel]', 'click', (e, btn) => act(btn, async () => {
    if (!confirm('Stop this broadcast? Emails already sent cannot be recalled.')) return;
    const r = await post(`/broadcasts/${b.id}/cancel`); toast(`Stopped — ${r.emails_canceled} emails canceled`, 'ok'); route();
  }));
  on(el, '[data-del]', 'click', (e, btn) => act(btn, async () => { if (!confirm('Delete this broadcast? Its emails stay in the log.')) return; await del('/broadcasts/' + b.id); go('#/broadcasts'); }));
  if (b.status === 'sending') setTimeout(() => { if (location.hash === '#/broadcasts/' + b.id) route(); }, 4000);
}

/* ---------- templates ---------- */

PAGES.templates = async (el, [tid]) => {
  if (tid) return template(el, tid);
  const list = await get('/templates');
  el.innerHTML = header('Templates', 'Reusable emails. Send one by name with variables from the API.', '<button data-new>New template</button>') + `
    <div class="card tight"><table><thead><tr><th>Name</th><th>Subject</th><th>Variables</th><th>Updated</th></tr></thead><tbody>
    ${list.map((t) => `<tr class="click" data-href="#/templates/${t.id}"><td><b>${esc(t.name)}</b></td><td>${esc(t.subject)}</td>
      <td>${t.variables.map((v) => `<code>${esc(v)}</code>`).join(' ')}</td><td class="muted small">${esc(when(t.updated_at))}</td></tr>`).join('')
      || '<tr><td colspan="4" class="empty">No templates yet.</td></tr>'}</tbody></table></div>`;
  on(el, '[data-href]', 'click', (e, tr) => go(tr.dataset.href));
  on(el, '[data-new]', 'click', () => go('#/templates/new'));
};

async function template(el, tid) {
  const t = tid === 'new' ? { name: '', subject: '', html: '<html><body>\n  <h1>Hi {{ first_name | there }}</h1>\n  <p>…</p>\n</body></html>', text: '', variables: [] } : await get('/templates/' + tid);
  el.innerHTML = header(tid === 'new' ? 'New template' : t.name, '<a href="#/templates">All templates</a>') + `
    <div class="grid g2"><div class="card">
      <label>Name</label><input name="name" value="${esc(t.name)}" placeholder="welcome" />
      <label>Subject</label><input name="subject" value="${esc(t.subject)}" />
      <label>HTML</label><textarea name="html" class="code">${esc(t.html || '')}</textarea>
      <label>Plain text (optional — generated from the HTML if empty)</label><textarea name="text" class="code" style="min-height:90px">${esc(t.text || '')}</textarea>
      <div class="row" style="margin-top:14px"><button class="fit" data-save>Save</button>${tid !== 'new' ? '<button class="danger fit" data-del>Delete</button>' : ''}</div>
    </div><div class="card">
      <label>Preview variables (JSON)</label><textarea name="vars" class="code" style="min-height:80px">{"first_name": "Ada"}</textarea>
      <p data-psubj style="font-weight:650;margin-top:12px"></p><div data-pv></div>
      ${tid !== 'new' ? `<h3 style="margin-top:16px">Send it</h3><pre>${esc(`curl -X POST ${location.origin}/v1/emails \\
  -H "Authorization: Bearer $SELFMAIL_API_KEY" -H "Content-Type: application/json" \\
  -d '{"to": "someone@example.com", "template": "${t.name}", "variables": {${t.variables.map((v) => `"${v}": "…"`).join(', ')}}}'`)}</pre>` : ''}
    </div></div>`;
  let pt;
  const preview = () => { clearTimeout(pt); pt = setTimeout(async () => {
    let vars = {}; try { vars = JSON.parse(val(el, '[name=vars]') || '{}'); } catch { return; }
    const r = await post('/templates/render', { subject: val(el, '[name=subject]'), html: $('[name=html]', el).value, variables: vars }).catch(() => null);
    if (!r) return;
    $('[data-psubj]', el).textContent = r.subject;
    $('[data-pv]', el).innerHTML = mailFrame(r.html, true);
  }, 300); };
  ['html', 'subject', 'vars'].forEach((n) => { $(`[name=${n}]`, el).oninput = preview; });
  on(el, '[data-save]', 'click', (e, b) => act(b, async () => {
    const body = { name: val(el, '[name=name]'), subject: val(el, '[name=subject]'), html: $('[name=html]', el).value || null, text: $('[name=text]', el).value || null };
    if (tid === 'new') { const r = await post('/templates', body); go('#/templates/' + r.id); } else { await put('/templates/' + tid, body); toast('Saved', 'ok'); }
  }));
  on(el, '[data-del]', 'click', (e, b) => act(b, async () => { if (!confirm('Delete this template?')) return; await del('/templates/' + tid); go('#/templates'); }));
  preview();
}

/* ---------- webhooks ---------- */

PAGES.webhooks = async (el) => {
  const [list, types] = await Promise.all([get('/webhooks'), get('/events')]);
  el.innerHTML = header('Webhooks', 'selfmail POSTs events to these URLs, signed per the Standard Webhooks spec.') + `
    <div class="card"><label>Endpoint URL</label><input data-url placeholder="https://app.example.com/hooks/selfmail" />
      <label>Events</label><label class="inline"><input type="checkbox" data-all checked /> All events</label>
      <div data-types class="hidden grid g3">${types.map((t) => `<label class="inline small" style="margin:2px 0"><input type="checkbox" value="${esc(t)}" /> ${esc(t)}</label>`).join('')}</div>
      <div style="margin-top:12px"><button data-add>Add webhook</button></div></div>
    ${list.map((h) => `<div class="card" data-hook="${h.id}"><div class="between">
        <div style="min-width:0"><b class="wrap-any">${esc(h.url)}</b> ${h.enabled ? pill('sent', 'active') : pill('canceled', 'paused')}
          <div class="small muted" style="margin-top:4px">${h.events.map((e) => `<span class="tag">${esc(e)}</span>`).join('')}</div>
          <div class="small muted" style="margin-top:4px">${num(h.deliveries.delivered)} delivered · ${num(h.deliveries.pending)} pending · <span style="${h.deliveries.failed ? 'color:var(--bad)' : ''}">${num(h.deliveries.failed)} failed</span></div></div>
        <div class="row" style="justify-content:flex-end"><button class="ghost sm fit" data-test>Send test</button><button class="ghost sm fit" data-log>Deliveries</button>
          <button class="ghost sm fit" data-toggle>${h.enabled ? 'Pause' : 'Resume'}</button><button class="danger sm fit" data-del>Delete</button></div></div></div>`).join('')
      || '<div class="card empty">No webhooks yet.</div>'}
    <div class="card"><h3>Verifying a delivery</h3><p class="small muted">Each request carries <code>webhook-id</code>, <code>webhook-timestamp</code> and <code>webhook-signature</code>.
      Any Standard Webhooks library (e.g. <code>standardwebhooks</code> on npm/PyPI, or Svix's) verifies them with the secret shown when you add the endpoint.</p></div>`;
  $('[data-all]', el).onchange = (e) => $('[data-types]', el).classList.toggle('hidden', e.target.checked);
  on(el, '[data-add]', 'click', (e, b) => act(b, async () => {
    const events = $('[data-all]', el).checked ? ['*'] : $$('[data-types] input:checked', el).map((c) => c.value);
    const r = await post('/webhooks', { url: val(el, '[data-url]'), events });
    const m = showSecret('Signing secret', r.secret, 'Your endpoint verifies deliveries with this. It is shown once.');
    $('[data-close]', m).addEventListener('click', route);
  }));
  const hid = (n) => n.closest('[data-hook]').dataset.hook;
  on(el, '[data-test]', 'click', (e, b) => act(b, async () => {
    const r = await post(`/webhooks/${hid(b)}/test`);
    toast(r.ok ? `Endpoint answered ${r.status}` : `Failed: ${r.error}`, r.ok ? 'ok' : 'bad');
  }));
  on(el, '[data-toggle]', 'click', (e, b) => act(b, async () => {
    const h = list.find((x) => String(x.id) === hid(b)); await patch('/webhooks/' + h.id, { enabled: !h.enabled }); route();
  }));
  on(el, '[data-del]', 'click', (e, b) => act(b, async () => { if (!confirm('Delete this webhook?')) return; await del('/webhooks/' + hid(b)); route(); }));
  on(el, '[data-log]', 'click', (e, b) => act(b, async () => {
    const log = await get(`/webhooks/${hid(b)}/deliveries`);
    drawer(`<div class="between"><h2 style="margin:0">Deliveries</h2><button class="ghost sm" data-close>Close</button></div>
      <div class="table-wrap" style="margin-top:14px"><table><tr><th>Event</th><th>Status</th><th>Attempts</th><th>Response</th><th>When</th></tr>
      ${log.map((d) => `<tr><td>${esc(d.event)}</td><td>${pill(d.status === 'delivered' ? 'sent' : d.status === 'failed' ? 'failed' : 'deferred', d.status)}</td>
        <td>${d.attempts}</td><td class="small">${esc(d.response_code ?? '')} ${esc(d.error || '')}</td><td class="small muted">${esc(when(d.created_at))}</td></tr>`).join('')
        || '<tr><td colspan="5" class="empty">Nothing sent yet.</td></tr>'}</table></div>`);
  }));
};

/* ---------- suppressions ---------- */

PAGES.suppressions = async (el) => {
  const list = await get('/suppressions');
  el.innerHTML = header('Suppressions', 'Addresses selfmail will not send to. Hard bounces land here automatically.') + `
    <div class="card"><div class="row"><div><label>Block an address</label><input data-email type="email" placeholder="someone@example.com" /></div>
      <button class="fit" data-add>Add</button></div></div>
    <div class="card tight"><table><thead><tr><th>Address</th><th>Reason</th><th>Detail</th><th>Since</th><th></th></tr></thead><tbody>
    ${list.map((s) => `<tr><td>${esc(s.email)}</td><td>${pill(s.reason === 'bounced' ? 'bounced' : '', s.reason)}</td><td class="small muted">${esc(s.detail || '')}</td>
      <td class="small muted">${esc(when(s.created_at))}</td><td class="right"><button class="ghost sm" data-rm="${esc(s.email)}">Remove</button></td></tr>`).join('')
      || '<tr><td colspan="5" class="empty">Nobody is suppressed.</td></tr>'}</tbody></table></div>`;
  on(el, '[data-add]', 'click', (e, b) => act(b, async () => { await post('/suppressions', { email: val(el, '[data-email]') }); route(); }));
  on(el, '[data-rm]', 'click', (e, b) => act(b, async () => { await del('/suppressions/' + encodeURIComponent(b.dataset.rm)); route(); }));
};

/* ---------- API keys ---------- */

PAGES.keys = async (el) => {
  const list = await get('/keys');
  el.innerHTML = header('API keys', 'Give each app its own key, so one can be revoked without touching the others.') + `
    <div class="card"><div class="row"><div><label>New key</label><input data-name placeholder="billing-service" /></div><button class="fit" data-add>Create</button></div></div>
    <div class="card tight"><table><thead><tr><th>Name</th><th>Created</th><th>Last used</th><th class="right">Emails</th><th>Status</th><th></th></tr></thead><tbody>
    ${list.map((k) => `<tr><td><b>${esc(k.name)}</b></td><td class="small muted">${esc(when(k.created_at))}</td><td class="small muted">${esc(k.last_used_at ? ago(k.last_used_at) : 'never')}</td>
      <td class="right">${num(k.sends)}</td><td>${k.revoked ? pill('canceled', 'revoked') : pill('sent', 'active')}</td>
      <td class="right">${k.revoked ? '' : `<button class="danger sm" data-revoke="${k.id}">Revoke</button>`}</td></tr>`).join('')}</tbody></table></div>`;
  on(el, '[data-add]', 'click', (e, b) => act(b, async () => {
    const r = await post('/keys', { name: val(el, '[data-name]') });
    const m = showSecret('New API key', r.api_key, 'Copy it now. selfmail keeps only a hash, so it cannot be shown again.');
    $('[data-close]', m).addEventListener('click', route);
  }));
  on(el, '[data-revoke]', 'click', (e, b) => act(b, async () => {
    if (!confirm('Revoke this key? Anything using it stops working immediately.')) return;
    await post(`/keys/${b.dataset.revoke}/revoke`); route();
  }));
};

/* ---------- settings ---------- */

PAGES.settings = async (el) => {
  const s = (S.settings = await get('/settings'));
  el.innerHTML = header('Settings', 'Saved here, these override the environment variables — no restart needed.') + `
    <div class="card"><h3>Sending</h3>
      <div class="grid g2">
        <label class="choice"><input type="radio" name="mode" value="relay" ${s.delivery_mode !== 'direct' ? 'checked' : ''}/><b>Through a relay</b>
          <p class="small muted" style="margin:6px 0 0">Recommended. Works anywhere.</p></label>
        <label class="choice"><input type="radio" name="mode" value="direct" ${s.delivery_mode === 'direct' ? 'checked' : ''}/><b>Directly</b>
          <p class="small muted" style="margin:6px 0 0">To each recipient's MX. Needs port 25, a clean static IP and matching reverse DNS.</p></label></div>
      <div data-relay class="${s.delivery_mode === 'direct' ? 'hidden' : ''}" style="margin-top:6px">${relayFields(s)}</div>
      <label>Default sender</label><input name="default_from" value="${esc(s.default_from)}" />
      <div class="row"><div><label>Hostname</label><input name="hostname" value="${esc(s.hostname)}" /><p class="hint">HELO name, MX target, Message-ID domain.</p></div>
        <div><label>Max emails per minute (0 = no limit)</label><input name="rate" type="number" min="0" value="${esc(s.send_rate_per_minute)}" />
          <p class="hint">Worth setting in direct mode: a new IP that bursts thousands of emails looks like a spammer.</p></div></div>
    </div>
    <div class="card"><h3>Public links</h3>
      <label>Public URL</label><input name="public_url" value="${esc(s.public_url)}" placeholder="https://mail.example.com" />
      <p class="hint">Where the public listener (port 8111) is reachable from the internet. Used for unsubscribe links, open and click tracking.</p></div>
    <div class="row"><button class="fit" data-save>Save settings</button></div>
    <div class="card" style="margin-top:24px"><h3>This browser</h3>
      <div class="row"><button class="ghost fit" data-wizard>Run the setup wizard again</button><button class="ghost fit" data-signout>Sign out</button></div></div>`;
  bindRelayTest(el);
  on(el, '[name=mode]', 'change', () => $('[data-relay]', el).classList.toggle('hidden', $('[name=mode]:checked', el).value === 'direct'));
  on(el, '[data-save]', 'click', (e, b) => act(b, async () => {
    const direct = $('[name=mode]:checked', el).value === 'direct';
    const body = { delivery_mode: direct ? 'direct' : 'relay', default_from: val(el, '[name=default_from]'), hostname: val(el, '[name=hostname]'),
      public_url: val(el, '[name=public_url]'), send_rate_per_minute: Number(val(el, '[name=rate]') || 0) };
    if (!direct) Object.assign(body, readRelay(el));
    S.settings = await put('/settings', body);
    toast('Saved', 'ok'); refreshHealth(); route();
  }));
  on(el, '[data-wizard]', 'click', (e, b) => act(b, async () => { S.settings = await put('/settings', { setup_complete: false }); W.step = 0; W.domain = null; wizard(); }));
  on(el, '[data-signout]', 'click', signOut);
};

boot();
