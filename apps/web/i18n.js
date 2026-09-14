import { zhCN } from './locales/zh-CN.js';

const englishByLegacyLabel = Object.fromEntries(Object.entries(zhCN)
  .map(([english, chinese]) => [chinese, english]));

export const DEFAULT_LOCALE = 'en';
export const LOCALE_STORAGE_KEY = 'openphysicalai.ui.locale';
export const supportedLocales = ['en', 'zh-CN'];
export const normalizeLocale = value => supportedLocales.includes(value) ? value : DEFAULT_LOCALE;
export function readLocale(storage) {
  try { return normalizeLocale(storage?.getItem(LOCALE_STORAGE_KEY)); } catch { return DEFAULT_LOCALE; }
}
let locale = DEFAULT_LOCALE;
export const getLocale = () => locale;
export function translate(source, language = locale, values = []) {
  const english = Object.hasOwn(englishByLegacyLabel, source) ? englishByLegacyLabel[source] : source;
  const text = language === 'zh-CN' && Object.hasOwn(zhCN, english) ? zhCN[english] : english;
  return text.replace(/\{(\d+)\}/g, (match, index) => values[index] === undefined ? match : String(values[index]));
}
export const t = (source, ...values) => translate(source, locale, values);
const escape = value => String(value ?? '').replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;').replaceAll('"', '&quot;').replaceAll("'", '&#39;');
const encode = value => encodeURIComponent(JSON.stringify(value)).replaceAll('-', '%2D');
const decode = value => JSON.parse(decodeURIComponent(value));
const marker = 'opa-i18n:';

// Only authored UI strings are marked. Interpolated names, documents and code
// "Delete" must never be "Delete".
export function ui(source, ...values) {
  source = translate(source, 'en');
  if (!Object.hasOwn(zhCN, source)) return escape(source);
  return `<!--${marker}${encode([source, values])}-->${escape(t(source, ...values))}<!--/opa-i18n-->`;
}

