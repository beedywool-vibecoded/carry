// Carry's part of the kit's jump scan and alignment check (node_modules/@beedywool/kit/tools): the
// pages and interactions to play on `vite preview` (web/, fake bridge), the toolbars and dialogs to
// measure (docs/design.md in the kit, "Jump scan" and "Toolbars on one centre line").
//   cd web && npm run build && npx vite preview --port 4173
//   npm run jumpscan -- http://localhost:4173 [--only add-game]
//   npm run aligncheck -- http://localhost:4173
export default {
    port: 4173,

    jumpscan: ({ BASE, settle, click }) => ({
        scenarios: [
            { name: 'home', path: '/', run: async () => {} },
            {
                name: 'home-sync',
                path: '/',
                run: async (p) => {
                    await click(p, p.getByRole('button', { name: 'Sync now' }).first());
                    await p.waitForTimeout(2200);
                    await settle(p);
                },
            },
            {
                name: 'add-game',
                path: '/',
                run: async (p) => {
                    await click(p, p.getByRole('button', { name: 'Add a folder' }).first());
                    await p.waitForTimeout(900);
                    await click(p, p.getByRole('button', { name: /PPSSPP/ }).first());
                    await settle(p);
                    await click(p, p.getByRole('button', { name: 'Back' }));
                    await settle(p);
                    await p.keyboard.press('Escape');
                    await settle(p);
                },
            },
            {
                name: 'game',
                path: '/sync/k3m9x2',
                run: async (p) => {
                    await p.waitForTimeout(900);
                    await click(p, p.getByRole('button', { name: 'Sync now' }));
                    await p.waitForTimeout(2200);
                    await settle(p);
                },
            },
            {
                name: 'settings-schedule',
                path: '/settings',
                run: async (p) => {
                    await click(p, p.getByRole('combobox', { name: 'Sync', exact: true }));
                    await settle(p);
                    await click(p, p.getByRole('option', { name: /On a schedule/ }));
                    await settle(p);
                },
            },
            {
                name: 'settings-storage',
                path: '/settings/storage',
                run: async (p) => {
                    await click(p, p.getByRole('button', { name: 'Move', exact: true }));
                    await settle(p);
                    await p.keyboard.press('Escape');
                    await settle(p);
                },
            },
            {
                name: 'dialogs',
                path: '/',
                opt: 'dialogs',
                timeoutMs: 120000,
                run: async (p) => {
                    await p.goto(BASE + '/settings/storage', { waitUntil: 'load' });
                    await p.evaluate(() => (window.__sampling = true));
                    await p.waitForTimeout(1500);
                    await p.getByRole('button', { name: 'Move', exact: true }).click();
                    await p.waitForTimeout(1000);
                    await p.keyboard.press('Escape');
                    await p.waitForTimeout(600);
                    await p.goto(BASE + '/settings', { waitUntil: 'load' });
                    await p.evaluate(() => (window.__sampling = true));
                    await p.waitForTimeout(1500);
                    await p.getByRole('button', { name: 'Rename' }).click();
                    await p.waitForTimeout(1000);
                    await p.keyboard.press('Escape');
                    await p.waitForTimeout(600);
                },
            },
        ],
    }),

    aligncheck: () => ({
        pages: ['/', '/sync/k3m9x2', '/settings', '/settings/storage'],
        toolbars: ['.card-head', '.page-title', '.list-row', '.setting'],
        dialogs: [
            {
                name: 'move',
                path: '/settings/storage',
                open: (p) => p.getByRole('button', { name: 'Move', exact: true }).click(),
            },
        ],
        componentDialogs: [],
    }),
};
