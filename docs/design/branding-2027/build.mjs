// Assembles index.html, on its own: tokens, styles, scripts, logos, captures and the two local fonts inlined.
// Run: node build.mjs
import { readFileSync as read, writeFileSync } from 'node:fs';
const here = p => new URL(p, import.meta.url);
const b64 = p => read(here(p)).toString('base64');
const tokens = JSON.parse(read(here('tokens.json')));
const css = Object.entries(tokens).flatMap(([d, dir]) => ['light', 'dark'].map(th =>
  `.d[data-dir=${d}][data-theme=${th}]{${Object.entries(dir[th]).map(([k, v]) => `--${k}:${v}`).join(';')}}`)).join('\n');
const fonts = `@font-face{font-family:Inter;font-weight:100 900;font-display:swap;src:url(data:font/woff2;base64,${b64('../../../assets/fonts/InterVariable.woff2')}) format("woff2")}
@font-face{font-family:"IBM Plex Mono";font-weight:400;font-display:swap;src:url(data:font/woff2;base64,${b64('../../../assets/fonts/IBMPlexMono-Regular.woff2')}) format("woff2")}`;
const mime = { jpg: 'image/jpeg', png: 'image/png' };
const out = read(here('src/page.html'), 'utf8')
  .replace('{{TOKENS_CSS}}', () => css)
  .replace('{{MOCK_CSS}}', () => read(here('src/mock.css'), 'utf8'))
  .replace('{{MOCK_JS}}', () => read(here('src/mock.js'), 'utf8'))
  .replace('{{TOKENS_JSON}}', () => JSON.stringify(tokens))
  .replace(/\{\{LOGO:([\w-]+)\}\}/g, (_, n) => read(here(`logos/${n}.svg`), 'utf8').trim())
  .replace(/\{\{IMG:([\w.-]+)\}\}/g, (_, n) => `data:${mime[n.split('.').pop()]};base64,${b64(`audit/${n}`)}`)
  .replace('{{FONTS_CSS}}', () => fonts);
if (/\{\{[A-Z_]+/.test(out)) throw new Error('a marker was left in the page');
writeFileSync(here('index.html'), out);
console.log(`index.html: ${(out.length / 1024).toFixed(0)} KB`);
