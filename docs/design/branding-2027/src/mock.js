// The mock screens, drawn from one set of data. Fictional workspace, the same as the demo's.
const I = (n, c = '') => `<svg class="i ${c}" aria-hidden="true"><use href="#i-${n}"/></svg>`;
const ST = { backlog: 'Backlog', todo: 'Todo', prog: 'In Progress', rev: 'In Review', done: 'Done' };
const st = k => `<svg class="st ${k}" aria-hidden="true"><use href="#s-${k}"/></svg>`;
const pri = n => n === 4 ? `<svg class="prio urgent" aria-hidden="true"><use href="#p-urgent"/></svg>`
  : `<svg class="prio" viewBox="0 0 16 16" aria-hidden="true" fill="currentColor"><rect x="2.5" y="9" width="2.6" height="4.5" rx=".6" class="${n < 1 ? 'off' : ''}"/><rect x="6.7" y="6" width="2.6" height="7.5" rx=".6" class="${n < 2 ? 'off' : ''}"/><rect x="10.9" y="3" width="2.6" height="10.500" rx=".6" class="${n < 3 ? 'off' : ''}"/></svg>`;
const PEOPLE = { MS: '#7a5bd0', NH: '#4b63c9', LM: '#b8433f', F: '#1f7f86', D: '#2f6fc2' };
const av = p => !p ? '<span style="width:20px;flex:none"></span>' : p[0] === '@' ? `<span class="av bot" title="${p.slice(1)}">${I('bot')}</span>` : `<span class="av" style="background:${PEOPLE[p]}">${p}</span>`;
const LABELS = { Bug: '#d8504d', Feature: '#4f86e8', Design: '#2aa3a3', Performance: '#d49a2a' };
const tag = l => l ? `<span class="tag"><span class="dot" style="background:${LABELS[l]}"></span>${l}</span>` : '';
const GROUPS = [
  ['prog', [[2, 'APP-2', 'Courier position on the order page', 'Feature', 'NH', '2d'], [2, 'APP-3', 'Order page loads the map only when it is seen', 'Performance', 'LM', '3d']]],
  ['rev', [[4, 'APP-1', 'Apple Pay sheet closes when the address changes', 'Bug', '@Fixer', '1h', 'Running the checkout tests'], [3, 'APP-4', 'Split the bill between several cards', 'Feature', 'LM', '1d'], [1, 'APP-5', 'Weekly dependency updates', '', '@Deps', '1d']]],
  ['todo', [[3, 'APP-6', 'Save a basket for later', 'Feature', 'MS', '2d'], [2, 'APP-8', 'Delivery time is wrong across time zones', 'Bug', 'F', '2d'], [2, 'APP-7', 'Empty state of the favorites', 'Design', 'NH', '4d'], [1, 'APP-9', 'Tip the courier after the delivery', 'Feature', '', '4d']]],
  ['backlog', [[2, 'APP-11', 'Notify when the courier is two minutes away', 'Feature', '', '5d'], [1, 'APP-10', 'Dark theme for the receipts', 'Design', 'NH', '6d'], [0, 'APP-12', 'Allergens on each dish', 'Feature', '', '1w']]],
  ['done', [[3, 'APP-14', 'Remember the last address', 'Feature', 'MS', '1w'], [2, 'APP-15', 'Search dishes by ingredient', 'Feature', 'LM', '1w'], [2, 'APP-13', 'Promo codes ignore the case', 'Bug', 'F', '2w']]],
];
const logo = (dir, size = '') => document.getElementById(`logo-${dir}${size}`).innerHTML;

