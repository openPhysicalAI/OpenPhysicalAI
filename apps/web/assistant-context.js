// A visible name is never the identity used by the API.
export function datasetReference(dataset) {
  if (!dataset?.id || !dataset?.version) throw new Error("Please select an official data set version");
  return { kind: "dataset", id: dataset.id, version: dataset.version, name: dataset.name };
}

export function insertDatasetMention(text, cursor, dataset) {
  const marker = text.slice(0, cursor).lastIndexOf("#");
  if (marker < 0) return null;
  const reference = datasetReference(dataset);
  const token = `#${dataset.name}@${dataset.version} `;
  return { text: text.slice(0, marker) + token + text.slice(cursor), cursor: marker + token.length, reference };
}

export function addReference(references, next) {
  return [...references.filter(ref => ref.id !== next.id || ref.version !== next.version), next];
}
