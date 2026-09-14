import { readdir } from 'node:fs/promises';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { join, relative } from 'node:path';

const root = fileURLToPath(new URL('../', import.meta.url));
async function collect(directory) {
  const files = [];
  for (const entry of await readdir(directory, { withFileTypes: true })) {
    if (['node_modules', 'vendor'].includes(entry.name)) continue;
    const path = join(directory, entry.name);
    if (entry.isDirectory()) files.push(...await collect(path));
    else if (entry.isFile() && /\.(?:js|mjs|cjs)$/.test(entry.name)) files.push(path);
  }
  return files;
}

// Parse source only: live acceptance scripts are never executed by this check.
const files = (await Promise.all(
  ['apps/web', 'apps/desktop', 'packages', 'scripts', 'tests'].map(path => collect(join(root, path))),
)).flat().sort();
let failures = 0;
for (const path of files) {
  const result = spawnSync(process.execPath, ['--check', path], { stdio: 'inherit' });
  if (result.error || result.status !== 0) {
    console.error(`Syntax check failed: ${relative(root, path)}`);
    if (result.error) console.error(result.error.message);
    failures++;
  }
}
console.log(`JavaScript syntax: ${files.length} files checked, ${failures} failures.`);
process.exitCode = failures ? 1 : 0;
