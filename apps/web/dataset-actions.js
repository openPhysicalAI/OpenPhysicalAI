import { datasetRef } from "./dataset-model.js";
import { html, markup, ui as msg, t, setText } from './i18n.js';
const escapeHtml = (value = "") => String(value).replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;").replaceAll('"', "&quot;").replaceAll("'", "&#039;");

export function renderDatasetName(item) {
  return html`<button type="button" class="dataset-name" data-action="item-detail" data-center="data" data-item-id="${escapeHtml(datasetRef(item))}" aria-label="View details for ${escapeHtml(item.name)} ${escapeHtml(item.version)}" title="View dataset details">${escapeHtml(item.name)}</button>`;
}

export function renderDatasetActions(item) {
  return html`<div class="dataset-actions"><button type="button" class="dataset-action" data-action="preview-dataset" data-dataset-id="${escapeHtml(datasetRef(item))}">Preview</button><button type="button" class="dataset-action" data-action="process-dataset" data-dataset-id="${escapeHtml(datasetRef(item))}">Process</button><button type="button" class="dataset-more" data-dataset-menu data-item-id="${escapeHtml(datasetRef(item))}" data-item-name="${escapeHtml(item.name)}" data-item-version="${escapeHtml(item.version)}" aria-label="More actions for ${escapeHtml(item.name)} ${escapeHtml(item.version)}" title="More actions" aria-haspopup="menu" aria-expanded="false" aria-controls="dataset-row-menu"><svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true"><circle cx="5" cy="12" r="1.8"/><circle cx="12" cy="12" r="1.8"/><circle cx="19" cy="12" r="1.8"/></svg></button></div>`;
}

export function menuPosition(anchor, menu, viewport) {
  const margin = 8;
  const left = Math.max(margin, Math.min(anchor.right - menu.width, viewport.width - menu.width - margin));
  const below = anchor.bottom + 6;
  const top = below + menu.height <= viewport.height - margin ? below : Math.max(margin, anchor.top - menu.height - 6);
  return { left, top };
}

// One body-level menu stays outside horizontally scrolling/sticky table cells.
export function mountDatasetMenu() {
  const menu = document.createElement("div");
  menu.id = "dataset-row-menu"; menu.className = "dataset-menu";
  menu.setAttribute("role", "menu"); menu.hidden = true;
  document.body.append(menu);
  let trigger = null;
  function close({ restoreFocus = false } = {}) {
    const previous = trigger;
    menu.hidden = true; trigger = null;
    previous?.setAttribute("aria-expanded", "false");
    if (restoreFocus && previous?.isConnected) previous.focus({ preventScroll: true });
  }
  function open(button, last = false) {
    close(); trigger = button;
    const { itemId, itemName, itemVersion } = button.dataset;
    const attrs = `data-center="data" data-item-id="${escapeHtml(itemId)}" data-item-name="${escapeHtml(itemName)}"`;
    const icon = path => html`<svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${path}</svg>`;
    menu.setAttribute("aria-label", `More actions for ${itemName} ${itemVersion}`);
    menu.innerHTML = html`<div class="dataset-menu-caption" role="presentation"><b>${escapeHtml(itemName)}</b><small>${escapeHtml(itemVersion)}</small></div><button type="button" role="menuitem" tabindex="-1" data-action="item-edit" ${attrs}>${icon(markup('<path d="M14 5l5 5M4 20l5-1L20 8a2.8 2.8 0 0 0-4-4L5 15z"/>'))} Edit Information</button><button type="button" role="menuitem" tabindex="-1" data-action="dataset-tags-edit" ${attrs}>${icon(markup('<path d="M3 3h7l11 11-7 7L3 10z"/><circle cx="7" cy="7" r="1"/>'))} Edit Tabs</button><div class="dataset-menu-divider" role="separator"></div><button type="button" role="menuitem" tabindex="-1" class="dataset-menu-danger" data-action="item-delete" ${attrs}>${icon(markup('<path d="M3 6h18M9 6V3h6v3M5 6l1 15h12l1-15M10 10v7M14 10v7"/>'))} Delete Data Set</button>`;
    menu.hidden = false;
    const position = menuPosition(button.getBoundingClientRect(), menu.getBoundingClientRect(), { width: window.innerWidth, height: window.innerHeight });
    menu.style.left = `${position.left}px`; menu.style.top = `${position.top}px`;
    button.setAttribute("aria-expanded", "true");
    const entries = menu.querySelectorAll('[role="menuitem"]');
    entries[last ? entries.length - 1 : 0].focus({ preventScroll: true });
  }
  document.addEventListener("click", event => {
    const button = event.target.closest("[data-dataset-menu]");
    if (button) { if (trigger === button) close({ restoreFocus: true }); else open(button); return; }
    if (menu.contains(event.target)) {
      // Keep the action button in the DOM so the platform's delegated handler can open its dialog.
      if (event.target.closest('[role="menuitem"]')) close({ restoreFocus: true });
    } else close();
  });
  document.addEventListener("keydown", event => {
    const button = event.target.closest("[data-dataset-menu]");
    if (button && ["ArrowDown", "ArrowUp"].includes(event.key)) {
      event.preventDefault(); open(button, event.key === "ArrowUp"); return;
    }
    if (!trigger) return;
    if (event.key === "Escape") { event.preventDefault(); event.stopPropagation(); close({ restoreFocus: true }); return; }
    if (event.key === "Tab") { close({ restoreFocus: true }); return; }
    if (!menu.contains(event.target) || !["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
    event.preventDefault();
    const entries = [...menu.querySelectorAll('[role="menuitem"]')];
    const current = entries.indexOf(document.activeElement);
    const next = event.key === "Home" ? 0 : event.key === "End" ? entries.length - 1 : (current + (event.key === "ArrowUp" ? -1 : 1) + entries.length) % entries.length;
    entries[next].focus({ preventScroll: true });
  });
  document.addEventListener("focusin", event => {
    if (trigger && event.target !== trigger && !menu.contains(event.target)) close();
  });
  document.addEventListener("scroll", event => { if (trigger && !menu.contains(event.target)) close({ restoreFocus: true }); }, true);
  window.addEventListener("resize", () => close({ restoreFocus: true }));
  return { close, isOpen: () => !menu.hidden };
}
