// Shared page helpers. Every browser tool finds an element in the same way:
// by its number from the page list, by CSS selector, or by its visible text.
// Looks inside shadow roots and frames of the same site too.
const CONTROL = 'a[href],button,input:not([type=hidden]),select,textarea,summary,[onclick],[contenteditable=""],[contenteditable=true],' +
  ['button', 'link', 'checkbox', 'radio', 'switch', 'tab', 'menuitem', 'option', 'combobox', 'textbox', 'searchbox', 'slider'].map(r => `[role=${r}]`).join(',');
const roots = () => {
  const out = [];
  const add = root => {
    out.push(root);
    for (const e of root.querySelectorAll('*')) {
      if (e.shadowRoot) add(e.shadowRoot);
      if (e.tagName === 'IFRAME') { try { if (e.contentDocument) add(e.contentDocument); } catch { /* other site */ } }
    }
  };
  add(document);
  return out;
};
const clean = (s, n = 100) => (s || '').replace(/\s+/g, ' ').trim().slice(0, n);
const find = sel => {
  const num = /^\s*\[?(\d+)\]?\s*$/.exec(sel);
  if (num) {
    const el = window.__chordRefs?.get(+num[1])?.deref();
    return el?.isConnected ? el : null;
  }
  const all = roots();
  for (const r of all) { try { const el = r.querySelector(sel); if (el) return el; } catch { /* not CSS */ } }
  const want = sel.toLowerCase();
  for (const r of all) for (const e of r.querySelectorAll('a, button, [role="button"], input[type="submit"], [onclick]')) {
    if ((e.textContent.trim() || e.value || '').toLowerCase().includes(want)) return e;
  }
  return null;
};
const isSecret = el => {
  const about = ['type', 'autocomplete', 'name', 'id', 'aria-label', 'placeholder'].map(a => el.getAttribute(a) || '').join(' ');
  return /passw|passcode|passphrase|card.?(num|no\b)|credit.?card|security.?code|api.?key|cc-(number|csc|exp)|one-time-code|cvc|cvv|(^|[^a-z])(csc|otp|pass|pin|pwd|secret|token|ssn)([^a-z]|$)/i.test(about);
};
const nameOf = el => clean(el.getAttribute('aria-label') || (el.labels && [...el.labels].map(l => l.textContent).join(' ')) ||
  (/^(submit|button|reset)$/.test(el.type) && el.tagName === 'INPUT' ? el.value : '') ||
  (/^(INPUT|SELECT|TEXTAREA)$/.test(el.tagName) ? '' : el.textContent) || el.getAttribute('placeholder') || el.title ||
  el.querySelector?.('img[alt]')?.alt || el.getAttribute('name') || '');
const kindOf = el => el.getAttribute('role') || ({ A: 'link', SELECT: 'choice', TEXTAREA: 'text field', SUMMARY: 'button', BUTTON: 'button' })[el.tagName] ||
  (el.tagName === 'INPUT' ? ({ checkbox: 'checkbox', radio: 'radio', submit: 'button', button: 'button', reset: 'button', image: 'button', file: 'file upload', password: 'password field' })[el.type] || 'text field'
    : el.isContentEditable ? 'text field' : 'button');
