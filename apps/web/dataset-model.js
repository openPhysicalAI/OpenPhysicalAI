// Every new version has an independent UUID. Preserve transport references for historical cards.
export function datasetRef(item) {
  if (/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(item.id || "")) return item.id;
  const version = Array.from(new TextEncoder().encode(item.version || "v1"), b => b.toString(16).padStart(2, "0")).join("");
  return `${item.id}@${version}`;
}
export function datasetMatches(item, reference) { return datasetRef(item) === reference; }
export function lifecycleLabel(item) {
  return ({draft:"Draft",registered:"Registered",published:"Published",archived:"Archived"})[item.lifecycle] || "Registered";
}
export function descriptionExcerpt(item, max = 140) {
  return String(item.description || "").replace(/[#*`]/g, "").replace(/\s+/g, " ").trim().slice(0, max);
}
const escape = text => String(text).replaceAll("&","&amp;").replaceAll("<","&lt;").replaceAll(">","&gt;").replaceAll('"',"&quot;").replaceAll("'","&#39;");
// Deliberately small, safe Markdown subset. Raw HTML and executable links are never rendered.
export function renderDatasetMarkdown(text) {
  const lines = String(text || "").split(/\r?\n/);
  let code = null, result = [];
  for (const line of lines) {
    if (line.startsWith("```")) {
      if (code) { result.push("<pre><code>" + escape(code.join("\n")) + "</code></pre>"); code=null; }
      else code=[];
    } else if (code) code.push(line);
    else {
      const heading = /^(#{1,6})\s+(.+)$/.exec(line);
      if (heading) { const level=Math.min(heading[1].length+1,6); result.push(`<h${level}>${escape(heading[2])}</h${level}>`); }
      else if (line.trim()) result.push("<p>" + escape(line).replace(/`([^`]+)`/g,"<code>$1</code>").replace(/\*\*([^*]+)\*\*/g,"<strong>$1</strong>") + "</p>");
    }
  }
  if (code) result.push("<pre><code>"+escape(code.join("\n"))+"</code></pre>");
  return '<div class="dataset-markdown">'+result.join("")+"</div>";
}
