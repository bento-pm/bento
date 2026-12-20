import init from './app.js';

const status = document.querySelector('#status');
try {
    await init();
    status.remove();
} catch (error) {
    status.textContent = `Bento could not start: ${error}`;
    console.error(error);
}
