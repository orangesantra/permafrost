// Copy the built wasm package into public/, where the browser fetches it.
//
// Kept as an explicit step rather than a bundler plugin: the glue and the
// .wasm must stay side by side, and a copy is easier to reason about than a
// loader rule that behaves differently in dev and in a production build.
import { cp, mkdir, readFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const pkg = join(here, '..', '..', 'pq-wasm', 'pkg');
const dest = join(here, '..', 'public', 'pq');

try {
  await readFile(join(pkg, 'pq_wasm_bg.wasm'));
} catch {
  console.error(
    'pq-wasm/pkg is missing. Build it first:\n  ./pq-wasm/run.sh\n' +
      'It is gitignored, so a fresh clone always needs this.',
  );
  process.exit(1);
}

await mkdir(dest, { recursive: true });
for (const file of ['pq_wasm.js', 'pq_wasm_bg.wasm', 'pq_wasm.d.ts']) {
  await cp(join(pkg, file), join(dest, file));
}
console.log(`copied pq-wasm -> public/pq/`);
