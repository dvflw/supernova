// Fails when a page downloads more JavaScript or CSS than its budget, so the
// dashboard stays fast. Run it after `npm run build`.
import { readFileSync } from 'node:fs';
import { gzipSync } from 'node:zlib';

// Gzipped kilobytes for everything a page loads on a first visit.
const BUDGET_KB = { script: 190, style: 16 };

const root = 'public/build';
const manifest = JSON.parse(readFileSync(`${root}/manifest.json`, 'utf8'));
const size = (file) => gzipSync(readFileSync(`${root}/${file}`)).length / 1024;

function collect(key, seen = new Set()) {
    if (seen.has(key)) return seen;
    seen.add(key);
    for (const next of manifest[key].imports ?? []) collect(next, seen);
    return seen;
}

const entry = Object.keys(manifest).find((key) => manifest[key].isEntry && key.endsWith('app.tsx'));
const pages = Object.keys(manifest).filter((key) => key.includes('/pages/'));
let failed = false;
const rows = pages.map((page) => {
    const chunks = new Set([...collect(entry), ...collect(page)]);
    let script = 0;
    const styles = new Set();
    for (const chunk of chunks) {
        script += size(manifest[chunk].file);
        for (const css of manifest[chunk].css ?? []) styles.add(css);
    }
    const style = [...styles].reduce((sum, file) => sum + size(file), 0);
    const over = script > BUDGET_KB.script || style > BUDGET_KB.style;
    failed ||= over;
    return { page: page.split('/pages/')[1], script, style, over };
});
rows.sort((a, b) => b.script - a.script);
for (const row of rows.slice(0, failed ? rows.length : 5)) {
    console.log(`${row.over ? 'OVER ' : '     '}${row.script.toFixed(1).padStart(6)} KB script ${row.style.toFixed(1).padStart(5)} KB style  ${row.page}`);
}
if (failed) {
    console.error(`\nA page is over its budget (${BUDGET_KB.script} KB of script, ${BUDGET_KB.style} KB of style, gzipped).`);
    process.exit(1);
}
