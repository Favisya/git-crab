import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));

function packageDirectory(id) {
  id = id.replace(/^\0/, '');
  const end = id.lastIndexOf('/node_modules/');
  if (end < 0) return;
  const start = end + '/node_modules/'.length;
  const components = id.slice(start).split('/');
  return id.slice(0, start) + components.slice(0, components[0].startsWith('@') ? 2 : 1).join('/');
}

export function dependencyNotices() {
  return {
    name: 'dependency-notices',
    generateBundle(_, bundle) {
      const modules = Object.values(bundle).flatMap((entry) =>
        entry.type === 'chunk' ? Object.keys(entry.modules) : entry.originalFileNames,
      );
      const roots = new Set(modules.map(packageDirectory).filter(Boolean));
      // CSS and sprite notices apply even when the assets are emitted outside a JS chunk.
      for (const dependency of ['@gitlab/ui', '@gitlab/svgs']) {
        roots.add(join(here, 'node_modules', dependency));
      }
      const notices = [...roots].sort().map((root) => {
        const { name, version, license } = JSON.parse(readFileSync(join(root, 'package.json')));
        const texts = readdirSync(root).filter((file) => /^(licen[cs]e|copying|notice)([.-]|$)/i.test(file))
          .filter((file) => statSync(join(root, file)).isFile())
          .map((file) => readFileSync(join(root, file), 'utf8').replace(/\r\n/g, '\n').replace(/[ \t]+$/gm, '').trim());
        const notice = join(here, 'notices', `${name}.txt`);
        if (existsSync(notice)) texts.push(readFileSync(notice, 'utf8').trim());
        return [`${name} ${version} (${license ?? 'see notice'})`, ...texts].join('\n\n');
      });
      this.emitFile({
        type: 'asset',
        fileName: 'THIRD_PARTY.txt',
        source: `${notices.join('\n\n----------------------------------------\n\n')}\n`,
      });
    },
  };
}
