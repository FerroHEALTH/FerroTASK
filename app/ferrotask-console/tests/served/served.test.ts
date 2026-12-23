// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import { expect, test } from 'vitest';

import { serves } from './served.ts';

test('a route is served at its own address and method alone', () => {
    expect(serves('GET', '/ferrotask/operator/v1/queue')).toBe(true);
    expect(serves('GET', '/ferrotask/rest/openehr/v1/queue')).toBe(false);
    expect(serves('PATCH', '/ferrotask/operator/v1/queue')).toBe(false);
});

test('a parameter takes any one segment, and never none or two', () => {
    expect(serves('GET', '/ferrotask/rest/openehr/v1/definition/a')).toBe(true);
    expect(serves('GET', '/ferrotask/rest/openehr/v1/definition/')).toBe(false);
    expect(serves('GET', '/ferrotask/rest/openehr/v1/definition/a/no/such')).toBe(false);
});