const slotPattern = /\uE000(\d+)\uE001/g;
const unescape = value => String(value ?? '').replace(/&(amp|lt|gt|quot|#0?39);/g, (_, key) => ({amp:'&',lt:'<',gt:'>',quot:'"','#39':"'",'#039':"'"}[key]));
function textMarkup(text, values) {
  const trimmed = text.trim();
  const slots = [...trimmed.matchAll(slotPattern)];
  let parameter = 0;
  const key = trimmed.replace(slotPattern, () => `{${parameter++}}`);
  // A complete parameterized message can reorder text without translating data.
  if (Object.hasOwn(zhCN, key) && slots.every(match => !String(values[match[1]] ?? '').includes('<'))) {
    const translated = ui(key, ...slots.map(match => unescape(values[match[1]])));
    return text.replace(trimmed, translated);
  }
  return text.split(/(\uE000\d+\uE001)/).map(part => {
    if (/^\uE000/.test(part)) return part;
    const key = part.trim();
    return Object.hasOwn(zhCN, key) ? part.replace(key, ui(key)) : part;
  }).join('');
}

// Tagged HTML templates annotate literal copy, never values or machine attributes.
// Comment anchors preserve table/select semantics and existing CSS layouts.
export function html(strings, ...values) {
  const source = strings.map((part, index) => part + (index < values.length ? `\uE000${index}\uE001` : '')).join('');
  let protectedDepth = 0;
  const result = source.replace(/<!--[\s\S]*?-->|<[^>]*>|[^<]+/g, part => {
    if (part.startsWith('<!--')) return part;
    if (part.startsWith('<')) {
      if (/^<\/(?:script|style|textarea|pre|code)\b/i.test(part)) protectedDepth = Math.max(0, protectedDepth - 1);
      else if (/^<(?:script|style|textarea|pre|code)\b/i.test(part)) protectedDepth++;
      const attributes = [];
      part = part.replace(/\b(title|placeholder|aria-label)=(['"])(.*?)\2/g, (whole, name, quote, value) => {
        let parameter = 0;
        const key = value.replace(slotPattern, () => `{${parameter++}}`);
        const parameters = [...value.matchAll(slotPattern)].map(match => unescape(values[match[1]]));
        if (!Object.hasOwn(zhCN, key)) return whole;
        attributes.push(`data-i18n-${name}="${encode([key, parameters])}"`);
        return `${name}=${quote}${escape(t(key, ...parameters))}${quote}`;
      });
      return attributes.length ? part.replace(/\/?\s*>$/, end => ` ${attributes.join(' ')}${end}`) : part;
    }
    return protectedDepth ? part : textMarkup(part, values);
  });
  return result.replace(slotPattern, (_, index) => values[index] ?? '');
}
export const markup = source => html([source]);

export function setText(element, source, ...values) {
  if (!element) return;
  source = translate(source, 'en');
  if (Object.hasOwn(zhCN, source)) element.dataset.i18nText = encode([source, values]);
  else delete element.dataset.i18nText;
  element.textContent = t(source, ...values);
}

function applyTranslations(root) {
  const doc = root.ownerDocument || root;
  const walker = doc.createTreeWalker(root, 128); // SHOW_COMMENT
  let node;
  while ((node = walker.nextNode())) {
    if (!node.data.startsWith(marker)) continue;
    const [key, values] = decode(node.data.slice(marker.length));
    const next = node.nextSibling;
    if (next?.nodeType === 3 && next.nodeValue !== t(key, ...values)) next.nodeValue = t(key, ...values);
  }
  const selector = '[data-i18n-text],[data-i18n-title],[data-i18n-placeholder],[data-i18n-aria-label]';
  const elements = [...(root.matches?.(selector) ? [root] : []), ...root.querySelectorAll?.(selector) || []];
  for (const element of elements) {
    for (const name of ['text', 'title', 'placeholder', 'aria-label']) {
      const encoded = element.getAttribute(`data-i18n-${name}`);
      if (!encoded) continue;
      const [key, values] = decode(encoded);
      const value = t(key, ...values);
      if (name === 'text') { if (element.textContent !== value) element.textContent = value; }
      else if (element.getAttribute(name) !== value) element.setAttribute(name, value);
    }
  }
}

export function setLocale(language, { storage, persist = true } = {}) {
  if (!supportedLocales.includes(language)) throw new Error('Unsupported interface language');
  let saved = true;
  if (persist) {
    try { (storage ?? globalThis.localStorage)?.setItem(LOCALE_STORAGE_KEY, language); } catch { saved = false; }
  }
  locale = language;
  if (typeof document !== 'undefined') {
    document.documentElement.lang = locale;
    applyTranslations(document);
    document.title = t('OpenPhysicalAI · Embodied AI Platform');
    document.querySelectorAll('[data-locale-select]').forEach(select => { select.value = locale; });
    document.dispatchEvent(new CustomEvent('opa:localechange', { detail: { locale, saved } }));
  }
  return { locale, saved };
}

export function initializeI18n() {
  let storage;
  try { storage = window.localStorage; } catch { /* Private/locked browser: English still works. */ }
  locale = readLocale(storage);
  // index.html contains only authored UI at bootstrap; no API data is present yet.
  const walker = document.createTreeWalker(document.body, 4); // SHOW_TEXT
  const nodes = [];
  while (walker.nextNode()) nodes.push(walker.currentNode);
  for (const node of nodes) {
    if (node.parentElement.closest('script,style,textarea,pre,code')) continue;
    const key = node.nodeValue.trim();
    if (!Object.hasOwn(zhCN, key)) continue;
    node.before(document.createComment(marker + encode([key, []])));
    node.nodeValue = t(key);
    node.after(document.createComment('/opa-i18n'));
  }
  for (const element of document.querySelectorAll('[title],[placeholder],[aria-label]')) {
    for (const name of ['title', 'placeholder', 'aria-label']) {
      const key = element.getAttribute(name);
      if (Object.hasOwn(zhCN, key)) element.setAttribute(`data-i18n-${name}`, encode([key, []]));
    }
  }
  setLocale(locale, { persist: false });
  const observer = new MutationObserver(records => {
    for (const record of records) for (const node of record.addedNodes) {
      if (node.nodeType === 1) applyTranslations(node);
    }
  });
  observer.observe(document.body, { childList: true, subtree: true });
  window.addEventListener('storage', event => {
    if (event.key === LOCALE_STORAGE_KEY || event.key === null) setLocale(normalizeLocale(event.newValue), { persist: false });
  });
  return () => observer.disconnect();
}
