import { html, markup, ui as msg, t, setText } from './i18n.js';
const labels = { unverified: "Registered only. Not certified.", empty: "Enter path is empty", access_denied: "Access denied",
  unavailable: "Check not completed", sample_unverified: "Listed . Read to verify", sample_readable: "Example readable on the head" };

export function evidenceLabel(evidence) {
  if (!evidence || evidence.status === "unverified") return labels.unverified;
  if (evidence.sourceFresh !== true) return "Check the evidence out. Please recheck.";
  return labels[evidence.status] || "Unverified";
}

export function renderStorageEvidence(evidence, escapeHtml) {
  const e = evidence || {};
  const canPreview = e.sourceFresh === true && e.sampleRead?.verified === true &&
    e.sampleRead?.formatHint === "iso_bmff_header" && /\.mp4$/i.test(e.sampleRead?.objectKey || "");
  return html`<section class="reader-plan"><b>Real storage check. ${escapeHtml(evidenceLabel(e))}</b>
    <small>Source: System reality . Location: Platform server . Validity: 15 minutes . does not represent that the model is already operational</small>
    <p>${escapeHtml(e.message || "The registration path does not mean that the data has been read. Check the storage first.")}</p>
    ${e.checkedAt ? html`<small>Check time: ${escapeHtml(e.checkedAt)}. Range: Up to ${Number(e.listingLimit || 32)} objects/ Pre-32 bytes of an object</small>` : ""}
    <span>Output written and read back: ${e.outputFresh !== true ? msg("Not validated or expired") : e.outputWrite?.verified ? msg("Pass (service-end)") : msg("Not passed")}</span>
    ${e.outputWrite?.probeObjectRemoved === false ? html`<p>Temporary check to clear unrecognized: ${escapeHtml(e.outputWrite.probeObjectUri || "Please contact the administrator.")}</p>` : ""}
    ${(e.objects || []).length ? html`<details><summary>List of restricted files (${e.objects.length} Division ${e.isTruncated ? msg("Not a full list.") : ""})</summary><ul>${e.objects.map(o => html`<li><code>${escapeHtml(o.key)}</code> · ${Number(o.sizeBytes || 0).toLocaleString()} bytes</li>`).join("")}</ul></details>` : ""}
    <div class="run-actions"><button type="button" data-action="dataset-storage-check">Check input & output storage</button><button type="button" data-action="dataset-locate">Check parent directory</button>
    ${canPreview ? html`<button type="button" data-action="dataset-sample-preview">Play source sample</button>` : ""}</div>
    <small>Storage checks create, read back and clean up a small independent object by default output path; no changes to source data.</small>
    <div id="dataset-location-result" aria-live="polite"></div><div id="dataset-real-preview"></div>
  </section>`;
}
