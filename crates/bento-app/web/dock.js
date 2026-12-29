// The dock at the bottom of Bento (#297): the page of an extension on Bento's own address, in a frame under the canvas.
// Plain HTML, so that Bento's wasm holds none of it; loaded the first time one opens.
//
// The two pages speak with messages. From the frame: `{bento: "state", title, running}`, `{bento: "leave"}` to give the
// keyboard back, `{bento: "closed"}`. To the frame: `{bento: "enter"}`, and `{bento: "close"}`, which waits for "closed".
// The frame reads its language on `#dock`.
const TEXT = {
    en: {
        dock: 'Dock', height: 'Height of the dock', fold: 'Fold', unfold: 'Unfold', tab: 'Open in a tab', close: 'Close',
        keys: 'Ctrl+Shift+↓: to the dock. Ctrl+Shift+↑: back to Bento.',
        stops: 'This stops the programs that run there. The files stay.',
        saving: 'Writing the files…', blocked: 'The browser did not let Bento open a tab.',
    },
    fr: {
        dock: 'Panneau', height: 'Hauteur du panneau', fold: 'Replier', unfold: 'Déplier', tab: 'Ouvrir dans un onglet', close: 'Fermer',
        keys: 'Ctrl+Maj+↓ : aller au panneau. Ctrl+Maj+↑ : revenir à Bento.',
        stops: 'Les programmes qui y tournent vont s’arrêter. Les fichiers restent.',
        saving: 'Écriture des fichiers…', blocked: 'Le navigateur n’a pas laissé Bento ouvrir un onglet.',
    },
};
// Dark in both themes, as the terminals are.
const STYLE = `
body>canvas{height:calc(100% - var(--dock,0px))!important}
#dock{position:fixed;inset:auto 0 0;z-index:2;height:var(--dock);display:flex;flex-direction:column;background:#111212;color:#e2e3e5;font:13px/20px Inter,system-ui,sans-serif;color-scheme:dark}
#dock [role=separator]{flex:none;height:8px;cursor:ns-resize;touch-action:none;background:#2c2d2f}
#dock [role=separator]:is(:hover,:focus-visible){background:#5e69d1}
#dock header{flex:none;display:flex;align-items:center;gap:8px;height:36px;padding:0 12px;white-space:nowrap}
#dock b{font-weight:600;overflow:hidden;text-overflow:ellipsis}
#dock p{margin:0;flex:1;color:#949597;overflow:hidden;text-overflow:ellipsis}
#dock button{min-height:26px;padding:0 10px;font:inherit;color:inherit;background:#1d1e1f;border:1px solid #6e6f71;border-radius:6px;cursor:pointer}
#dock button:hover{background:#28292b}
#dock :focus-visible{outline:2px solid #a5adf5;outline-offset:2px}
#dock [role=separator]:focus-visible{outline-offset:-2px}
#dock div:last-child{flex:1;min-height:0;overflow:hidden}
#dock iframe{display:block;width:100%;border:0}
`;
const HEIGHT = 'bento:dock-height';
const HEAD = 44;
const LEAST = 120;

let open_one;

/** Shows `url`, an address of Bento's own, in place of what the dock had. */
export async function open(url, lang) {
    if (open_one?.url === url) return open_one.enter();
    if (open_one && !(await open_one.close())) return;
    open_one = dock(url, TEXT[lang] ? lang : 'en');
    open_one.enter();
}

function make(name, properties = {}, ...children) {
    const element = Object.assign(document.createElement(name), properties);
    element.append(...children);
    return element;
}

