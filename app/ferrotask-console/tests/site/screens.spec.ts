// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import { expect, test, type Page } from '@playwright/test';

import { capture } from '../e2e/capture';

/** The invented tasks of `ferrotask.ts`, the overdue one first. */
const TASKS = ['Draw lactate', 'Start antibiotics', 'Inspect the foot wound', 'First walk after surgery'];

/** Every task is on the page, one of them overdue, and nothing on it failed. */
async function expectTasks(page: Page) {
    for (const task of TASKS) {
        await expect(page.getByText(task).filter({ visible: true }).first()).toBeVisible();
    }
    await expect(page.getByText('Overdue', { exact: true }).filter({ visible: true })).toHaveCount(1);
    await expect(page.getByText(/failed|could not be read/i).filter({ visible: true })).toHaveCount(0);
}

test('the overview, with the tasks that need someone', async ({ page }) => {
    await page.goto('/');
    await expect(page.getByRole('heading', { level: 1, name: 'Overview' })).toBeVisible();
    await expectTasks(page);
    await capture(page, 'site-overview');
});

test('the running plans that need someone', async ({ page }) => {
    await page.goto('/executions');
    await expect(page.getByRole('heading', { level: 1, name: 'Executions' })).toBeVisible();
    await expectTasks(page);
    await capture(page, 'site-executions');
});
