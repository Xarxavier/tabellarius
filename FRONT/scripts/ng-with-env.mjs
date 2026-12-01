// Runs the Angular CLI with build-time values taken from environment variables, passed as
// compile-time constants (`--define`). Usage: node scripts/ng-with-env.mjs build web
//
//   PUBLIC_REPOSITORY_URL  Source code link (https). Defaults to a placeholder in the app.

import { spawnSync } from 'node:child_process';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const ngBin = require.resolve('@angular/cli/bin/ng.js');

function httpsUrl(name) {
  const value = process.env[name]?.trim();
  if (!value) return '';
  let url;
  try {
    url = new URL(value);
  } catch {
    throw new Error(`${name} is not a valid URL`);
  }
  if (url.protocol !== 'https:') throw new Error(`${name} must be an https URL`);
  return url.toString().replace(/\/$/, '');
}

const defines = {
  TAB_REPOSITORY_URL: httpsUrl('PUBLIC_REPOSITORY_URL'),
};

const args = [ngBin, ...process.argv.slice(2)];
for (const [name, value] of Object.entries(defines)) {
  args.push('--define', `${name}=${JSON.stringify(value)}`);
}

const result = spawnSync(process.execPath, args, { stdio: 'inherit' });
process.exit(result.status ?? 1);
