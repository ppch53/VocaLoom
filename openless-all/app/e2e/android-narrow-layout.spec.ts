import { expect, test } from '@playwright/test';

test.use({
  locale: 'en-US',
  reducedMotion: 'reduce',
  userAgent: 'Mozilla/5.0 (Linux; Android 15) AppleWebKit/537.36 Chrome/131.0 Mobile Safari/537.36',
});

for (const width of [360, 390, 412]) {
  test(`Android at ${width}px keeps dictionary entries and settings categories in view`, async ({
    page,
  }) => {
    await page.setViewportSize({ width, height: 800 });
    await page.goto('/');
    const navigation = page.locator('nav');
    await navigation.getByRole('button', { name: 'Dictionary', exact: true }).click();

    const firstWord = page.locator('.ol-word-card').first();
    const list = firstWord.locator('xpath=../..');
    const quickAdd = page.getByRole('textbox', { name: 'New Word', exact: true });
    await expect(firstWord).toBeInViewport({ ratio: 1 });
    expect(await list.evaluate((element) => element.scrollHeight - element.clientHeight)).toBe(0);
    expect((await firstWord.boundingBox())!.y).toBeGreaterThan(
      await quickAdd.evaluate((element) => element.getBoundingClientRect().bottom),
    );

    const filters = page.getByRole('tablist', { name: 'Dictionary' });
    await expect(filters.getByRole('tab')).toHaveCount(3);
    for (const filter of await filters.getByRole('tab').all()) {
      await expect(filter).toBeInViewport({ ratio: 1 });
    }
    expect(await filters.evaluate((element) => element.scrollWidth - element.clientWidth)).toBe(0);
    await filters.getByRole('tab', { name: 'Manually Added' }).click();
    await expect(firstWord).toBeInViewport({ ratio: 1 });

    await navigation.getByRole('button', { name: 'Settings', exact: true }).click();
    const categories = page.getByRole('navigation', { name: 'Settings categories' });
    await expect(categories.getByRole('button', { name: 'AI services' })).toBeInViewport({ ratio: 1 });
    expect(await categories.evaluate((element) => element.scrollWidth - element.clientWidth)).toBe(0);
  });
}
