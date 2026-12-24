// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import { defineConfig, devices } from '@playwright/test';

import base from './playwright.config';

// The screens the family's website shows, at double resolution: the console of `playwright.config.ts`
// over the tasks of `tests/site/ferrotask.ts`, run in CI only. The reviewer's screens stay over their
// own fixtures.
const OPERATOR = 'test-results/.auth/operator.json';

const site = {
    ...devices['Desktop Chrome'],
    viewport: { width: 1280, height: 800 },
    deviceScaleFactor: 2,
    storageState: OPERATOR,
};

const servers = [base.webServer ?? []].flat();

export default defineConfig({
    testDir: 'tests/site',
    outputDir: 'test-results/site',
    fullyParallel: false,
    workers: 1,
    forbidOnly: true,
    reporter: [['list']],
    use: base.use,
    projects: [
        { name: 'sign-in', testDir: 'tests/e2e', testMatch: /sign-in\.setup\.ts/ },
        { name: 'site', use: site, dependencies: ['sign-in'] },
        { name: 'site-dark', use: { ...site, colorScheme: 'dark' }, dependencies: ['sign-in'] },
        { name: 'site-phone', use: { ...devices['Pixel 7'], storageState: OPERATOR }, dependencies: ['sign-in'] },
    ],
    webServer: servers.map((server) =>
        server.command === 'node tests/e2e/ferrotask.ts'
            ? { ...server, command: 'node tests/site/ferrotask.ts' }
            : server,
    ),
});
