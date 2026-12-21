// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import { expect, test } from '@playwright/test';

import { capture } from './capture';

/** The invented `ehr_id` the incidents fixture names, which no page shows. */
const FIXTURE_EHR_ID = '7d44b88c-4199-4bad-97dc-d78268e01398';

/** The query the detail fixture records. */
const FIXTURE_QUERY_ID = '0b7e5c1a-2f4d-4c8e-9a61-3d5f7e9b1c20';

/** The AQL the console screen runs. */
const QUERY =
    'SELECT c/context/start_time/value AS when FROM EHR e CONTAINS COMPOSITION c ORDER BY c/context/start_time/value DESC';

test('the overview reads the gateway', async ({ page }) => {
    await page.goto('/');
    await expect(page.getByRole('heading', { level: 1, name: 'Overview' })).toBeVisible();
    await expect(page.getByText('Node node-c', { exact: true }).first()).toBeVisible();
    await expect(page.getByText('Recent queries').first()).toBeVisible();
    await expect(page.getByText(FIXTURE_EHR_ID)).toHaveCount(0);
    await capture(page, 'overview');
});

test('the query log lists the recorded queries', async ({ page }) => {
    await page.goto('/queries');
    await expect(page.getByRole('heading', { level: 1, name: 'Query log' })).toBeVisible();
    await expect(page.getByText('org.example::blood_pressure_latest').first()).toBeVisible();
    await capture(page, 'query-log');
});

test('a query record shows each node', async ({ page }) => {
    await page.goto(`/queries/${FIXTURE_QUERY_ID}`);
    await expect(page.getByRole('heading', { level: 1, name: FIXTURE_QUERY_ID })).toBeVisible();
    await expect(page.getByText('Answers by node').first()).toBeVisible();
    await capture(page, 'query-detail');
});

test('the stored-query registry lists each stored query', async ({ page }) => {
    await page.goto('/stored-queries');
    await expect(page.getByRole('heading', { level: 1, name: 'Stored queries' })).toBeVisible();
    await expect(page.getByText('org.example::vital_signs').first()).toBeVisible();
    await capture(page, 'stored-queries');
});

test("a stored query shows its AQL, its versions and each member's copy", async ({ page }) => {
    await page.goto('/stored-queries/org.example::vital_signs');
    await expect(page.getByRole('heading', { level: 1, name: 'org.example::vital_signs' })).toBeVisible();
    await expect(page.getByText('node-c-pub').first()).toBeVisible();
    await capture(page, 'stored-query');
});

test('the form for a new version names the newest one', async ({ page }) => {
    await page.goto('/stored-queries/new?name=org.example%3A%3Avital_signs');
    await expect(page.getByRole('heading', { level: 1, name: 'New stored query version' })).toBeVisible();
    await expect(page.locator('#stored-version')).toHaveValue('1.3.0');
    await capture(page, 'stored-query-new');
});

test('the query console runs a query and shows each node', async ({ page }) => {
    await page.goto('/queries/run');
    await expect(page.getByRole('heading', { level: 1, name: 'Query console' })).toBeVisible();
    await page.locator('#query-aql').fill(QUERY);
    await page.getByRole('button', { name: 'Run', exact: true }).click();
    await expect(page.getByRole('heading', { name: 'Answer' })).toBeVisible();
    await expect(page.getByText('node-c-pub').first()).toBeVisible();
    expect(page.url()).not.toContain('SELECT');
    await capture(page, 'query-console');
});

test('the organisations list each organisation with its state', async ({ page }) => {
    await page.goto('/organisations');
    await expect(page.getByRole('heading', { level: 1, name: 'Organisations' })).toBeVisible();
    await expect(page.getByText('Example Clinic B').first()).toBeVisible();
    await capture(page, 'organisations');
});

test('an organisation shows its answer times and its nodes', async ({ page }) => {
    await page.goto('/organisations/org-b');
    await expect(page.getByRole('heading', { level: 1, name: 'Example Clinic B' })).toBeVisible();
    await expect(page.getByText('node-c').first()).toBeVisible();
    await capture(page, 'organisation');
});

