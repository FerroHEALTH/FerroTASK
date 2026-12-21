// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import AxeBuilder from '@axe-core/playwright';
import { expect, test, type Page } from '@playwright/test';

/**
 * Saves the page as `screens/<project>/<name>.png` and holds it to WCAG 2.2 AA. An open menu is
 * captured in the viewport: a full-page capture resizes the page, which closes it.
 *
 * A full-page capture of a page taller than the screen that shows the sticky phone action bar
 * first sets the viewport to the page's height, so the bar draws after the last card.
 */
export async function capture(page: Page, name: string, { fullPage = true }: { fullPage?: boolean } = {}) {
    await page.waitForLoadState('networkidle');
    const path = `screens/${test.info().project.name}/${name}.png`;
    const screen = page.viewportSize();
    const height = await page.evaluate(() => document.documentElement.scrollHeight);
    const bar = await page.locator('[data-slot="page-actions"]').first().isVisible();
    if (fullPage && screen && bar && height > screen.height) {
        await page.setViewportSize({ width: screen.width, height });
        await page.screenshot({ path });
        await page.setViewportSize(screen);
    } else {
        await page.screenshot({ path, fullPage });
    }
    const axe = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21aa', 'wcag22aa']).analyze();
    expect(axe.violations, `axe on ${name}`).toEqual([]);
}
