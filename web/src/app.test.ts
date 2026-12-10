// The app's id and name are written in a few places: they must agree.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, existsSync } from 'node:fs';
import { APP, NAV } from './app.ts';
import { ICONS } from './icons.ts';

const read = (path: string) => readFileSync(new URL(path, import.meta.url), 'utf8');

test('the page title and the Capacitor config carry the name', () => {
    assert.match(read('../index.html'), new RegExp(`<title>${APP.name}</title>`));
    if (!existsSync(new URL('../capacitor.config.ts', import.meta.url))) return;
    const cap = read('../capacitor.config.ts');
    assert.match(cap, new RegExp(`appName: '${APP.name}'`));
    assert.match(cap, /appId: 'casa\.mignon\.carry'/);
});

test('every section fits the bottom bar: no hub', () => {
    assert.ok(NAV.length <= 4);
});

test('no service worker in the native apps', () => {
    assert.match(read('./main.ts'), /pwa: false/);
});

test('every preset has an icon Carry knows and both hints', () => {
    const { presets } = JSON.parse(read('../../presets/presets.json')) as {
        presets: { id: string; icon: string; pickHint: string; paths: { android: string[]; linux: string[] } }[];
    };
    const ids = new Set<string>();
    for (const p of presets) {
        assert.ok(!ids.has(p.id), `${p.id} twice`);
        ids.add(p.id);
        assert.ok(p.icon in ICONS, `${p.id}: icon ${p.icon}`);
        assert.ok(p.pickHint.endsWith('.'), `${p.id}: pickHint ends with a period`);
        assert.ok(Array.isArray(p.paths.android) && Array.isArray(p.paths.linux));
    }
});
