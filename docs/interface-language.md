# Interface languages

English is the default. Choose English or Simplified Chinese from the language selector or from **Settings → Interface language**. The preference is stored per site and browser in `localStorage`, under `openphysicalai.ui.locale`. Language changes also reach other tabs on the same site. If browser storage is unavailable, switching works for the current page.

The language selector changes product labels, instructions, and controls. Dataset names, descriptions, files, paths, conversations, logs, and Pipeline JSON stay as provided. Language changes preserve form values, player state, focus, and open editors.

## Authoring

Write source and documentation in English. Put Simplified Chinese interface translations in the dedicated locale resources. Keep machine values such as ID, status code, and form value stable across languages.

Mark authored HTML with the `html` tagged template. Use `ui(message, ...parameters)` for interpolated interface text or `setText(element, message, ...parameters)` for existing text nodes. Use numbered parameters such as `{0}` so a translation can reorder them. Raw business data is rendered through the existing escape helpers.

Run `npm run test:i18n` and `npm test` after adding or changing interface text.
