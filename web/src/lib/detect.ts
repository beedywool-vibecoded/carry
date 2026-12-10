// The presets found on this device, read before the Add a game dialog opens: a dialog waits for its
// data instead of growing once it's there (the kit's design.md §11). Kept between openings and read
// again each time (an emulator installed meanwhile shows up).
import { ref } from 'vue';
import type { Detected } from './bridge';
import { carry } from './native';

export const detected = ref<Detected[] | null>(null);

export async function loadDetected(): Promise<Detected[]> {
    const d = await carry.detect().catch(() => [] as Detected[]);
    detected.value = d;
    return d;
}
