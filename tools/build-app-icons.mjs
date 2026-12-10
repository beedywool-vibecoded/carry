// Carry's icons, in the style of every app (the kit's design.md §4): the 12-wave "sunny" shape in
// #4f378b with the glyph in #eaddff. Writes the browser's favicon (web/public/favicon.svg), the
// Android adaptive icon (vector drawables: foreground, monochrome for themed icons, the #eaddff
// background), the glyph alone for the notification icon (drawable/ic_carry_glyph.xml), and the
// Linux app's source icon (linux/app/icon.svg; `npx tauri icon` makes every size from it).
// The glyph is Material Symbols Rounded "backpack", filled (the app glyph is filled, design.md §13):
// the FILL=1 instance's outline (fontTools' instancer at FILL 1, then the kit's tools/glyph.py).
// Run: node tools/build-app-icons.mjs
import { existsSync, mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const root = join(import.meta.dirname, '..');
const res = join(root, 'android/app/src/main/res');
// The 12-wave "sunny" shape (0..100 coordinates)
const SHAPE =
    'M99.2,50.0L98.6,53.2L96.8,56.2L94.5,58.9L92.2,61.3L90.6,63.8L89.8,66.5L89.7,69.6L89.8,73.0L89.7,76.6L88.9,79.8L87.0,82.4L84.1,84.1L80.7,85.1L77.3,85.5L74.1,86.0L71.4,87.0L69.2,88.9L67.1,91.4L65.0,94.2L62.5,96.6L59.6,98.2L56.4,98.6L53.1,97.7L50.0,96.0L47.1,94.1L44.4,92.7L41.6,92.0L38.7,92.2L35.4,93.0L31.9,93.6L28.5,93.7L25.4,92.6L23.0,90.5L21.2,87.5L20.1,84.1L19.1,80.9L17.8,78.2L15.9,76.2L13.2,74.6L10.2,73.0L7.1,71.1L4.8,68.7L3.5,65.8L3.4,62.5L4.3,59.1L5.6,55.8L6.8,52.8L7.2,50.0L6.8,47.2L5.6,44.2L4.3,40.9L3.4,37.5L3.5,34.2L4.8,31.3L7.1,28.9L10.2,27.0L13.2,25.4L15.9,23.8L17.8,21.8L19.1,19.1L20.1,15.9L21.2,12.5L23.0,9.5L25.4,7.4L28.5,6.3L31.9,6.4L35.4,7.0L38.7,7.8L41.6,8.0L44.4,7.3L47.1,5.9L50.0,4.0L53.1,2.3L56.4,1.4L59.6,1.8L62.5,3.4L65.0,5.8L67.1,8.6L69.2,11.1L71.4,13.0L74.1,14.0L77.3,14.5L80.7,14.9L84.1,15.9L87.0,17.6L88.9,20.2L89.7,23.4L89.8,27.0L89.7,30.4L89.8,33.5L90.6,36.2L92.2,38.7L94.5,41.1L96.8,43.8L98.6,46.8Z';
// Font units, 960 per em, y up
const GLYPH =
    'M240 80Q207 80 183.5 103.5Q160 127 160 160V640Q160 696 194.0 738.0Q228 780 280 794V840Q280 857 291.5 868.5Q303 880 320 880H360Q377 880 388.5 868.5Q400 857 400 840V800H560V840Q560 857 571.5 868.5Q583 880 600 880H640Q657 880 668.5 868.5Q680 857 680 840V794Q732 780 766.0 738.0Q800 696 800 640V160Q800 127 776.5 103.5Q753 80 720 80ZM240 160H720Q720 160 720.0 160.0Q720 160 720 160V640Q720 673 696.5 696.5Q673 720 640 720H320Q287 720 263.5 696.5Q240 673 240 640V160Q240 160 240.0 160.0Q240 160 240 160ZM580 400V360Q580 343 591.5 331.5Q603 320 620.0 320.0Q637 320 648.5 331.5Q660 343 660 360V440Q660 457 648.5 468.5Q637 480 620 480H340Q323 480 311.5 468.5Q300 457 300.0 440.0Q300 423 311.5 411.5Q323 400 340 400ZM240 160Q240 160 240.0 160.0Q240 160 240 160V640Q240 673 263.5 696.5Q287 720 320 720H640Q673 720 696.5 696.5Q720 673 720 640V160Q720 160 720.0 160.0Q720 160 720 160Z';

const PURPLE = '#4f378b';
const LAVENDER = '#eaddff';

const svgGlyph = `<g transform="translate(50 50) scale(0.05625) translate(-480 480) scale(1 -1)"><path d="${GLYPH}" fill="${LAVENDER}"/></g>`;
const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><path d="${SHAPE}" fill="${PURPLE}"/>${svgGlyph}</svg>`;
writeFileSync(join(root, 'web/public/favicon.svg'), svg);
if (existsSync(join(root, 'linux/app'))) writeFileSync(join(root, 'linux/app/icon.svg'), svg);

// Android vector groups apply one transform each, nested like the SVG's chain above
const glyphGroups = (color) => `
        <group android:translateX="50" android:translateY="50">
            <group android:scaleX="0.05625" android:scaleY="0.05625">
                <group android:translateX="-480" android:translateY="480">
                    <group android:scaleY="-1">
                        <path android:fillColor="${color}" android:pathData="${GLYPH}" />
                    </group>
                </group>
            </group>
        </group>`;

/** The 100-unit mark placed on the 108 dp adaptive canvas at `frac` of its width, centred. */
function vector(inner, frac) {
    const k = (108 * frac) / 100;
    const off = (108 - 100 * k) / 2;
    return `<?xml version="1.0" encoding="utf-8"?>
<!-- Made by tools/build-app-icons.mjs -->
<vector xmlns:android="http://schemas.android.com/apk/res/android"
    android:width="108dp"
    android:height="108dp"
    android:viewportWidth="108"
    android:viewportHeight="108">
    <group android:translateX="${off.toFixed(3)}" android:translateY="${off.toFixed(3)}">
        <group android:scaleX="${k.toFixed(5)}" android:scaleY="${k.toFixed(5)}">${inner}
        </group>
    </group>
</vector>
`;
}

if (existsSync(res)) {
    for (const d of ['drawable', 'values', 'mipmap-anydpi']) mkdirSync(join(res, d), { recursive: true });
    // 55 % of the canvas, like the PWAs' maskable icons
    writeFileSync(
        join(res, 'drawable/ic_launcher_foreground.xml'),
        vector(
            `
        <path android:fillColor="${PURPLE}" android:pathData="${SHAPE}" />${glyphGroups(LAVENDER)}`,
            0.55
        )
    );
    writeFileSync(join(res, 'drawable/ic_launcher_monochrome.xml'), vector(glyphGroups('#FFFFFFFF'), 0.55));
    writeFileSync(
        join(res, 'drawable/ic_carry_glyph.xml'),
        `<?xml version="1.0" encoding="utf-8"?>
<!-- Made by tools/build-app-icons.mjs: the notification icon -->
<vector xmlns:android="http://schemas.android.com/apk/res/android"
    android:width="24dp"
    android:height="24dp"
    android:viewportWidth="960"
    android:viewportHeight="960">
    <group android:translateY="960">
        <group android:scaleY="-1">
            <path android:fillColor="#FFFFFFFF" android:pathData="${GLYPH}" />
        </group>
    </group>
</vector>
`
    );
    writeFileSync(
        join(res, 'values/ic_launcher_background.xml'),
        `<?xml version="1.0" encoding="utf-8"?>\n<resources>\n    <color name="ic_launcher_background">#EADDFF</color>\n</resources>\n`
    );
    const adaptive = `<?xml version="1.0" encoding="utf-8"?>
<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">
    <background android:drawable="@color/ic_launcher_background" />
    <foreground android:drawable="@drawable/ic_launcher_foreground" />
    <monochrome android:drawable="@drawable/ic_launcher_monochrome" />
</adaptive-icon>
`;
    writeFileSync(join(res, 'mipmap-anydpi/ic_launcher.xml'), adaptive);
    writeFileSync(join(res, 'mipmap-anydpi/ic_launcher_round.xml'), adaptive);
}
console.log(
    'favicon.svg' +
        (existsSync(res) ? ', adaptive icon, notification glyph' : '') +
        (existsSync(join(root, 'linux/app')) ? ', linux/app/icon.svg' : '') +
        ' written'
);

// The Linux app's PNGs (Tauri: window, tray, .desktop): the same SVG rendered by Chromium, when one is
// there (the kit's tools/browser.mjs: CHROMIUM or Playwright's cache, PW_MODULES for playwright-core)
const icons = join(root, 'linux/app/icons');
if (existsSync(icons) && process.env.PW_MODULES) {
    const { chromiumPath, loadChromium } = await import('../node_modules/@beedywool/kit/tools/browser.mjs');
    const { chromium } = await loadChromium();
    const browser = await chromium.launch({ executablePath: chromiumPath() });
    for (const [file, size] of [
        ['32x32.png', 32],
        ['128x128.png', 128],
        ['128x128@2x.png', 256],
        ['icon.png', 512],
    ]) {
        const page = await browser.newPage({ viewport: { width: size, height: size } });
        await page.setContent(
            `<html><body style="margin:0;background:transparent">${svg.replace('<svg ', `<svg width="${size}" height="${size}" `)}</body></html>`
        );
        await page.screenshot({ path: join(icons, file), omitBackground: true });
        await page.close();
    }
    await browser.close();
    console.log('linux/app/icons written');
}
