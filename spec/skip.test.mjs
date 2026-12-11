// The reference skip matcher passes every shared case.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { skipped } from './skip.mjs';

const { cases } = JSON.parse(readFileSync(new URL('./fixtures/skip.json', import.meta.url), 'utf8'));
for (const c of cases)
    test(`${c.patterns.join(', ')} · ${c.path}`, () => assert.equal(skipped(c.patterns, c.path), c.skipped));
