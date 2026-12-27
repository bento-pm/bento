import init from './app.js';
import { createSplitLoader } from './chunk-loader.js';

// Rune fetches the math module from the URLs app.js lists, relative to the page: they are beside this file.
const assets = globalThis.__runeAssetUrls ?? {};
for (const name of Object.keys(assets)) {
    assets[name] = new URL(assets[name], import.meta.url).href;
}

const status = document.querySelector('#status');
try {
    if (createSplitLoader) {
        const chunks = createSplitLoader();
        const mainModule = await chunks.compileMain(new URL('./app_bg.wasm', import.meta.url).href);
        chunks.bindMain(await init({ module_or_path: mainModule }), { mainModule });
    } else {
        await init();
    }
    document.querySelector('#splash').remove();
} catch (error) {
    status.textContent = `Bento could not start: ${error}`;
    console.error(error);
}
