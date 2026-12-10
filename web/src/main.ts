import { createApp } from 'vue';
import { kit, appVersion, githubReleaseUpdater } from '@beedywool/kit';
import '@beedywool/kit/styles.css';
import './styles.css';
import App from './App.vue';
import { router } from './router';
import { APP, MARK, REPO, THEME } from './app';
import { ICONS } from './icons';
import { carry, shell } from './lib/native';

// The kit's install. Carry is a native app (Capacitor on Android, Tauri on Linux): no service worker
// or install prompt (`pwa: false`, no App card), no sign-in, and its updates are the GitHub releases,
// checked from Settings → About.
createApp(App)
    .use(router)
    .use(kit, {
        app: APP,
        mark: MARK,
        icons: ICONS,
        router,
        theme: THEME,
        pwa: false,
        settings: { auth: false, appCard: false },
        text: { themeSaved: 'System follows the device' },
        updates: githubReleaseUpdater({
            repo: REPO,
            current: appVersion(),
            // Android installs the APK itself; Linux opens the release page (an AppImage is replaced by hand)
            asset: shell === 'linux' ? /\.AppImage$/i : /\.apk$/i,
            install: shell === 'android' ? (url) => carry.installUpdate({ url }) : undefined,
            open: (url) => carry.openUrl({ url }),
        }),
    })
    .mount('#app');
