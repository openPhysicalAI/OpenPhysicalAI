import { spawn } from 'node:child_process';
import { access } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { join, resolve } from 'node:path';
import { apiOrigin, portFromEnv } from './local-runtime.mjs';

const root = fileURLToPath(new URL('../', import.meta.url));
try {
  process.loadEnvFile(join(root, '.env'));
} catch (error) {
  if (error.code !== 'ENOENT') throw error;
}
apiOrigin();
portFromEnv('WEB_PORT', 4173);

const release = process.argv.includes('--release');
const target = resolve(root, process.env.CARGO_TARGET_DIR || 'target');
const binary = join(target, release ? 'release' : 'debug', process.platform === 'win32' ? 'openphysicalai-api.exe' : 'openphysicalai-api');
const processes = new Set();
let stopping = false;

function stop(signal = 'SIGTERM') {
  if (stopping) return;
  stopping = true;
  for (const child of processes) child.kill(signal);
  const timeout = setTimeout(() => {
    for (const child of processes) child.kill('SIGKILL');
  }, 8000);
  timeout.unref();
}

function run(command, args = []) {
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, { cwd: root, stdio: 'inherit' });
    processes.add(child);
    child.once('error', error => {
      processes.delete(child);
      reject(error);
    });
    child.once('exit', code => {
      processes.delete(child);
      resolve(code);
    });
  });
}

for (const signal of ['SIGINT', 'SIGTERM']) process.on(signal, () => stop(signal));
try {
  if (!release) {
    const code = await run('cargo', ['build', '--locked', '-p', 'openphysicalai-api']);
    if (code !== 0 && !stopping) process.exitCode = code || 1;
  } else {
    await access(binary).catch(() => { throw new Error('Run npm run build before npm run start:release'); });
  }
  if (!stopping && !process.exitCode) {
    const services = [run(binary), run(process.execPath, ['apps/web/dev-server.mjs'])];
    const code = await Promise.race(services);
    if (!stopping) process.exitCode = code || 1;
    stop();
    await Promise.allSettled(services);
  }
} catch (error) {
  console.error(`OpenPhysicalAI: ${error.message}`);
  process.exitCode = 1;
  stop();
}
