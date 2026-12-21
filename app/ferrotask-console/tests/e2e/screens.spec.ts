// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import { expect, test } from '@playwright/test';

import { capture } from './capture';

test('the overview reads the operator API', async ({ page }) => {
    await page.goto('/');
    await expect(page.getByRole('heading', { level: 1, name: 'Overview' })).toBeVisible();
    await expect(page.getByText('Timers overdue: 1').first()).toBeVisible();
    await expect(page.getByText('Cards per decision module').first()).toBeVisible();
    await expect(page.getByText('sepsis_screening').first()).toBeVisible();
    await capture(page, 'overview');
});

test('the preferences page', async ({ page }) => {
    await page.goto('/preferences');
    await expect(page.getByRole('heading', { level: 1, name: 'Preferences' })).toBeVisible();
    await capture(page, 'preferences');
});

test('the help page states the build', async ({ page }) => {
    await page.goto('/help');
    await expect(page.getByText('laravel-rust')).toBeVisible();
    await capture(page, 'help');
});

test('the keyboard shortcuts dialog', async ({ page }, info) => {
    test.skip(info.project.name === 'phone', 'a phone has no keyboard shortcuts');
    await page.goto('/');
    await expect(page.getByRole('heading', { level: 1, name: 'Overview' })).toBeVisible();
    await page.keyboard.press('?');
    await expect(page.getByRole('dialog')).toBeVisible();
    await capture(page, 'shortcuts', { fullPage: false });
});

test('the command menu', async ({ page }, info) => {
    test.skip(info.project.name === 'phone', 'a phone opens no command menu from the keyboard');
    await page.goto('/');
    await expect(page.getByRole('heading', { level: 1, name: 'Overview' })).toBeVisible();
    await page.keyboard.press('ControlOrMeta+k');
    await expect(page.getByRole('dialog')).toBeVisible();
    await capture(page, 'command-menu', { fullPage: false });
});

test('the not-found page', async ({ page }) => {
    await page.goto('/no-such-page');
    await capture(page, 'not-found');
});

test('no response is stored by a cache', async ({ page }) => {
    const answer = await page.goto('/');
    expect(answer?.headers()['cache-control']).toBe('no-store');
});

test('every script runs by its nonce', async ({ page }) => {
    const answer = await page.goto('/');
    const policy = answer?.headers()['content-security-policy'] ?? '';
    expect(policy).toContain("script-src 'nonce-");
    expect(policy).not.toContain("'unsafe-eval'");
});

test.describe('signed out', () => {
    test.use({ storageState: { cookies: [], origins: [] } });

    test('the sign-in page', async ({ page }) => {
        await page.goto('/sign-in');
        await capture(page, 'sign-in');
    });

    test('the session-expired page', async ({ page }) => {
        await page.goto('/session-expired');
        await capture(page, 'session-expired');
    });

    test('the signed-out page', async ({ page }) => {
        await page.goto('/signed-out');
        await capture(page, 'signed-out');
    });

    test('a guest is sent to the sign-in page', async ({ page }) => {
        await page.goto('/');
        await expect(page).toHaveURL(/\/sign-in$/);
    });
});