const visible = el => {
  if (el.checkVisibility && !el.checkVisibility({ checkOpacity: false, checkVisibilityCSS: true })) return false;
  const r = el.getBoundingClientRect();
  return r.width > 0 && r.height > 0;
};
// Numbers go up and are never used again, so an old number cannot hit a new page.
const controls = (first, max = 150) => {
  const refs = window.__chordRefs ||= new Map(), known = window.__chordKnown ||= new WeakMap();
  window.__chordNext = Math.max(window.__chordNext || 1, first);
  const lines = []; let more = 0;
  for (const r of roots()) for (const el of r.querySelectorAll(CONTROL)) {
    if (!visible(el)) continue;
    if (lines.length >= max) { more++; continue; }
    let n = known.get(el);
    if (!n) { n = window.__chordNext++; known.set(el, n); refs.set(n, new WeakRef(el)); }
    let s = `[${n}] ${kindOf(el)} ${JSON.stringify(nameOf(el))}`;
    if (/^(checkbox|radio)$/.test(el.type) || el.getAttribute('aria-checked')) s += (el.checked ?? el.getAttribute('aria-checked') === 'true') ? ' (on)' : ' (off)';
    else if (el.tagName === 'SELECT') s += ` = ${JSON.stringify(clean(el.selectedOptions[0]?.text))}, choices: ` + [...el.options].slice(0, 20).map(o => JSON.stringify(clean(o.text, 40))).join(', ');
    else if (/^(INPUT|TEXTAREA)$/.test(el.tagName) && el.value && !/^(submit|button|reset|file)$/.test(el.type)) s += isSecret(el) ? ' = (filled, hidden)' : ` = ${JSON.stringify(clean(el.value))}`;
    if (el.disabled) s += ' (disabled)';
    lines.push(s);
  }
  if (more) lines.push(`and ${more} more controls; scroll does not matter, use a CSS selector for them`);
  return { controls: lines.join('\n'), next: window.__chordNext };
};
const sleep = ms => new Promise(r => setTimeout(r, ms));
// Bring it into view and check that a person could really click it.
const reach = async el => {
  let over = null;
  for (let i = 0; i < 5; i++) {
    if (!el.isConnected) return 'The page changed. Read it again.';
    el.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' });
    await sleep(50);
    const r = el.getBoundingClientRect();
    if (!r.width || !r.height) return null;
    const root = el.getRootNode();
    const hit = (root.elementFromPoint ? root : el.ownerDocument).elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
    if (!hit || el.contains(hit) || hit.contains(el) || [...(el.labels || [])].some(l => l.contains(hit))) return null;
    over = hit;
  }
  return `Something is over it: ${over.tagName.toLowerCase()} ${JSON.stringify(clean(over.textContent, 80))}. Close that first.`;
};
// Fill a field like a person does, so pages that listen for typing notice it.
const fill = async (el, text) => {
  if (el.disabled || el.readOnly) return 'This field cannot be changed.';
  const win = el.ownerDocument.defaultView;
  const tell = () => { for (const t of ['input', 'change']) el.dispatchEvent(new win.Event(t, { bubbles: true })); };
  el.focus();
  if (el.tagName === 'SELECT') {
    const o = [...el.options].find(o => o.text.trim() === text || o.value === text) || [...el.options].find(o => o.text.toLowerCase().includes(text.toLowerCase()));
    if (!o) return 'No such choice. Choices: ' + [...el.options].map(o => o.text.trim()).slice(0, 30).join(', ');
    el.value = o.value; tell(); return null;
  }
  if (el.tagName === 'INPUT' && /^(checkbox|radio)$/.test(el.type)) {
    const on = !/^(false|off|no|0)$/i.test(text);
    if (el.checked !== on) el.click();
    return null;
  }
  if (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA') {
    const proto = el.tagName === 'INPUT' ? win.HTMLInputElement : win.HTMLTextAreaElement;
    Object.getOwnPropertyDescriptor(proto.prototype, 'value').set.call(el, text);
    tell();
    await sleep(30);
    return el.value === text ? null : 'The field did not keep the text.';
  }
  if (el.isContentEditable) {
    const doc = el.ownerDocument, range = doc.createRange();
    range.selectNodeContents(el);
    win.getSelection().removeAllRanges(); win.getSelection().addRange(range);
    await sleep(200);
    doc.execCommand('insertText', false, text);
    await sleep(100);
    return clean(el.textContent, 1e6).includes(clean(text, 1e6)) ? null : 'The editor did not take the text.';
  }
  return 'This is not a field.';
};
