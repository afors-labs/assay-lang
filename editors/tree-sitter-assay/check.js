// Every spec in the repository must parse without an error node, and every reject case must
// fail, as for the Rust parser. Run after `tree-sitter generate` (`npm test` does both).
const { execFileSync } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');

const root = path.resolve(__dirname, '../..');
const specs = (dir) =>
  fs.readdirSync(dir, { withFileTypes: true }).flatMap((e) => {
    const p = path.join(dir, e.name);
    if (e.isDirectory()) return ['target', 'node_modules'].includes(e.name) ? [] : specs(p);
    return p.endsWith('.assay') ? [p] : [];
  });

// `tree-sitter parse --quiet` prints a line for each file with an error and exits non-zero.
const parses = (file) => {
  try {
    execFileSync('npx', ['tree-sitter', 'parse', '--quiet', file], { cwd: __dirname, stdio: 'pipe' });
    return true;
  } catch {
    return false;
  }
};

let bad = 0;
for (const f of specs(path.join(root, 'examples'))) {
  if (!parses(f)) {
    console.log(`does not parse: ${path.relative(root, f)}`);
    bad++;
  }
}
const rejects = specs(path.join(root, 'tests/corpus/reject'));
for (const f of rejects) {
  if (parses(f)) {
    console.log(`should not parse: ${path.relative(root, f)}`);
    bad++;
  }
}
console.log(bad ? `${bad} wrong` : `examples parse, ${rejects.length} reject cases fail`);
process.exit(bad ? 1 : 0);