test('all nodes list the worst first', async ({ page }) => {
    await page.goto('/nodes');
    await expect(page.getByRole('heading', { level: 1, name: 'All nodes' })).toBeVisible();
    await expect(page.getByRole('row').nth(1)).toContainText('node-c');
    await capture(page, 'nodes');
});

test('a node that does not answer says since when', async ({ page }) => {
    await page.goto('/nodes/node-c');
    await expect(page.getByRole('heading', { level: 1, name: 'node-c' })).toBeVisible();
    await expect(page.getByText('Queries leave this node out').first()).toBeVisible();
    await capture(page, 'node');
});

test('Probe now answers in a toast', async ({ page }) => {
    await page.goto('/nodes/node-c');
    await page.getByRole('button', { name: 'Probe now' }).click();
    await expect(page.getByText('node-c answered in 640 ms.')).toBeVisible();
    await capture(page, 'node-probed', { fullPage: false });
});

test('the organisations name who owns each and the one waiting to apply', async ({ page }) => {
    await page.goto('/organisations');
    await expect(page.getByRole('heading', { level: 1, name: 'Organisations' })).toBeVisible();
    await expect(page.getByText('Example Practice D').first()).toBeVisible();
    await expect(page.getByText('Waiting to apply').first()).toBeVisible();
    await expect(page.getByText('Registry file').first()).toBeVisible();
});

test('an organisation is added in steps and saved as a revision', async ({ page }) => {
    await page.goto('/organisations/new');
    await expect(page.getByRole('heading', { level: 1, name: 'Add organisation' })).toBeVisible();
    await capture(page, 'organisation-new');
    await page.locator('#member-organisation').fill('org-e');
    await page.locator('#member-organisation-name').fill('Example Hospice E');
    await page.getByRole('button', { name: 'Next' }).click();
    await page.locator('#member-node').fill('node-e');
    await page.locator('#member-system-id').fill('cdr-e.example.org');
    await page.getByRole('button', { name: 'Next' }).click();
    await page.locator('#member-endpoint').fill('node-e-pub');
    await page.locator('#member-url').fill('https://cdr-e.example.org/openehr/v1');
    await page.getByRole('button', { name: 'Next' }).click();
    await expect(page.getByText('Saved as revision 5 on base revision 4.', { exact: false })).toBeVisible();
    await page.locator('#member-reason').fill('A new member');
    await capture(page, 'organisation-new-review');
    await page.getByRole('button', { name: 'Save as revision' }).click();
    await expect(page).toHaveURL(/\/organisations$/);
    await expect(page.getByText('Saved as revision 5.', { exact: false })).toBeVisible();
});

test('an organisation the console owns is edited in a sheet', async ({ page }) => {
    await page.goto('/organisations/org-b?edit=1');
    await expect(page.getByRole('dialog')).toBeVisible();
    await expect(page.locator('#edit-organisation-name')).toHaveValue('Example Clinic B');
    await capture(page, 'organisation-edit', { fullPage: false });
});

test('removing an organisation asks for its id and a reason', async ({ page }) => {
    await page.goto('/organisations/org-b?remove=1');
    await expect(page.getByRole('alertdialog')).toBeVisible();
    await capture(page, 'organisation-remove', { fullPage: false });
});

test("an organisation's endpoints name how the gateway signs in to each", async ({ page }) => {
    await page.goto('/organisations/org-b?tab=endpoints');
    await expect(page.getByRole('button', { name: 'OAuth 2.0, Credentials of node-b-pub' })).toBeVisible();
    await expect(page.getByRole('button', { name: 'Not set, Credentials of node-c-pub' })).toBeVisible();
    await capture(page, 'organisation-endpoints');
});