function dock(url, lang) {
    const t = TEXT[lang];
    const style = make('style', { textContent: STYLE });
    const bar = make('div', { role: 'separator', tabIndex: 0, ariaOrientation: 'horizontal', ariaLabel: t.height });
    const title = make('b');
    const said = make('p', { role: 'status', textContent: t.keys });
    const button = (textContent, onclick) => make('button', { type: 'button', textContent, onclick });
    const fold = button(t.fold, () => (folded ? unfold() : set({ fold: true })));
    const frame = make('iframe', { src: url, title: t.dock });
    const room = make('div', {}, frame);
    const buttons = [fold, button(t.tab, move), button(t.close, () => void close())];
    const root = make('section', { id: 'dock', lang, ariaLabel: t.dock }, bar, make('header', {}, title, said, ...buttons), room);

    let height = Number(localStorage.getItem(HEIGHT)) || Math.round(innerHeight * 0.45);
    let folded = false;
    let running = false;
    let closed;
    // What had the keyboard in Bento.
    let before;

    const most = () => Math.max(LEAST, innerHeight - HEAD - 200);
    function set({ to = height, fold: folds = folded } = {}) {
        height = Math.round(Math.min(most(), Math.max(LEAST, to)));
        folded = folds;
        // Folded, the frame keeps its size: a program would redraw itself for a terminal of one line.
        frame.style.height = `${height}px`;
        room.inert = folded;
        bar.hidden = folded;
        fold.textContent = folded ? t.unfold : t.fold;
        Object.assign(bar, { ariaValueNow: String(height), ariaValueMin: String(LEAST), ariaValueMax: String(most()) });
        document.documentElement.style.setProperty('--dock', `${HEAD - (folded ? 8 : 0) + (folded ? 0 : height)}px`);
    }
    function keep(to) {
        set({ to });
        localStorage.setItem(HEIGHT, String(height));
    }
    const unfold = () => set({ fold: false });

    const post = (message) => frame.contentWindow?.postMessage(message, location.origin);
    function enter() {
        unfold();
        frame.focus();
        post({ bento: 'enter' });
    }
    function leave() {
        (before?.isConnected ? before : document.querySelector('body>canvas'))?.focus();
    }

    /** Whether it closed. */
    async function close(sure = false) {
        if (closed) return false;
        if (running && !sure && !confirm(t.stops)) return false;
        if (running) {
            said.textContent = t.saving;
            // A frame that no longer answers has nothing left to write.
            await new Promise((done) => {
                closed = done;
                setTimeout(done, 35_000);
                post({ bento: 'close' });
            });
        }
        watching.abort();
        root.remove();
        style.remove();
        document.documentElement.style.removeProperty('--dock');
        open_one = undefined;
        leave();
        return true;
    }
    /** The tab waits for the disk of this one, then goes on with the session. */
    function move() {
        if (running && !confirm(t.stops)) return;
        if (window.open(url, '_blank')) void close(true);
        else said.textContent = t.blocked;
    }

    const watching = new AbortController();
    const { signal } = watching;
    addEventListener('message', ({ source, origin, data }) => {
        if (source !== frame.contentWindow || origin !== location.origin) return;
        if (data?.bento === 'leave') leave();
        if (data?.bento === 'closed') closed?.();
        if (data?.bento !== 'state') return;
        running = data.running === true;
        title.textContent = String(data.title ?? '');
        frame.title = title.textContent || t.dock;
    }, { signal });
    addEventListener('beforeunload', (event) => running && event.preventDefault(), { signal });
    addEventListener('resize', () => set(), { signal });
    document.addEventListener('focusout', ({ target }) => {
        if (!root.contains(target)) before = target;
    }, { signal });
    // Before Bento sees them.
    addEventListener('keydown', (event) => {
        if (!event.ctrlKey || !event.shiftKey || (event.key !== 'ArrowDown' && event.key !== 'ArrowUp')) return;
        if (event.key === 'ArrowUp' && !root.contains(event.target)) return;
        event.preventDefault();
        event.stopImmediatePropagation();
        if (event.key === 'ArrowDown') enter();
        else leave();
    }, { signal, capture: true });
    for (const type of ['keydown', 'keyup', 'keypress']) root.addEventListener(type, (event) => event.stopPropagation());

    bar.addEventListener('keydown', (event) => {
        const to = { ArrowUp: height + 24, ArrowDown: height - 24, Home: LEAST, End: most() }[event.key];
        if (to === undefined || event.ctrlKey) return;
        event.preventDefault();
        keep(to);
    });
    bar.addEventListener('pointerdown', (event) => {
        // Captured: the frame would take the pointer as soon as it is over it.
        bar.setPointerCapture(event.pointerId);
        const from = height + event.clientY;
        bar.onpointermove = (moved) => set({ to: from - moved.clientY });
        bar.onlostpointercapture = () => {
            bar.onpointermove = null;
            keep(height);
        };
    });

    document.head.append(style);
    set();
    document.body.append(root);
    return { url, enter, close };
}
