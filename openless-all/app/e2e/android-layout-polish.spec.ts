import { settleNavigation } from './support/navigation';
import { expect, test } from '@playwright/test';

test.use({
  locale: 'zh-CN',
  reducedMotion: 'reduce',
  userAgent: 'Mozilla/5.0 (Linux; Android 15) AppleWebKit/537.36 Chrome/131.0 Mobile Safari/537.36',
});

const widths = [360, 390, 412] as const;
const pages = [
  { tab: '概览', name: 'overview' },
  { tab: '历史', name: 'history' },
  { tab: '词典', name: 'vocab' },
  { tab: '风格', name: 'style' },
] as const;

async function expectNoHorizontalOverflow(page: import('@playwright/test').Page) {
  const overflow = await page.evaluate(() => {
    const root = document.documentElement;
    const body = document.body;
    return {
      doc: root.scrollWidth - root.clientWidth,
      body: body.scrollWidth - body.clientWidth,
    };
  });
  expect(overflow.doc).toBeLessThanOrEqual(1);
  expect(overflow.body).toBeLessThanOrEqual(1);
}

for (const width of widths) {
  for (const theme of ['light', 'dark'] as const) {
    test(`Android ${width}px ${theme} keeps main pages in view without overflow`, async ({
      page,
    }) => {
      await page.emulateMedia({ colorScheme: theme, reducedMotion: 'reduce' });
      await page.setViewportSize({ width, height: 800 });
      await page.goto('/');
      await expect(page.locator('html')).toHaveAttribute('data-ol-platform', 'android');

      const navigation = page.locator('nav.ol-android-tabbar');
      await expect(navigation).toBeVisible();
      const tabButtons = navigation.getByRole('button');
      await expect(tabButtons).toHaveCount(5);
      for (const button of await tabButtons.all()) {
        const box = await button.boundingBox();
        expect(box?.height ?? 0).toBeGreaterThanOrEqual(44);
      }

      for (const item of pages) {
        await navigation.getByRole('button', { name: item.tab, exact: true }).click();
        await settleNavigation(page);
        await expectNoHorizontalOverflow(page);
        const scroller = page.locator('[data-ol-android-pages] .ol-thinscroll.ol-scroll-fade');
        expect(
          await scroller.evaluate((element) => element.scrollWidth - element.clientWidth),
        ).toBeLessThanOrEqual(1);
      }

      await navigation.getByRole('button', { name: '词典', exact: true }).click();
      const edit = page.locator('.ol-word-card-action').first();
      await expect(edit).toBeVisible();
      expect(
        await edit.evaluate((element) => getComputedStyle(element.parentElement!).opacity),
      ).toBe('1');

      await navigation.getByRole('button', { name: '设置', exact: true }).click();
      const close = page.getByRole('button', { name: '关闭', exact: true });
      await expect(close).toBeVisible();
      const closeBox = await close.boundingBox();
      expect(closeBox?.height ?? 0).toBeGreaterThanOrEqual(44);
      await expectNoHorizontalOverflow(page);
    });
  }
}

test.describe('desktop regression', () => {
  test.use({
    locale: 'zh-CN',
    userAgent:
      'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36',
  });

  test('desktop mac layout stays two-pane at 1300px', async ({ page }) => {
    await page.setViewportSize({ width: 1300, height: 835 });
    await page.goto('/?os=mac');
    await expect(page.locator('html')).toHaveAttribute('data-ol-platform', 'mac');
    await expect(page.locator('nav.ol-android-tabbar')).toHaveCount(0);
    await expect(page.getByRole('button', { name: '设置', exact: true })).toBeVisible();
    await expect(page.locator('aside.ol-sidebar-surface')).toBeVisible();
    await expectNoHorizontalOverflow(page);
  });
});
