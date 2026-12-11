// Carry's own icon names, on top of the kit's (BASE_ICONS in @beedywool/kit/lib/icons.ts). Add a
// name here (one `name: 'ligature',` per line) and run `npm run icons` in web/.
import type { IconMap } from '@beedywool/kit';

export const ICONS = {
    // The app and its mark
    carry: 'backpack',
    // Presets (presets/presets.json names these)
    game: 'sports_esports',
    states: 'save',
    disc: 'album',
    handheld: 'videogame_asset',
    pc: 'computer',
    folder: 'folder',
    folderOpen: 'folder_open',
    documents: 'description',
    pictures: 'photo_library',
    camera: 'photo_camera',
    screenshots: 'screenshot_monitor',
    downloads: 'download',
    music: 'music_note',
    notes: 'edit_note',
    vault: 'diamond',
    graph: 'account_tree',
    // Storage and devices
    drive: 'add_to_drive',
    nextcloud: 'cloud_circle',
    move: 'drive_file_move',
    phone: 'smartphone',
    // Sync settings and states
    watch: 'motion_photos_on',
    manual: 'touch_app',
    wifi: 'wifi',
    battery: 'battery_saver',
    conflict: 'call_split',
    restore: 'settings_backup_restore',
    waiting: 'hourglass_empty',
    found: 'travel_explore',
} as const satisfies IconMap;

declare module '@beedywool/kit/lib/icons' {
    // eslint-disable-next-line @typescript-eslint/no-empty-object-type
    interface IconRegistry extends Record<keyof typeof ICONS, true> {}
}
