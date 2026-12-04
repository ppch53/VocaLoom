import { expect, test, type Page } from '@playwright/test';
import { join } from 'node:path';

test.use({ locale: 'en-US', reducedMotion: 'reduce', colorScheme: 'light' });

async function capture(page: Page, name: string) {
  const directory = process.env.MAC_UI_SCREENSHOTS;
  if (directory) await page.screenshot({ path: join(directory, `${name}.png`) });
}

async function fits(page: Page, width: number) {
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width);
  const heading = page.getByRole('heading', { level: 1 }).last();
  await expect(heading).toBeInViewport({ ratio: 1 });
}

for (const [width, height] of [[960, 680], [760, 600], [1280, 840]]) {
  const size = `${width}x${height}`;
  test(`Mac desktop pages and settings at ${size}`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    await page.goto('/?os=mac');
    const nav = page.locator('aside nav');
    await expect(nav.getByRole('button', { name: 'Quick notes', exact: true })).toHaveCount(0);
    await fits(page, width);
    await capture(page, `${size}-overview`);
    for (const [id, name] of [
      ['history', 'History'], ['vocab', 'Dictionary'], ['style', 'Polish mode'],
      ['marketplace', 'Marketplace'], ['translation', 'Translation'],
      ['selectionAsk', 'Ask'], ['corrections', 'Corrections'],
    ]) {
      const button = nav.getByRole('button', { name, exact: true });
      if (!(await button.isVisible())) {
        await nav.getByRole('button', { name: ['style', 'marketplace'].includes(id) ? 'Style' : 'Tools', exact: true }).click();
      }
      await button.click();
      await expect(page.locator(`[data-ol-page="${id}"]`)).toHaveAttribute('data-transition-phase', 'settled');
      await fits(page, width);
      if (id === 'vocab') await expect(page.locator('.ol-word-card').first()).toBeInViewport({ ratio: 1 });
      if (id === 'marketplace') await expect(page.locator('main article').first()).toHaveCSS('opacity', '1');
      await capture(page, `${size}-${id}`);
    }
    await page.getByRole('button', { name: 'Settings', exact: true }).click();
    const settings = page.getByRole('dialog', { name: 'Settings', exact: true });
    const categories = settings.getByRole('navigation', { name: 'Settings categories' });
    for (const [id, name] of [
      ['general', /Recording & input/], ['shortcuts', /^Shortcuts$/], ['appearance', /Appearance & language/],
      ['services', /AI services & models/], ['privacy', /Permissions & data/],
      ['advanced', /Learn from corrections/i], ['about', /About & updates/],
    ] as const) {
      const category = categories.getByRole('button', { name });
      await category.click();
      await expect(category).toBeInViewport({ ratio: 1 });
      const heading = settings.getByRole('heading', { level: 2 }).first();
      await expect(heading).toBeInViewport({ ratio: 1 });
      expect(await heading.evaluate((element) => element.scrollWidth)).toBeLessThanOrEqual(
        await heading.evaluate((element) => element.clientWidth),
      );
      await capture(page, `${size}-settings-${id}`);
      if (id === 'general') await expect(settings.getByText('Remote input', { exact: true })).toHaveCount(0);
      if (id === 'services') await expect(settings.getByRole('button', { name: 'Local models', exact: true })).toHaveCount(0);
      if (id === 'advanced') {
        await expect(settings.locator('[data-ol-advanced-entry]')).toHaveCount(2);
        await expect(settings.locator('[data-ol-advanced-entry="vocabularyLearning"]')).toBeVisible();
        await expect(settings.locator('[data-ol-advanced-entry="customSyncServer"]')).toBeVisible();
      }
    }
    const search = settings.getByPlaceholder('Find a settings category…');
    for (const term of ['local', 'offline', 'remote', 'Less Computer', 'Claude', 'debug', 'Quick Note', 'Beta']) {
      await search.fill(term);
      await expect(settings.getByText(/No matching categories/)).toBeVisible();
    }
  });

  for (const theme of ['light', 'dark'] as const) {
    test(`Mac ${theme} onboarding at ${size}`, async ({ page }) => {
      await page.setViewportSize({ width, height });
      await page.emulateMedia({ colorScheme: theme });
      await page.goto('/?os=mac&onboarding=1');
      const guide = page.locator('.ol-mac-guide');
      await expect(guide.getByRole('heading', { name: 'System permissions' })).toBeVisible();
      for (const name of ['permissions', 'shortcut', 'cloud']) {
        await fits(page, width);
        const next = guide.getByRole('button', { name: name === 'cloud' ? /enter VocaLoom|Open VocaLoom/i : 'Continue', exact: name !== 'cloud' });
        await expect(next).toBeInViewport({ ratio: 1 });
        await capture(page, `${size}-onboarding-${theme}-${name}`);
        if (name !== 'cloud') await next.click();
      }
      await expect(guide.getByText(/download|OpenLess|Qwen3-ASR/i)).toHaveCount(0);
      await guide.getByRole('button', { name: 'ASR', exact: true }).click();
      const dialog = page.locator('.ol-model-setup-dialog');
      await expect(dialog).toBeVisible();
      await expect(dialog.getByText(/Qwen3-ASR|Apple Speech/i)).toHaveCount(0);
      await dialog.getByRole('button', { name: 'Close', exact: true }).click();
      await expect(dialog).not.toBeVisible();
      await guide.getByRole('button', { name: /enter VocaLoom|Open VocaLoom/i }).click();
      await expect(page.getByRole('heading', { name: "Today's overview" })).toBeVisible();
    });
  }
}