const sidebar = (dir, on) => {
  const it = (k, icon, name, extra = '', cls = '') => `<div class="sbi ${cls} ${on === k ? 'on' : ''}">${icon}<span class="grow trunc">${name}</span>${extra}</div>`;
  return `<aside class="sb">
    <div class="sb-head"><span class="logo">${logo(dir, '-16')}</span><span class="grow">Umami</span>${I('search')}${I('edit')}</div>
    ${it('need', I('alert'), 'Needs you', '<span class="n need">1</span>')}
    ${it('inbox', I('inbox'), 'Inbox', '<span class="n">3</span>')}
    ${it('mine', I('target'), 'My issues')}
    ${it('agents', I('bot'), 'Agents', '<span class="n"><span class="live"></span>2</span>')}
    <div class="sbs">Workspace</div>
    ${it('projects', I('box'), 'Projects')}${it('init', I('flag'), 'Initiatives')}${it('docs', I('doc'), 'Docs')}
    <div class="sbs">Your teams</div>
    ${it('app', '<span class="tm" style="background:#4b63c9">A</span>', 'App')}
    ${it('cycles', I('cycle'), 'Cycles', '', 'sub')}${it('board', I('board'), 'Board', '', 'sub')}
    ${it('web', '<span class="tm" style="background:#1f7f86">W</span>', 'Web')}
    <div class="sb-foot"><span class="av" style="background:${PEOPLE.MS}">MS</span><span class="grow trunc">Mika Sato</span>${I('sliders')}</div>
  </aside>`;
};
const header = (title, tabs = ['All issues', 'Active', 'Backlog']) => `<header class="hd"><h1>${title}</h1>${I('star', 'meta')}
  <div class="tabs">${tabs.map((t, i) => `<span class="tab ${i ? '' : 'on'}">${t}</span>`).join('')}</div><span class="grow"></span>
  <span class="btn ghost ico">${I('chart')}</span><span class="btn ghost ico">${I('sliders')}</span></header>
  <div class="tb"><span class="btn ghost">${I('filter')}Filter</span><span class="meta">15 issues</span><span class="grow"></span><span class="btn ghost">${I('sliders')}Display</span></div>`;
const row = ([p, id, title, label, who, date, doing], phone) => `<div class="row">${pri(p)}${phone ? '' : `<span class="id">${id}</span>`}${st(row.k)}
  <span class="ttl trunc ${doing && !phone ? '' : 'grow'}">${title}</span>${doing && !phone ? `<span class="agent grow trunc"><span class="live"></span>${doing}</span>` : ''}
  ${phone ? '' : tag(label)}${av(who)}${phone ? '' : `<span class="meta date">${date}</span>`}</div>`;
const groups = (phone, max = 9) => `<div class="groups">${GROUPS.slice(0, max).map(([k, rows]) => (row.k = k, `<section class="grp">
  <div class="grp-h">${st(k)}<span>${ST[k]}</span><span class="c">${rows.length}</span>${I('plus', 'add')}</div><div class="grp-b">${rows.map(r => row(r, phone)).join('')}</div></section>`)).join('')}</div>`;

