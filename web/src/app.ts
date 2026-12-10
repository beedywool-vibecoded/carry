// Carry's identity on the web side: main.ts hands it to the kit (`app.use(kit, { app: APP, mark: MARK })`)
// and the pages read it here. The same UI runs in the Android app (Capacitor) and the Linux app (Tauri).
import type { KitApp, KitMark, ThemeConfig } from '@beedywool/kit';
import type { NavItem } from '@beedywool/kit/components/AppShell.vue';

export const APP = {
    /** Shown in the tab title and texts */
    name: 'Carry',
    /** The wordmark at the top of every page */
    brand: 'CARRY',
    /** Prefix of everything the kit keeps in localStorage ("carry.seed"…) */
    id: 'carry',
} as const satisfies KitApp;

/** The GitHub repository whose releases carry the APK and the Linux builds (Settings → About checks it) */
export const REPO = 'beedywool-vibecoded/carry';

/** The mark: the cookie with this filled glyph (the same glyph as the app icon) */
export const MARK: KitMark = { glyph: 'carry' };

/** Two sections: no hub */
export const NAV: NavItem[] = [
    { to: '/', label: 'Folders', icon: 'carry' },
    { to: '/settings', label: 'Settings', icon: 'settings' },
];

/** No notifications, nothing to tell the Launcher: the kit's defaults, under Carry's own keys */
export const THEME: ThemeConfig = { storageKey: 'carry' };
