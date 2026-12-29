import init from './app.js';
import { createSplitLoader } from './chunk-loader.js';

// Rune fetches the math module from the URLs app.js lists, relative to the page: they are beside this file.
const assets = globalThis.__runeAssetUrls ?? {};
for (const name of Object.keys(assets)) {
    assets[name] = new URL(assets[name], import.meta.url).href;
}

// Opens an extension's page in the dock, for the client (src/actions.rs). False: not here, as on a narrow screen.
globalThis.bentoDock = (url, lang) => {
    const here = new URL(url).origin === location.origin && matchMedia('(min-width: 800px) and (min-height: 500px)').matches;
    if (here) import('./dock.js').then(({ open }) => open(url, lang)).catch(() => window.open(url, '_blank', 'noopener'));
    return here;
};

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
