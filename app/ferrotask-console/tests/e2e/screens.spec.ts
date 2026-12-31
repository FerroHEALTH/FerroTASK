// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import { expect, test } from '@playwright/test';

import { capture } from './capture';

/** The held points of `commit-points-held-three.json`. */
const HELD = [
    '5d0e1f2a-7a1b-4c2d-9e3f-0a1b2c3d4e01',
    '6e1f2a3b-3b5a-4d6c-8e7f-1a2b3c4d5e02',
    '7f2a3b4c-3b5a-4d6c-8e7f-1a2b3c4d5e03',
];

test('the overview reads the operator API', async ({ page }) => {
    await page.goto('/');
    await expect(page.getByRole('heading', { level: 1, name: 'Overview' })).toBeVisible();
    await expect(page.getByText('Timers overdue: 1').first()).toBeVisible();
    await expect(page.getByText('Executions started per day').first()).toBeVisible();
    await expect(page.getByText('Draw lactate').first()).toBeVisible();
    await expect(page.getByText('96 offered, not claimed').filter({ visible: true }).first()).toBeVisible();
    await capture(page, 'overview');
});

test('the chart reads another period when the operator picks it', async ({ page }) => {
    await page.goto('/');
    await page.getByRole('button', { name: '7 days' }).click();
    await expect(page).toHaveURL(/[?&]days=7(&|$)/);
    await expect(page.getByRole('button', { name: '7 days' })).toHaveAttribute('aria-pressed', 'true');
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

test.describe('the executions', () => {
    const uid = '4f2a91c0-6b1e-4d3a-9f7e-2c8d5b1a0e11';

    test('the list opens on what needs attention', async ({ page }) => {
        await page.goto('/executions');
        await expect(page.getByRole('heading', { level: 1, name: 'Executions' })).toBeVisible();
        await expect(page.getByRole('link', { name: '4f2a91c0' })).toBeVisible();
        await capture(page, 'executions');
    });

    test('the All tab filters by status', async ({ page }) => {
        await page.goto('/executions?tab=all');
        await expect(page.getByRole('button', { name: 'Status' }).first()).toBeVisible();
        await capture(page, 'executions-all');
    });

    test('an execution names what is overdue and its first events', async ({ page }) => {
        await page.goto(`/executions/${uid}`);
        await expect(page.getByRole('heading', { level: 1, name: '4f2a91c0' })).toBeVisible();
        await expect(page.getByText('draw_lactate, execution 1, is open past its due time').first()).toBeVisible();
        await capture(page, 'execution');
    });

    test('the whole history', async ({ page }) => {
        await page.goto(`/executions/${uid}/history`);
        await expect(page.getByRole('heading', { level: 1, name: 'History of 4f2a91c0' })).toBeVisible();
        await capture(page, 'execution-history');
    });

    test('the item executions and the record of one', async ({ page }) => {
        await page.goto(`/executions/${uid}/records`);
        await capture(page, 'execution-records');
        await page.getByRole('button', { name: 'Open the record of draw_lactate' }).click();
        await expect(page.getByRole('dialog')).toBeVisible();
        await capture(page, 'execution-record', { fullPage: false });
    });

    test('the proposals and the empty holds', async ({ page }) => {
        await page.goto(`/executions/${uid}/records/proposals`);
        await expect(page.getByText('choice').first()).toBeVisible();
        await capture(page, 'execution-proposals');
        await page.goto(`/executions/${uid}/records/holds`);
        await expect(page.getByText('No hold in this execution')).toBeVisible();
        await capture(page, 'execution-holds');
    });
});

test.describe('the queues', () => {
    test('the points in commit pending are retried at once', async ({ page }) => {
        await page.goto('/queues');
        await expect(page.getByRole('heading', { level: 1, name: 'Queues' })).toBeVisible();
        await capture(page, 'queues');
        await page.getByRole('checkbox', { name: 'Select the document 81e2c4d0' }).check();
        await page.getByRole('button', { name: 'Retry 1 document' }).click();
        await expect(page.getByText('The documents are due now').first()).toBeVisible();
    });

    test('held points lead to their executions and are released after a look at each record', async ({ page }) => {
        await page.request.delete('http://127.0.0.1:18080/decided');
        await page.goto('/queues/held');
        await expect(page.getByRole('link', { name: 'Open the execution 4f2a91c0' }).first()).toHaveAttribute(
            'href',
            '/executions/4f2a91c0-6b1e-4d3a-9f7e-2c8d5b1a0e11',
        );
        await expect(page.getByText('the CDR shows no such document').filter({ visible: true }).first()).toBeVisible();
        await expect(
            page.getByText('0b9c8d7e-1a4f-4e6b-8c9d-0f2e3a4b5c63').filter({ visible: true }).first(),
        ).toBeVisible();
        await expect(page.getByRole('link', { name: /^Held\s*3$/ })).toBeVisible();
        await capture(page, 'queues-held-points');
        for (const point of HELD) {
            await page.getByRole('checkbox', { name: `Select the document ${point.slice(0, 8)}` }).check();
        }
        await page
            .getByRole('textbox', { name: 'Reason, recorded with each document' })
            .fill('Each record was looked at');
        await page.getByRole('button', { name: 'Release 3 documents' }).click();
        await expect(page.getByRole('alertdialog').or(page.getByRole('dialog'))).toContainText(
            'Look at the record of each patient first',
        );
        await capture(page, 'queues-held-release', { fullPage: false });
        await page.getByRole('button', { name: 'Release', exact: true }).click();
        await expect(page.getByText('No document is held').filter({ visible: true }).first()).toBeVisible();
    });

    test('no point is held', async ({ page }) => {
        await page.request.delete('http://127.0.0.1:18080/decided');
        for (const point of HELD) {
            await page.request.post(`http://127.0.0.1:18080/ferrotask/rest/openehr/v1/held_commit/${point}/decision`);
        }
        await page.goto('/queues/held');
        await expect(page.getByText('No document is held').filter({ visible: true }).first()).toBeVisible();
        await capture(page, 'queues-held');
    });
});

test.describe('the definitions', () => {
    test('every definition with its kind and lifecycle', async ({ page }) => {
        await page.goto('/definitions');
        await expect(page.getByRole('heading', { level: 1, name: 'Definitions' })).toBeVisible();
        await expect(page.getByText('Release candidate').filter({ visible: true }).first()).toBeVisible();
        await capture(page, 'definitions');
    });

    test('the work plans', async ({ page }) => {
        await page.goto('/definitions/work-plans');
        await expect(page.getByRole('heading', { level: 1, name: 'Work plans' })).toBeVisible();
        await expect(page.getByText('qsofa')).toHaveCount(0);
        await capture(page, 'definitions-work-plans');
    });

    test('the decision modules', async ({ page }) => {
        await page.goto('/definitions/modules');
        await expect(page.getByText('qsofa').filter({ visible: true }).first()).toBeVisible();
        await capture(page, 'definitions-modules');
    });

    test('the task definitions in one lifecycle state', async ({ page }) => {
        await page.goto('/definitions/task-definitions?lifecycle=published');
        await expect(page.getByText('wound_inspection').filter({ visible: true }).first()).toBeVisible();
        await capture(page, 'definitions-task-definitions');
    });

    test('no definition in a state', async ({ page }) => {
        await page.goto('/definitions/modules?lifecycle=rejected');
        await expect(page.getByText('No definition in this state')).toBeVisible();
        await capture(page, 'definitions-empty');
    });
});

test.describe("a definition's page", () => {
    const plan = '/definition/org.example.ward::openEHR-PROC-WORK_PLAN.sepsis_screening.v4.2.0-rc.1';
    const module = '/definition/org.example.ward::qsofa.v2.0.0';

    test('a row of the list opens its page', async ({ page }) => {
        await page.goto('/definitions/modules');
        await page.getByRole('link', { name: 'qsofa' }).filter({ visible: true }).first().click();
        await expect(page.getByRole('heading', { level: 1, name: 'qsofa' })).toBeVisible();
        await expect(page).toHaveURL(/\/definition\/org\.example\.ward::qsofa\.v2\.0\.0$/);
    });

    test("a release candidate's overview names its next step", async ({ page }) => {
        await page.goto(plan);
        await expect(page.getByRole('heading', { level: 1, name: 'Sepsis screening' })).toBeVisible();
        await expect(page.getByText('Have it signed')).toBeVisible();
        await capture(page, 'definition-work-plan');
    });

    test("a work plan's engine moves, by item", async ({ page }) => {
        await page.goto(`${plan}/automation`);
        await expect(page.getByText('Start antibiotics').filter({ visible: true }).first()).toBeVisible();
        await capture(page, 'definition-work-plan-automation');
    });

    test("a work plan's other versions and records", async ({ page }) => {
        await page.goto(`${plan}/history`);
        await expect(page.getByRole('link', { name: '4.1.0' }).filter({ visible: true }).first()).toBeVisible();
        await capture(page, 'definition-work-plan-history');
    });

    test('a version with no approval yet', async ({ page }) => {
        await page.goto(`${plan}/approvals`);
        await expect(page.getByText('No approval yet')).toBeVisible();
        await capture(page, 'definition-approvals-empty');
    });

    test("a decision module's overview", async ({ page }) => {
        await page.goto(module);
        await expect(page.getByText('Deploy it')).toBeVisible();
        await capture(page, 'definition-module');
    });

    test("a decision module's approvals and grants", async ({ page }) => {
        await page.goto(`${module}/approvals`);
        await expect(page.getByText('In force').filter({ visible: true }).first()).toBeVisible();
        await capture(page, 'definition-module-approvals');
    });

    test("a decision module's outputs and grants in force", async ({ page }) => {
        await page.goto(`${module}/automation`);
        await expect(page.getByText('qsofa_total').filter({ visible: true }).first()).toBeVisible();
        await capture(page, 'definition-module-automation');
    });

    test('a task definition and the work plans that use it', async ({ page }) => {
        await page.goto('/definition/org.example.ward::openEHR-PROC-TASK_DEFINITION.venous_blood.v1.0.0');
        await expect(page.getByRole('heading', { level: 1, name: 'Draw venous blood' })).toBeVisible();
        await expect(page.getByText('Used by')).toBeVisible();
        await capture(page, 'definition-task-definition');
    });
});