test("an endpoint's credentials are set in a sheet and saved as a revision", async ({ page }) => {
    await page.goto('/organisations/org-b?tab=endpoints&credentials=node-b-pub');
    await expect(page.getByRole('dialog')).toBeVisible();
    await expect(page.locator('#credentials-client-id')).toHaveValue('ferrotask-gateway');
    await capture(page, 'credentials-sheet', { fullPage: false });
    await page.getByRole('radio', { name: 'Set a value' }).click();
    await page.getByLabel('New value').fill('synthetic-client-secret');
    await page.locator('#credentials-reason').fill('Rotate the client');
    await capture(page, 'credentials-sheet-value', { fullPage: false });
    await page.getByRole('button', { name: 'Save as revision' }).click();
    await expect(page.getByText('Saved as revision 5.', { exact: false })).toBeVisible();
    await expect(page.getByText('synthetic-client-secret')).toHaveCount(0);
});

test('credentials the configuration file provides are read-only', async ({ page }) => {
    await page.goto('/nodes/node-a?credentials=node-a-pub');
    await expect(page.getByText('The configuration file provides these credentials.', { exact: false })).toBeVisible();
    await expect(page.getByRole('button', { name: 'Save as revision' })).toHaveCount(0);
    await expect(page.locator('[data-slot="sheet-footer"]').getByRole('button', { name: 'Close' })).toBeVisible();
    await capture(page, 'credentials-file', { fullPage: false });
});

test("an organisation's routing lists each creating system that routes to its nodes", async ({ page }) => {
    await page.goto('/organisations/org-b?tab=routing');
    await expect(page.getByText('his-b.example.org')).toBeVisible();
    await expect(page.getByText('retired-b.example.org')).toHaveCount(0);
    await capture(page, 'organisation-routing');
});

test('an organisation the registry file provides is read-only', async ({ page }) => {
    await page.goto('/organisations/org-a');
    await expect(page.getByText('Provided by the registry file.', { exact: false })).toBeVisible();
    await expect(page.getByRole('button', { name: 'Edit' })).toHaveCount(0);
});

test('a node the console owns can stop being asked', async ({ page }) => {
    await page.goto('/nodes/node-b');
    await expect(page.getByRole('link', { name: 'Affected queries' })).toHaveAttribute('href', '/queries?node=node-b');
    await page.getByRole('switch', { name: 'Ask this node' }).click();
    await expect(page.getByRole('alertdialog')).toBeVisible();
    await capture(page, 'node-ask', { fullPage: false });
});

test('the integrity page lists the open and the resolved incidents', async ({ page }) => {
    await page.goto('/integrity');
    await expect(page.getByRole('heading', { level: 1, name: 'Integrity' })).toBeVisible();
    await expect(page.getByText('Two nodes claim one EHR id').first()).toBeVisible();
    await expect(page.getByText('Cleared by operator-sam')).toBeVisible();
    await expect(page.getByText(FIXTURE_EHR_ID)).toHaveCount(0);
    await capture(page, 'integrity');
});

test('clearing an incident asks for a reason and says what the replica forgot', async ({ page }) => {
    await page.goto('/integrity?clear=3');
    await expect(page.getByRole('alertdialog')).toBeVisible();
    await page.locator('#clear-incident-reason').fill('node-b reissued its copy');
    await capture(page, 'integrity-clear', { fullPage: false });
    await page.getByRole('button', { name: 'Clear incident' }).click();
    await expect(page.getByText('Incident 3 is cleared', { exact: false })).toBeVisible();
    await expect(page.getByText(FIXTURE_EHR_ID)).toHaveCount(0);
});

test('the overview links an open incident to the integrity page', async ({ page }) => {
    await page.goto('/');
    await page
        .getByRole('link', { name: /Two nodes claim one EHR id/ })
        .first()
        .click();
    await expect(page).toHaveURL(/\/integrity$/);
});

test('the services list each service the gateway asks with its state', async ({ page }) => {
    await page.goto('/services');
    await expect(page.getByRole('heading', { level: 1, name: 'Services' })).toBeVisible();
    await expect(page.getByRole('link', { name: 'Care services directory' })).toBeVisible();
    await expect(page.getByText('node-a-pub')).toHaveCount(0);
    await capture(page, 'services');
});

