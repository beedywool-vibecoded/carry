// The merge of docs/sync.md in plain JavaScript: the reference the Kotlin (android/) and Rust (linux/)
// versions are checked against, through the same cases (fixtures/merge.json). Not shipped.
const WRITING_MS = 3000;

const live = (e) => (e && !e.deleted ? e : undefined);
const differs = (a, b) => (a ? a.hash : null) !== (b ? b.hash : null);
const cmp = (a, b) => (Buffer.from(a) < Buffer.from(b) ? -1 : Buffer.from(a) > Buffer.from(b) ? 1 : 0);

export function plan({ base, local, remote, now }) {
    const paths = [...new Set([...Object.keys(base), ...Object.keys(local), ...Object.keys(remote)])].sort(cmp);
    const out = [];
    for (const path of paths) {
        const b = live(base[path]);
        const l = live(local[path]);
        const r = live(remote[path]);
        const lc = differs(l, b);
        const rc = differs(r, b);
        let action = 'none';
        if (lc && l && now - l.modified < WRITING_MS) action = 'wait';
        else if (lc && !rc) action = l ? 'upload' : 'deleteRemote';
        else if (!lc && rc) action = r ? 'download' : 'deleteLocal';
        else if (lc && rc) {
            if (!differs(l, r)) action = 'adopt';
            else if (!r) action = 'upload';
            else if (!l) action = 'download';
            else action = l.modified > r.modified ? 'upload' : 'keepLocal';
        }
        if (action !== 'none') out.push({ path, action });
    }
    return out;
}

/**
 * Send only (docs/options.md §2): what a device in `send` mode keeps of a plan. Dropped actions
 * leave the base as it was, so the next run plans and drops them again.
 */
export function direct(actions, { mode = 'both', keepDeleted = true } = {}) {
    if (mode !== 'send') return actions;
    const out = [];
    for (const a of actions) {
        if (a.action === 'download' || a.action === 'deleteLocal') continue;
        if (a.action === 'deleteRemote' && keepDeleted) continue;
        out.push(a.action === 'keepLocal' ? { path: a.path, action: 'upload' } : a);
    }
    return out;
}

/** plan(), then direct() when the case says a mode */
export const planFor = (c) => direct(plan(c), { mode: c.mode, keepDeleted: c.keepDeleted });
