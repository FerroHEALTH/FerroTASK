// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import AxeBuilder from '@axe-core/playwright';
import { expect, test, type Page } from '@playwright/test';

/** Waits until no menu, dialog or sheet is opening or closing and nothing that ends is still moving. */
async function settled(page: Page) {
    await expect
        .poll(() =>
            page.evaluate(
                () =>
                    document.querySelector('[data-starting-style], [data-ending-style]') === null &&
                    document
                        .getAnimations()
                        .every(
                            (one) =>
                                one.playState !== 'running' || one.effect?.getComputedTiming().endTime === Infinity,
                        ),
            ),
        )
        .toBe(true);
}

/**
 * Saves the page as `screens/<project>/<name>.png` and holds it to WCAG 2.2 AA. An open menu is
 * captured in the viewport: a full-page capture resizes the page, which closes it.
 *
 * A full-page capture of a page taller than the screen that shows the sticky phone action bar
 * first sets the viewport to the page's height, so the bar draws after the last card. It waits until
 * nothing moves, so a sheet is never captured, or read by axe, while it fades in.
 */
export async function capture(page: Page, name: string, { fullPage = true }: { fullPage?: boolean } = {}) {
    await page.waitForLoadState('networkidle');
    await settled(page);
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
