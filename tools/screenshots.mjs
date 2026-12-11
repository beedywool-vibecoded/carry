// Screenshots of every page and dialog, from the built web app in Chromium with the fake bridge
// (web/src/lib/fake.ts) standing in for the phone or carryd. One browser, one page at a time.
//   cd web && npm run build && npx vite preview --port 4173 &
//   CHROMIUM=/usr/bin/google-chrome-stable PW_MODULES=<a node_modules with playwright-core> \
//       node tools/screenshots.mjs http://localhost:4173 screenshots/0.1.0
// Each feature gets its own folder under the output (connect, folders, add-folder, folder, options, files, settings).
import { mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { chromiumPath, loadChromium } from '../node_modules/@beedywool/kit/tools/browser.mjs';

const BASE = process.argv[2] ?? 'http://localhost:4173';
const OUT = process.argv[3] ?? 'screenshots/0.1.0';

const { chromium } = await loadChromium();
const browser = await chromium.launch({ executablePath: chromiumPath() });
const counters = {};

/** A fresh context: the fake's start (platform, state), light or dark, phone or wide */
async function open(path, { width = 360, height = 780, dark = false, init = {} } = {}) {
    const ctx = await browser.newContext({
        viewport: { width, height },
        deviceScaleFactor: 2,
        hasTouch: width < 760,
        isMobile: width < 760,
        colorScheme: dark ? 'dark' : 'light',
    });
    await ctx.addInitScript(
        ([init, dark]) => {
            localStorage.setItem('carry.mode', dark ? 'dark' : 'light');
            window.carryFakeInit = { delay: 1600, ...init };
        },
        [init, dark]
    );
    const p = await ctx.newPage();
    await p.goto(BASE + path);
    await settle(p, 900);
    return p;
}
const settle = (p, ms = 700) => p.waitForTimeout(ms);
async function shot(p, feature, name, full = true) {
    const dir = join(OUT, feature);
    mkdirSync(dir, { recursive: true });
    counters[feature] = (counters[feature] ?? 0) + 1;
    const file = join(dir, `${String(counters[feature]).padStart(2, '0')}-${name}.png`);
    await p.screenshot({ path: file, fullPage: full });
    console.log(file);
}
const done = (p) => p.context().close();
const WIDE = { width: 1200, height: 860 };

// Connect: the first run
let p = await open('/', { init: { state: 'empty' } });
await shot(p, 'connect', 'first-run-360');
await p.getByRole('button', { name: 'Nextcloud' }).click();
await settle(p);
await shot(p, 'connect', 'nextcloud-address-360', false);
await p.getByPlaceholder('cloud.example.com').fill('cloud.example.com');
await p.getByRole('button', { name: 'Connect', exact: true }).click();
await settle(p, 400);
await shot(p, 'connect', 'signing-in-360');
await settle(p, 1800);
await shot(p, 'connect', 'connected-360');
await done(p);
p = await open('/', { ...WIDE, init: { state: 'empty' } });
await shot(p, 'connect', 'first-run-1200');
await done(p);

// Folders: Home
p = await open('/');
await shot(p, 'folders', 'home-360');
await p.getByRole('button', { name: 'Sync now' }).first().click();
await settle(p, 400);
await shot(p, 'folders', 'syncing-360');
await settle(p, 1800);
await shot(p, 'folders', 'synced-360');
await done(p);
p = await open('/', { ...WIDE });
await shot(p, 'folders', 'home-1200');
await done(p);
p = await open('/', { ...WIDE, dark: true, init: { platform: 'linux' } });
await shot(p, 'folders', 'home-linux-dark-1200');
await done(p);
p = await open('/', { init: { state: 'error' } });
await shot(p, 'folders', 'sync-error-360');
await done(p);
p = await open('/', { init: { state: 'noaccess' } });
await shot(p, 'folders', 'no-file-access-360');
await done(p);
p = await open('/', { init: { state: 'moved' } });
await shot(p, 'folders', 'moved-to-nextcloud-360');
await done(p);

// Add a folder
p = await open('/');
await p.getByRole('button', { name: 'Add a folder' }).click();
await settle(p, 900);
await shot(p, 'add-folder', 'choose-360');
await p
    .getByRole('button', { name: /RetroArch save states/ })
    .first()
    .click();
await settle(p);
await shot(p, 'add-folder', 'found-folder-360');
await p.getByRole('button', { name: 'Back' }).click();
await settle(p);
await p
    .getByRole('button', { name: /Dolphin \(GameCube\)/ })
    .first()
    .click();
await settle(p);
await shot(p, 'add-folder', 'android-data-blocked-360');
await done(p);
p = await open('/', { ...WIDE, init: { platform: 'linux' } });
await p.getByRole('button', { name: 'Add a folder' }).first().click();
await settle(p, 900);
await shot(p, 'add-folder', 'choose-linux-1200');
await p.getByRole('button', { name: /Steam or PC game/ }).click();
await settle(p, 900);
await p.getByPlaceholder('Search games').fill('hol');
await settle(p, 900);
await shot(p, 'add-folder', 'pc-search-linux-1200');
await done(p);
p = await open('/');
await p.getByRole('button', { name: 'Set up here' }).click();
await settle(p, 900);
await shot(p, 'add-folder', 'set-up-here-360');
await done(p);

// One folder
p = await open('/sync/k3m9x2');
await settle(p, 600);
await shot(p, 'folder', 'game-360');
await p.getByRole('button', { name: 'Restore' }).nth(1).click();
await settle(p);
await shot(p, 'folder', 'restore-confirm-360', false);
await p.getByRole('button', { name: 'Restore', exact: true }).last().click();
await settle(p, 500);
await shot(p, 'folder', 'restoring-360');
await done(p);
p = await open('/sync/k3m9x2', { ...WIDE });
await settle(p, 600);
await shot(p, 'folder', 'game-1200');
await p.getByRole('button', { name: 'More' }).click();
await settle(p, 400);
await shot(p, 'folder', 'menu-1200', false);
await done(p);

// 0.2: a folder's options (send only, skip, encryption), what happened, files on the storage
p = await open('/sync/doc4k2');
await settle(p, 700);
await shot(p, 'options', 'encrypted-documents-360');
await done(p);
p = await open('/sync/k3m9x2', { ...WIDE });
await settle(p, 700);
await p.getByRole('switch', { name: /Send only/ }).click();
await settle(p, 800);
await shot(p, 'options', 'send-only-1200');
await p.getByLabel('Add a pattern').fill('*.bak');
await p.getByRole('button', { name: 'Add', exact: true }).click();
await settle(p, 600);
await shot(p, 'options', 'skip-added-1200');
await p.getByRole('button', { name: 'Encrypt', exact: true }).first().click();
await settle(p);
await p.getByLabel('Passphrase').fill('a long passphrase');
await p.getByLabel('Again').fill('a long passphrase');
await settle(p, 300);
await shot(p, 'options', 'encrypt-dialog-1200', false);
await done(p);
p = await open('/sync/doc4k2', { init: { state: 'locked' } });
await settle(p, 700);
await shot(p, 'options', 'locked-360');
await p.getByRole('button', { name: 'Unlock', exact: true }).first().click();
await settle(p);
await shot(p, 'options', 'unlock-dialog-360', false);
await done(p);
p = await open('/', { init: { state: 'waiting' } });
await shot(p, 'options', 'waiting-for-game-360');
await done(p);
p = await open('/sync/k3m9x2/files');
await settle(p, 900);
await shot(p, 'files', 'now-360');
await p.getByRole('button', { name: 'Save Pokemon Emerald.srm' }).click();
await settle(p, 900);
await shot(p, 'files', 'saved-360', false);
await p.getByRole('combobox', { name: 'Show' }).click();
await settle(p, 400);
await shot(p, 'files', 'pick-version-360', false);
await done(p);
p = await open('/', { init: { state: 'connected' } });
await p.getByRole('button', { name: 'Add a folder' }).first().click();
await settle(p, 900);
await p.getByRole('button', { name: /^Any folder/ }).click();
await settle(p, 900);
await p.getByRole('switch', { name: /Encrypt/ }).click();
await settle(p, 600);
await shot(p, 'add-folder', 'encrypt-on-add-360');
await done(p);

// Settings
p = await open('/settings');
await shot(p, 'settings', 'general-360');
await p.getByRole('combobox', { name: 'Sync', exact: true }).click();
await settle(p, 400);
await shot(p, 'settings', 'when-menu-360', false);
await p.getByRole('option', { name: /On a schedule/ }).click();
await settle(p, 800);
await shot(p, 'settings', 'schedule-360');
await done(p);
p = await open('/settings/storage');
await shot(p, 'settings', 'storage-360');
await p.getByRole('button', { name: 'Move', exact: true }).click();
await settle(p);
await shot(p, 'settings', 'move-dialog-360', false);
await p.getByPlaceholder('cloud.example.com').fill('cloud.example.com');
await p.getByRole('button', { name: 'Move', exact: true }).last().click();
await settle(p, 900);
await shot(p, 'settings', 'moving-360', false);
await done(p);
p = await open('/settings/access', { init: { state: 'noaccess' } });
await shot(p, 'settings', 'phone-access-360');
await done(p);
p = await open('/settings', { ...WIDE, dark: true, init: { platform: 'linux' } });
await shot(p, 'settings', 'general-linux-dark-1200');
await done(p);

await browser.close();
