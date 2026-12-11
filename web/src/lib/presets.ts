// The presets (presets/presets.json at the repo root, the list both native sides read too): their
// names, icons and hints for the UI. Detection itself is native (`detect`).
import data from '../../../presets/presets.json';
import type { IconName } from '@beedywool/kit';

export interface Preset {
    id: string;
    name: string;
    icon: IconName;
    note?: string;
    kind?: 'ludusavi' | 'files' | 'marker';
    /** The Add dialog's section (format 2; format 1 presets are games) */
    group?: 'files' | 'notes' | 'games';
    pickHint: string;
    moveHint: string;
}

export const PRESETS = (data as { presets: Preset[] }).presets;

export const presetOf = (id: string): Preset | undefined => PRESETS.find((p) => p.id === id);

/** The icon of a sync: its preset's, or a folder */
export const iconOf = (preset: string): IconName => presetOf(preset)?.icon ?? 'folder';

export type Group = 'files' | 'notes' | 'games';
export const groupOf = (p: Preset): Group => p.group ?? 'games';