test('the topology draws the gateway, its services and every node', async ({ page }) => {
    await page.goto('/topology');
    await expect(page.getByRole('heading', { level: 1, name: 'Topology' })).toBeVisible();
    await expect(page.getByRole('complementary', { name: 'example-federation' })).toBeVisible();
    await expect(page.getByText('node-c').filter({ visible: true }).first()).toBeVisible();
    await capture(page, 'topology');
});

test('picking a node in the topology opens its facts and its page', async ({ page }) => {
    await page.goto('/topology');
    await page
        .locator('.react-flow__node')
        .filter({ hasText: 'node-c' })
        .or(page.getByRole('treeitem', { name: /node-c/ }))
        .filter({ visible: true })
        .first()
        .click();
    const inspector = page.getByRole('complementary', { name: 'node-c' });
    await expect(inspector).toBeVisible();
    await expect(inspector.getByText('Unreachable')).toBeVisible();
    await expect(inspector.getByRole('link', { name: 'Open' })).toHaveAttribute('href', '/nodes/node-c');
});

test('a degraded service names its fault', async ({ page }) => {
    await page.goto('/services');
    await page.getByRole('link', { name: 'Audit read-back' }).click();
    await expect(page.getByRole('heading', { level: 1, name: 'Audit read-back' })).toBeVisible();
    await expect(page.getByText('The repository could not be reached for the read-back.').first()).toBeVisible();
    await capture(page, 'service');
});

test('a service the gateway does not report is not found', async ({ page }) => {
    await page.goto('/services/mailer');
    await expect(page.getByText('The gateway reports no such service')).toBeVisible();
});

test('the consent page lists the decisions and what callers learn', async ({ page }) => {
    await page.goto('/consent');
    await expect(page.getByRole('heading', { level: 1, name: 'Consent' })).toBeVisible();
    await expect(page.getByText('1,467 decisions today')).toBeVisible();
    await expect(page.getByText('Refused: every node denied').first()).toBeVisible();
    await expect(page.getByText('ETREAT, BTG')).toBeVisible();
    await expect(page.getByText("A change needs a second operator's approval.")).toBeVisible();
    await capture(page, 'consent');
});

test('settings draws the running configuration by section and saves a change', async ({ page }) => {
    await page.goto('/settings');
    await expect(page.getByRole('heading', { level: 1, name: 'Settings' })).toBeVisible();
    await expect(page.getByRole('heading', { level: 2, name: 'Federation' })).toBeVisible();
    await expect(page.getByLabel('Per-node timeout')).toHaveValue('4s');
    await capture(page, 'settings');
    await page.getByRole('tab', { name: 'Stored queries' }).click();
    await expect(page.getByText('Set, read from /run/secrets/store-url')).toBeVisible();
    await page.getByRole('tab', { name: 'Federation' }).click();
    await page.getByLabel('Per-node timeout').fill('5s');
    await expect(page.getByText('1 change')).toBeVisible();
    await page.getByLabel('Reason').fill('Slower nodes');
    await page.getByRole('button', { name: 'Save as revision' }).click();
    await expect(page.getByText('Saved as revision').first()).toBeVisible();
});

test('the consent page links to its settings', async ({ page }) => {
    await page.goto('/consent');
    await page.getByRole('link', { name: 'Change in Settings' }).click();
    await expect(page.getByRole('heading', { level: 2, name: 'Consent' })).toBeVisible();
});

test('revisions draws where the configuration stands, its history and the newest revision', async ({ page }) => {
    await page.goto('/revisions');
    await expect(page.getByRole('heading', { level: 1, name: 'Revisions' })).toBeVisible();
    await expect(page.getByText('Revision 5 is saved and not applied')).toBeVisible();
    await expect(page.getByRole('heading', { level: 2, name: 'Revision 5 against 4' })).toBeVisible();
    await expect(page.getByText('+ consent.opt_out_default = false')).toBeVisible();
    await capture(page, 'revisions');
    await page.getByRole('button', { name: 'Approve' }).click();
    await expect(page.getByText('Your approval is recorded.')).toBeVisible();
});

