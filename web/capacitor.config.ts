import type { CapacitorConfig } from '@capacitor/cli';

// The Android shell around web/dist. The Android project lives at the repo root (../android) so
// Gradle, the native plugin and the CI build don't sit inside the web folder.
const config: CapacitorConfig = {
    appId: 'casa.mignon.carry',
    appName: 'Carry',
    webDir: 'dist',
    android: { path: '../android' },
};

export default config;
