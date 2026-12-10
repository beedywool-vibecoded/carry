// The presets (presets/presets.json at the repo root, the list both native sides read too): their
// names, icons and hints for the UI. Detection itself is native (`detect`).
import data from '../../../presets/presets.json';
import type { IconName } from '@beedywool/kit';

export interface Preset {
    id: string;
    name: string;
    icon: IconName;
    note?: string;
    kind?: 'ludusavi';
    pickHint: string;
    moveHint: string;
}

export const PRESETS = (data as { presets: Preset[] }).presets;

export const presetOf = (id: string): Preset | undefined => PRESETS.find((p) => p.id === id);

/** The icon of a sync: its preset's, or a folder */
export const iconOf = (preset: string): IconName => presetOf(preset)?.icon ?? 'folder';