test('the revisions history fits the screen, its row menu included', async ({ page }) => {
    await page.goto('/revisions');
    const table = page.getByRole('table');
    await expect(table).toBeVisible();
    const width = page.viewportSize()?.width ?? 0;
    const menu = table.getByRole('row').nth(1).getByRole('button').last();
    const box = await menu.boundingBox();
    expect(box, 'the row menu is drawn').not.toBeNull();
    expect((box?.x ?? width) + (box?.width ?? 0)).toBeLessThanOrEqual(width);
    expect(await table.evaluate((node) => node.scrollWidth <= (node.parentElement?.clientWidth ?? 0))).toBe(true);
});

test('a TOML file is imported as a revision', async ({ page }) => {
    await page.goto('/revisions');
    await page.getByRole('button', { name: 'Import' }).click();
    await expect(page.getByRole('dialog')).toBeVisible();
    await page.getByLabel('TOML file').setInputFiles({
        name: 'policy.toml',
        mimeType: 'application/toml',
        buffer: Buffer.from('[consent]\nemergency = "pass-to-node"\n'),
    });
    await page.getByLabel('Reason').fill('Consent rules from the policy file');
    await capture(page, 'revisions-import', { fullPage: false });
    await page.getByRole('button', { name: 'Save as revision' }).click();
    await expect(page).toHaveURL(/\/revisions\?revision=6$/);
    await expect(page.getByText('The file is saved as a revision.').first()).toBeVisible();
});

test('resources lists who owns each resource', async ({ page }) => {
    await page.goto('/resources');
    await expect(page.getByRole('heading', { level: 1, name: 'Resources and owners' })).toBeVisible();
    await expect(page.getByRole('link', { name: 'org-a / node-a' })).toBeVisible();
    await capture(page, 'resources');
});

test('the audit trail lists the records the gateway reads back', async ({ page }) => {
    await page.goto('/audit');
    await expect(page.getByRole('heading', { level: 1, name: 'Audit trail' })).toBeVisible();
    await expect(page.getByText('Revision 42 approved')).toBeVisible();
    await expect(page.getByText('1 to 9 of 4,512')).toBeVisible();
    await expect(page.getByRole('link', { name: 'Export' })).toBeVisible();
    await capture(page, 'audit');
});

test('a record of the audit trail opens its sheet from the address', async ({ page }) => {
    await page.goto('/audit');
    await page.getByRole('link', { name: 'AR-5591-0213' }).click();
    await expect(page).toHaveURL(/\/audit\?record=AR-5591-0213$/);
    await expect(page.getByRole('dialog')).toBeVisible();
    await expect(page.getByText('Federated query by ward-portal')).toBeVisible();
    await expect(page.getByText('org.example::vital_signs 1.2.0')).toBeVisible();
    await capture(page, 'audit-record', { fullPage: false });
    await page.getByRole('link', { name: 'Open the query' }).click();
    await expect(page.getByRole('heading', { level: 1, name: FIXTURE_QUERY_ID })).toBeVisible();
});

test('the query log of one node names its filter', async ({ page }) => {
    await page.goto('/queries?node=node-c');
    await expect(page.getByRole('button', { name: 'Node node-c' })).toBeVisible();
});

test('the preferences page', async ({ page }) => {
    await page.goto('/preferences');
    await expect(page.getByRole('heading', { level: 1, name: 'Preferences' })).toBeVisible();
    await capture(page, 'preferences');
});

test('the help page states the build and the gateway', async ({ page }) => {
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

test('certificates and trust lists the certificates, issuers and keys', async ({ page }) => {
    await page.goto('/trust');
    await expect(page.getByRole('heading', { level: 1, name: 'Certificates and trust' })).toBeVisible();
    await expect(page.getByText('https://ncp.example.net')).toBeVisible();
    await expect(page.getByText('gateway-2026-12-pq')).toBeVisible();
    await capture(page, 'trust');
});

test('the self-description draws the OPTIONS document by section', async ({ page }) => {
    await page.goto('/self-description');
    await expect(page.getByRole('heading', { level: 1, name: 'Self-description' })).toBeVisible();
    await expect(page.getByText('example-federation')).toBeVisible();
    await capture(page, 'self-description');
});