const SCREENS = {
  list: dir => `<div class="app">${sidebar(dir, 'app')}<div class="main">${header('App')}${groups()}</div></div>`,
  board: dir => `<div class="app">${sidebar(dir, 'board')}<div class="main">${header('Board')}<div class="cols">${['backlog', 'todo', 'prog', 'rev', 'done'].map(k => {
    const rows = GROUPS.find(g => g[0] === k)[1];
    return `<section class="col"><div class="grp-h">${st(k)}<span>${ST[k]}</span><span class="c">${rows.length}</span>${I('plus', 'add')}</div>${rows.map(([p, id, t, l, who, , doing]) =>
      `<div class="card"><div class="hs"><span class="mono meta grow">${id}</span>${av(who)}</div><div class="ttl">${t}</div>${doing ? `<div class="state work"><span class="live"></span>${doing}</div>` : ''}<div class="hs">${pri(p)}${tag(l)}</div></div>`).join('')}</section>`;
  }).join('')}</div></div></div>`,
  issue: dir => `<div class="app">${sidebar(dir, 'app')}<div class="main">
    <header class="hd"><span class="crumb"><span class="tm" style="background:#4b63c9">A</span>App ${I('chev-r', 'meta')}<span class="mono">APP-1</span></span>${I('star', 'meta')}<span class="grow"></span><span class="meta">3 / 15</span><span class="btn ghost ico">${I('link')}</span><span class="btn ghost ico">${I('more')}</span></header>
    <div class="issue"><article class="doc">
      <h2>Apple Pay sheet closes when the address changes</h2>
      <p>On iOS, changing the delivery address while the Apple Pay sheet is open closes it, and the order is lost. The sheet should stay open and show the new total.</p>
      <h3>Done when <span class="c">1 / 2</span></h3>
      <div class="chk on"><span class="bx">${I('check')}</span>The sheet stays open when the address changes</div>
      <div class="chk"><span class="bx"></span>It shows the new total</div>
      <h3>Agent run</h3>
      <div class="run"><div class="run-h">${av('@Fixer')}<span>Fixer</span><span class="state work"><span class="live"></span>Working</span><span class="grow"></span><span class="meta">4 min · $0.62</span><span class="btn">Stop</span></div>
        <div class="run-b"><div class="step past"><span class="t">10:51</span>${I('check')}Reproduced it on iOS 18</div><div class="step past"><span class="t">10:53</span>${I('check')}Kept the session when the address changes</div>
        <div class="step now"><span class="t">10:55</span>${I('clock')}Running the checkout tests<span class="cur"></span></div></div></div>
      <h3>Code</h3>
      <div class="hs" style="height:32px">${I('branch', 'meta')}<span class="grow trunc">Keep the Apple Pay sheet open when the address changes</span><span class="state ready">${I('check')}CI passed</span><span class="btn">Review</span></div>
    </article><aside class="props">
      ${[['Status', st('rev') + 'In Review'], ['Priority', pri(4) + 'Urgent'], ['Assignee', av('@Fixer') + 'Fixer'], ['Labels', tag('Bug')], ['Project', I('box') + 'Checkout'], ['Cycle', I('cycle') + 'Cycle 12'], ['Due date', 'Set a date', 1], ['Estimate', 'None', 1]]
      .map(([k, v, none]) => `<div class="prop"><span class="k">${k}</span><span class="v ${none ? 'none' : ''}">${v}</span></div>`).join('')}
      <div class="sep"></div><div class="prop"><span class="k">Created</span><span class="v none">Jan 1 by Mika Sato</span></div>
    </aside></div></div></div>`,
  new: dir => `<div class="app">${sidebar(dir, 'app')}<div class="main">${header('App')}${groups()}</div><div class="scrim"></div>
    <div class="dlg" role="dialog" aria-label="New issue"><div class="dlg-h"><span class="tm" style="background:#4b63c9">A</span>App ${I('chev-r')} New issue<span class="grow"></span>${I('x')}</div>
      <div class="dlg-t">Fix the late delivery estimate<span class="caret"></span></div><div class="dlg-d">Add a description…</div>
      <div class="dlg-p"><span class="pill set">${st('todo')}Todo</span><span class="pill set">${pri(3)}High</span><span class="pill">${I('user')}Assignee</span><span class="pill">${I('box')}Project</span><span class="pill">${I('tag')}Labels</span><span class="pill">${I('cal')}Due date</span><span class="pill">${I('more')}</span></div>
      <div class="dlg-f"><span class="sw"></span>Create more<span class="grow"></span><span class="btn pri">Create issue <span class="kbd">⌘↵</span></span></div></div></div>`,
  settings: dir => `<div class="app"><aside class="sb"><div class="sbi">${I('chev-l')}Back to app</div><div class="sbs">Account</div>
      <div class="sbi">${I('user')}Profile</div><div class="sbi on">${I('sliders')}Preferences</div><div class="sbi">${I('clock')}Open sessions</div>
      <div class="sbs">Workspace</div><div class="sbi">${I('user')}Members</div><div class="sbi">${I('tag')}Labels</div><div class="sbi">${I('link')}API keys</div><div class="sbi">${I('branch')}GitHub</div>
      <div class="sbs">Automation</div><div class="sbi">${I('bot')}Agents</div><div class="sbi">${I('box')}Runners</div></aside>
    <div class="main"><div class="setp"><div class="set-c"><h2>Preferences</h2>
      <h3>Interface</h3><div class="sgrp"><div class="sgrp-b">
        <div class="srow"><div class="grow"><div class="nm">Language</div><div class="ds">Of the app and of your emails.</div></div><span class="field dd">System ${I('chev-d', 'meta')}</span></div>
        <div class="srow"><div class="grow"><div class="nm">Home page</div><div class="ds">Where Bento opens on this device.</div></div><span class="field dd">My issues ${I('chev-d', 'meta')}</span></div>
        <div class="srow"><div class="grow"><div class="nm">Keyboard shortcuts</div><div class="ds">Single keys such as C, G or ? act anywhere.</div></div><span class="sw on"></span></div></div></div>
      <h3>Appearance</h3><div class="sgrp"><div class="sgrp-b">
        <div class="srow"><div class="grow"><div class="nm">Theme</div><div class="ds">System follows your operating system.</div></div><div class="seg"><span>System</span><span class="${dir === 'b' ? 'on' : ''}">Light</span><span class="${dir === 'b' ? '' : 'on'}">Dark</span></div></div>
        ${dir === 'c' ? `<div class="srow"><div class="grow"><div class="nm">State colors</div><div class="ds">The only colors of the interface: what an agent or a check is doing.</div></div><span class="state work"><span class="live"></span>Working</span><span class="state ready">Ready</span><span class="state need">Needs you</span><span class="state fail">Failed</span></div>`
        : `<div class="srow"><div class="grow"><div class="nm">Accent color</div><div class="ds">The color of what waits for you.</div></div><div class="hs" style="gap:10px">${(dir === 'a' ? ['#d5383e', '#5e69d1', '#2f8046', '#2f73c9', '#a06500', '#c4427f'] : ['#2854e0', '#0e8f7a', '#c2410c', '#be185d', '#3f3f46']).map((c, i) => `<span class="swatch ${i ? '' : 'on'}" style="background:${c}"></span>`).join('')}</div></div>`}
        <div class="srow"><div class="grow"><div class="nm">Increase contrast</div><div class="ds">Stronger borders and brighter secondary text.</div></div><span class="sw"></span></div>
        <div class="srow"><div class="grow"><div class="nm">Density</div><div class="ds">How much room each line of a list takes.</div></div><div class="seg"><span class="on">Comfortable</span><span>Compact</span></div></div></div></div>
    </div></div></div></div>`,
  login: dir => `<div class="login"><div class="login-c"><span class="mark">${logo(dir)}</span><h2>Log in to Bento</h2>
      <div class="f"><span class="lbl">Email</span><span class="field lg on">mika@umami.example</span></div>
      <div class="f"><span class="lbl">Password</span><span class="field lg ph">Your password</span></div>
      <span class="btn pri lg">Continue</span><span class="meta" style="text-align:center">Accounts are created by your workspace admin.</span></div></div>`,
  mobile: dir => `<div class="phone"><header class="hd">${I('menu')}<h1 class="grow">App</h1>${I('search')}${I('edit')}</header>
      <div class="tb" style="padding:0 12px"><div class="tabs"><span class="tab on">All issues</span><span class="tab">Active</span><span class="tab">Backlog</span></div><span class="grow"></span>${I('filter', 'meta')}</div>
      ${groups(true, 4)}<nav class="tabbar"><span>${I('alert')}Needs you</span><span>${I('inbox')}Inbox</span><span class="on">${I('target')}Issues</span><span>${I('bot')}Agents</span></nav></div>`,
  site: dir => {
    const t = { a: ['Every task in its own compartment.', 'The open-source tracker you host yourself. Issues, cycles and agents, each in its place, on your own server.'],
      b: ['Project tracking that stays calm.', 'Plan, assign and review, with people and agents in the same list. Open source, on your own server.'],
      c: ['issues, agents,<br>your server.', 'A self-hosted tracker for teams that ship with agents. One binary, one database, every run on the record.'] }[dir];
    return `<div class="site"><nav><span class="lock">${logo(dir)}${dir === 'a' ? 'Bento' : 'bento'}</span><span>Features</span><span>Agents</span><span>Docs</span><span>Changelog</span><span class="grow"></span><span>GitHub ★ 4.2k</span><span class="btn pri">Self-host</span></nav>
      <div class="hero"><div><span class="eyebrow"><span class="live"></span>v1.4 · agents can open merge requests</span><h2>${t[0]}</h2><p class="lead">${t[1]}</p>
        <div class="hs" style="gap:12px"><span class="btn pri lg">Read the install guide</span><span class="cmd"><b>$</b> docker compose up -d</span></div>
        <div class="facts"><span><b>AGPL-3.0</b> license</span><span><b>1</b> binary</span><span><b>0</b> telemetry</span></div></div>
        <div class="shot"><div class="app">${sidebar(dir, 'app')}<div class="main">${header('App')}${groups()}</div></div></div></div></div>`;
  },
  components: dir => `<div class="kit">
    <div><h4>Boutons</h4><div class="hs wrap"><span class="btn pri">Create issue</span><span class="btn">Review</span><span class="btn ghost">${I('filter')}Filter</span><span class="btn danger">Delete</span><span class="btn off">Disabled</span><span class="btn ico">${I('plus')}</span><span class="btn pri focus">Focus</span></div></div>
    <div><h4>Champs</h4><div class="vs"><span class="field ph">Search issues…</span><span class="field on">mika@umami.example</span><span class="field err">mika@umami</span><span class="errmsg">${I('alert')}This address has no domain. Add what comes after the @.</span></div></div>
    <div><h4>Pastilles : vide, remplie</h4><div class="hs wrap"><span class="pill">${I('user')}Assignee</span><span class="pill">${I('cal')}Due date</span><span class="pill set">${st('todo')}Todo</span><span class="pill set">${pri(3)}High</span><span class="pill set">${av('NH')}Nora Holm</span></div>
      <h4 style="margin-top:18px">Labels, états d'agent, touches</h4><div class="hs wrap">${tag('Bug')}${tag('Feature')}<span class="state work"><span class="live"></span>Working</span><span class="state ready">${I('check')}Ready</span><span class="state need">Needs you</span><span class="state fail">Failed</span><span class="kbd">⌘K</span><span class="kbd">C</span></div></div>
    <div><h4>Menu</h4><div class="menu"><div class="mi s">${I('search')}Set priority…</div><div class="mi">${pri(4)}Urgent<span class="kbd">1</span></div><div class="mi on">${pri(3)}High<span class="kbd">2</span></div><div class="mi">${pri(2)}Medium<span class="kbd">3</span></div><div class="mi">${pri(1)}Low<span class="kbd">4</span></div></div></div>
    <div class="wide"><h4>Lignes : repos, survol, sélection, focus clavier</h4><div class="grp"><div class="grp-b">${(row.k = 'todo', row(GROUPS[2][1][0]))}<div class="row" style="background:var(--hover)">${pri(2)}<span class="id">APP-8</span>${st('todo')}<span class="ttl trunc grow">Delivery time is wrong across time zones</span>${tag('Bug')}${av('F')}<span class="meta date">2d</span></div>
      <div class="row sel">${pri(2)}<span class="id">APP-7</span>${st('todo')}<span class="ttl trunc grow">Empty state of the favorites</span>${tag('Design')}${av('NH')}<span class="meta date">4d</span></div>
      <div class="row focus" style="outline-offset:-3px;border-radius:calc(var(--r-card) - 2px)">${pri(1)}<span class="id">APP-9</span>${st('todo')}<span class="ttl trunc grow">Tip the courier after the delivery</span>${tag('Feature')}${av('')}<span class="meta date">4d</span></div></div></div></div>
    <div><h4>Carte</h4><div class="col" style="width:auto"><div class="card"><div class="hs"><span class="mono meta grow">APP-1</span>${av('@Fixer')}</div><div class="ttl">Apple Pay sheet closes when the address changes</div><div class="state work"><span class="live"></span>Running the checkout tests</div><div class="hs">${pri(4)}${tag('Bug')}</div></div></div></div>
    <div><h4>État vide</h4><div class="grp"><div class="grp-b"><div class="empty"><span class="pic">${I('inbox')}</span><b>Nothing needs you</b><span>When an agent finishes or gets stuck, it lands here.</span></div></div></div></div>
    <div><h4>Contrôles</h4><div class="vs"><div class="hs"><span class="sw"></span><span class="sw on"></span><div class="seg"><span class="on">Comfortable</span><span>Compact</span></div></div><div class="tabs" style="height:28px"><span class="tab on">All issues</span><span class="tab">Active</span><span class="tab">Backlog</span></div></div></div>
  </div>`,
};

// Fill every [data-screen] from its template, in the direction of its nearest .d.
function render(root = document) {
  root.querySelectorAll('[data-screen]').forEach(el => { el.innerHTML = SCREENS[el.dataset.screen](el.closest('.d').dataset.dir); });
}
// A frame is drawn at its real size (1440 or 390 wide) and scaled to the room it has.
const fit = new ResizeObserver(es => es.forEach(({ target: el }) => {
  const w = +el.dataset.w, floor = el.dataset.min ? +el.dataset.min : 0;
  el.style.setProperty('--s', Math.max(Math.min(el.clientWidth / w, 1), floor));
}));
