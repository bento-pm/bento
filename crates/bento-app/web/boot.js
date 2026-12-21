import init from './app.js';

// Rune fetches the math module from the URLs app.js lists, relative to the page: they are beside this file.
const assets = globalThis.__runeAssetUrls ?? {};
for (const name of Object.keys(assets)) {
    assets[name] = new URL(assets[name], import.meta.url).href;
}

const status = document.querySelector('#status');
try {
    await init();
    status.remove();
} catch (error) {
    status.textContent = `Bento could not start: ${error}`;
    console.error(error);
}
