// Contrast check of tokens.json (WCAG 2.x). Run: node check.mjs  — exits 1 on any failure.
import { readFileSync } from 'node:fs';
const T = JSON.parse(readFileSync(new URL('./tokens.json', import.meta.url)));
const lum = h => { const c = [1, 3, 5].map(i => parseInt(h.slice(i, i + 2), 16) / 255).map(x => x <= .04045 ? x / 12.92 : ((x + .055) / 1.055) ** 2.4); return .2126 * c[0] + .7152 * c[1] + .0722 * c[2]; };
const cr = (a, b) => { const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p); return (x + .05) / (y + .05); };
let bad = 0; const rows = [];
for (const [d, dir] of Object.entries(T)) for (const th of ['light', 'dark']) {
  const t = dir[th], surfaces = ['chrome', 'base', 'sub', 'card', 'raised', 'hover', 'accentTint'];
  const pairs = [];
  for (const s of surfaces) for (const x of ['title', 'text', 'text2', 'text3']) pairs.push([x, s, 4.5]);
  for (const s of ['base', 'sub', 'card', 'raised']) for (const x of ['accentInk', 'dangerInk', 'success', 'warning', 'info']) pairs.push([x, s, 4.5]);
  pairs.push(['accentText', 'accent', 4.5], ['primaryText', 'primary', 4.5], ['#ffffff', 'danger', 4.5]);
  for (const s of ['chrome', 'base', 'card', 'raised']) pairs.push(['field', s, 3], ['accent', s, 3]);
  let min = 99, minName = '';
  for (const [x, s, need] of pairs) { const r = cr(t[x] ?? x, t[s]); if (need === 4.5 && r < min) { min = r; minName = `${x}/${s}`; } if (r < need) { bad++; console.log(`FAIL ${d} ${th} ${x} on ${s}: ${r.toFixed(2)} < ${need}`); } }
  rows.push(`| ${dir.name} | ${th} | ${cr(t.text, t.base).toFixed(1)} | ${cr(t.text2, t.base).toFixed(1)} | ${cr(t.text3, t.sub).toFixed(1)} | ${cr(t.primaryText, t.primary).toFixed(1)} | ${cr(t.field, t.base).toFixed(1)} | ${min.toFixed(2)} (${minName}) |`);
}
console.log('| Direction | Thème | texte/base | secondaire/base | tertiaire/sub | bouton | champ/base (≥3) | plus faible texte |\n|---|---|---|---|---|---|---|---|\n' + rows.join('\n'));
console.log(bad ? `${bad} échec(s)` : 'Tous les contrastes passent.'); process.exit(bad ? 1 : 0);
