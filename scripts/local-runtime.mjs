import { isIP } from 'node:net';

export function portFromEnv(name, fallback) {
  const value = process.env[name] ?? String(fallback);
  const port = Number(value);
  if (!/^\d+$/.test(value) || port < 1 || port > 65535) {
    throw new Error(`${name} must be a TCP port between 1 and 65535`);
  }
  return port;
}

export function apiOrigin() {
  const configured = process.env.API_HOST || '127.0.0.1';
  const host = ['0.0.0.0', '::'].includes(configured) ? '127.0.0.1' : configured;
  const family = isIP(host);
  if (!family && !/^[a-zA-Z0-9.-]+$/.test(host)) throw new Error('API_HOST must be a hostname or IP address');
  return new URL(`http://${family === 6 ? `[${host}]` : host}:${portFromEnv('API_PORT', 8080)}`).origin;
}
