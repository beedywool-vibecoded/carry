import { fileURLToPath, URL } from 'node:url';
import { defineConfig } from 'vite';
import vue from '@vitejs/plugin-vue';
import { kitPlugin } from '@beedywool/kit/vite';

// The web part of Carry's native apps: built into dist/, which `npx cap sync android` copies into the
// APK and the Linux app (linux/app) loads. No server and no service worker (`pwa: false`). The
// presets live at the repo root (presets/presets.json, shared with both native sides): the dev
// server may read there.
export default defineConfig({
    plugins: [vue(), kitPlugin()],
    resolve: { alias: { '@': fileURLToPath(new URL('./src', import.meta.url)) } },
    server: { fs: { allow: ['..'] } },
    build: { target: 'es2022' },
});
