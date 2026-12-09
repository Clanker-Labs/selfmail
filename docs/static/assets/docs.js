// Small extras for the docs and landing pages: copy buttons, code tabs,
// the mobile menu, search and the "on this page" highlight. No dependencies.
'use strict';

const $ = (s, el = document) => el.querySelector(s);
const $$ = (s, el = document) => [...el.querySelectorAll(s)];
const esc = (s) => s.replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

async function copyText(text, btn) {
  try { await navigator.clipboard.writeText(text); } catch {
    const ta = document.createElement('textarea'); ta.value = text; document.body.appendChild(ta); ta.select();
    document.execCommand('copy'); ta.remove();
  }
  const old = btn.textContent; btn.textContent = 'Copied'; btn.classList.add('done');
  setTimeout(() => { btn.textContent = old; btn.classList.remove('done'); }, 1400);
}

// Copy buttons on every code block, and on the install line.
$$('.sourceCode, pre:not(.sourceCode pre)').forEach((block) => {
  if (block.tagName === 'PRE' && block.closest('.sourceCode')) return;
  const host = block.tagName === 'PRE' ? Object.assign(document.createElement('div'), { className: 'sourceCode' }) : block;
  if (host !== block) { block.replaceWith(host); host.appendChild(block); }
  const btn = Object.assign(document.createElement('button'), { className: 'copy', type: 'button', textContent: 'Copy' });
  btn.onclick = () => copyText($('pre', host).innerText.replace(/\n$/, ''), btn);
  host.appendChild(btn);
});
$$('[data-copy]').forEach((btn) => { btn.onclick = () => copyText(btn.dataset.copy, btn); });

// Tabs: <div class="tabs"><button data-tab="x">…</div> … <div class="panel" data-panel="x">.
$$('.tabs').forEach((tabs) => {
  const group = tabs.parentElement;
  $$('button', tabs).forEach((b) => b.addEventListener('click', () => {
    $$('button', tabs).forEach((x) => x.classList.toggle('on', x === b));
    $$('.panel', group).forEach((p) => { p.hidden = p.dataset.panel !== b.dataset.tab; });
  }));
});

// Mobile menu.
const menu = $('.menu');
if (menu) {
  menu.onclick = () => {
    const open = document.body.classList.toggle('nav-open');
    menu.setAttribute('aria-expanded', String(open));
  };
  $$('.sidebar a').forEach((a) => a.addEventListener('click', () => document.body.classList.remove('nav-open')));
}

// Highlight the section being read in "On this page".
const tocLinks = $$('.toc a');
if (tocLinks.length && 'IntersectionObserver' in window) {
  const byId = new Map(tocLinks.map((a) => [decodeURIComponent(a.hash.slice(1)), a]));
  const seen = new Set();
  const io = new IntersectionObserver((entries) => {
    entries.forEach((e) => (e.isIntersecting ? seen.add(e.target.id) : seen.delete(e.target.id)));
    const first = $$('.content h2[id], .content h3[id]').find((h) => seen.has(h.id));
    if (first) tocLinks.forEach((a) => a.classList.toggle('on', a === byId.get(first.id)));
  }, { rootMargin: '-70px 0px -65% 0px' });
  $$('.content h2[id], .content h3[id]').forEach((h) => io.observe(h));
}

// Search over search.json, built with the site.
const box = $('.search input');
if (box) {
  const results = $('.search .results');
  let index = null; let sel = -1;
  const load = async () => { index ??= await fetch('search.json').then((r) => r.json()).catch(() => []); return index; };
  const mark = (text, terms) => {
    let out = esc(text);
    terms.forEach((t) => { out = out.replace(new RegExp(`(${t.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')})`, 'gi'), '<mark>$1</mark>'); });
    return out;
  };
  const snippet = (text, term) => {
    const i = text.toLowerCase().indexOf(term);
    if (i < 0) return text.slice(0, 110);
    const start = Math.max(0, i - 40);
    return (start ? '…' : '') + text.slice(start, start + 120);
  };
  const run = async () => {
    const q = box.value.trim().toLowerCase();
    if (!q) { results.hidden = true; return; }
    const terms = q.split(/\s+/).filter(Boolean);
    const hits = (await load()).map((s) => {
      const hay = `${s.p} ${s.h} ${s.x}`.toLowerCase();
      if (!terms.every((t) => hay.includes(t))) return null;
      let score = 0;
      terms.forEach((t) => { if (s.h.toLowerCase().includes(t)) score += 4; if (s.p.toLowerCase().includes(t)) score += 2; score += 1; });
      return { s, score };
    }).filter(Boolean).sort((a, b) => b.score - a.score).slice(0, 12);
    sel = -1;
    results.innerHTML = hits.length
      ? hits.map(({ s }) => `<a href="${s.u}"><b>${mark(s.h || s.p, terms)}</b><small>${s.h ? esc(s.p) + ' · ' : ''}${mark(snippet(s.x, terms[0]), terms)}</small></a>`).join('')
      : '<div class="none">Nothing found.</div>';
    results.hidden = false;
  };
  box.addEventListener('input', run);
  box.addEventListener('focus', () => { load(); if (box.value) run(); });
  box.addEventListener('keydown', (e) => {
    const links = $$('a', results);
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      sel = (sel + (e.key === 'ArrowDown' ? 1 : -1) + links.length) % links.length;
      links.forEach((a, i) => a.classList.toggle('sel', i === sel));
    } else if (e.key === 'Enter' && links.length) {
      location.href = (links[sel] || links[0]).href;
    } else if (e.key === 'Escape') {
      results.hidden = true; box.blur();
    }
  });
  document.addEventListener('click', (e) => { if (!e.target.closest('.search')) results.hidden = true; });
  document.addEventListener('keydown', (e) => {
    if (e.key === '/' && document.activeElement !== box && !/INPUT|TEXTAREA/.test(document.activeElement.tagName)) {
      e.preventDefault(); box.focus();
    }
  });
}
