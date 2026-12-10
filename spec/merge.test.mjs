// The reference merge passes every shared case: the cases themselves are consistent.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { plan } from './merge.mjs';

const { cases } = JSON.parse(readFileSync(new URL('./fixtures/merge.json', import.meta.url), 'utf8'));
for (const c of cases) test(c.name, () => assert.deepEqual(plan(c), c.expect));
