// The kit's ESLint config (flat, ESLint 10), shared by every app: @beedywool/kit/eslint. The Android
// project holds Capacitor's copies of the web build: not ours to lint.
import config from '@beedywool/kit/eslint';

export default config({ ignores: ['android/**', 'linux/**', 'screenshots/**'] });
