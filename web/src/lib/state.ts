// The status from the native side, kept in one reactive store every page reads. The native side
// pushes a new Status after anything changes (`onStatus`); calls that change something answer one
// too. `act` runs a call, puts its Status in, and shows its error (written for people) in the
// snackbar.
import { reactive } from 'vue';
import { toast } from '@beedywool/kit/lib/ui';
import { bridgeError, type Progress, type Status } from './bridge';
import { carry } from './native';

export const state = reactive({
    loaded: false,
    status: null as Status | null,
    /** A long task's progress (a move, a restore), null when none */
    progress: null as Progress | null,
    /** When the sync run in `progress` started being followed, for the time left */
    since: null as { id: string; at: number; done: number } | null,
});

let started = false;
export async function start() {
    if (started) return;
    started = true;
    carry.onStatus((s) => (state.status = s));
    carry.onProgress((p) => {
        // A new run (another sync, or the count going back): the time left starts over
        if (p?.id && (state.since?.id !== p.id || (state.progress?.done ?? 0) > p.done)) {
            state.since = { id: p.id, at: Date.now(), done: p.done };
        }
        if (!p) state.since = null;
        state.progress = p;
    });
    await refresh();
}

export async function refresh() {
    try {
        state.status = await carry.status();
    } catch (e) {
        toast(bridgeError(e).message, true);
    } finally {
        state.loaded = true;
    }
}

/**
 * Runs a call that answers a Status. Resolves with it, or null after showing the error. `done`: the
 * snackbar after it worked. A cancelled sign-in says nothing (the person closed it on purpose).
 */
export async function act(fn: () => Promise<Status>, done?: string): Promise<Status | null> {
    try {
        const s = await fn();
        state.status = s;
        if (done) toast(done);
        return s;
    } catch (e) {
        const err = bridgeError(e);
        if (err.code !== 'cancelled') toast(err.message, true);
        return null;
    }
}
