import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { join, relative, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const pin = '1d622aeef067af01274e9569ac3760c8c15c7e1d';
const fetch = process.argv[2] === '--checkout';
const checkout = fetch ? fileURLToPath(new URL('./upstream/', import.meta.url)) : process.argv[2];
if (fetch) {
  const git = (...args) => execFileSync('git', ['-C', checkout, ...args], { stdio: 'inherit' });
  if (!existsSync(checkout)) {
    execFileSync('git', ['init', '-q', checkout]);
    git('remote', 'add', 'origin', 'https://gitlab.com/gitlab-org/gitlab-foss.git');
    git('fetch', '--depth=1', '--filter=blob:none', 'origin', pin);
    git('sparse-checkout', 'set', 'app/assets/javascripts', 'app/assets/stylesheets',
      'app/assets/images', 'app/graphql/queries', 'app/views');
    git('checkout', '--detach', pin);
  } else if (execFileSync('git', ['-C', checkout, 'rev-parse', 'HEAD'], { encoding: 'utf8' }).trim() !== pin) {
    throw new Error(`Expected GitLab CE ${pin} in ${checkout}. Your checkout was left intact.`);
  }
}
if (!checkout) {
  console.error('Usage: node frontend/verify_sources.mjs <gitlab-checkout>');
  process.exit(1);
}

const vendor = fileURLToPath(new URL('./vendor/gitlab/', import.meta.url));
const files = readdirSync(vendor, { recursive: true, withFileTypes: true })
  .filter((entry) => entry.isFile())
  .map((entry) => relative(vendor, join(entry.parentPath, entry.name)))
  .sort();

for (const file of files) {
  const path = file.split(sep).join('/');
  const upstream = path === 'LICENSE' || path.startsWith('app/')
    ? path
    : `app/assets/javascripts/${path}`;
  const original = execFileSync('git', ['-C', checkout, 'cat-file', 'blob', `${pin}:${upstream}`], {
    maxBuffer: Infinity,
  });
  if (!readFileSync(join(vendor, file)).equals(original)) {
    console.error(`Imported file differs from GitLab ${pin}: ${path}`);
    process.exit(1);
  }
}
console.log(`Verified ${files.length} unmodified files against GitLab CE ${pin}`);
