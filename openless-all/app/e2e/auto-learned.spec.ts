import { expect, test } from '@playwright/test';

const fixture = 'http://127.0.0.1:5326/e2e/fixtures/capsule-motion.html?full&os=mac&learned';

async function showLearned(page: import('@playwright/test').Page, lifetime = 5000) {
  await page.goto(fixture);
  await page.waitForFunction(() => (window as any).fixture.hasListener('vocab:suggested'));
  await page.evaluate((lifetime) => {
    (window as any).fixture.emitTo('capsule', 'vocab:suggested', [
      {
        dictionaryId: 'entry-a',
        ruleId: 'rule-a',
        pattern: '扣得克斯',
        replacement: 'Codex',
        expiresAtMs: Date.now() + lifetime,
      },
    ]);
  }, lifetime);
}

test('learned notice counts down, retains focus, and undoes using the rule id', async ({
  page,
}, testInfo) => {
  const errors: string[] = [];
  page.on('pageerror', (error) => errors.push(error.message));
  await showLearned(page);
  const notice = page.locator('[data-auto-learned]');
  await expect(notice).toContainText('扣得克斯');
  await expect(notice).toContainText('Codex');
  const undo = notice.getByRole('button');
  await expect(undo).toContainText('5s');
  await expect(undo).toContainText('4s');
  expect(await page.evaluate(() => (window as any).fixture.noticePaints)).toEqual([['rule-a']]);
  await notice.screenshot({ path: testInfo.outputPath('auto-learned.png') });
  await page.evaluate(() => {
    const input = document.createElement('input');
    input.id = 'focus-sentinel';
    document.body.prepend(input);
    input.focus();
  });
  await undo.click();
  await expect(notice).toHaveCount(0);
  expect(await page.evaluate(() => (window as any).fixture.undoRequests)).toEqual(['rule-a']);
  await expect(page.locator('#focus-sentinel')).toBeFocused();
  expect(errors).toEqual([]);
});

test('undo failure stays retryable and new recording removes the old notice', async ({ page }) => {
  await showLearned(page, 10000);
  await page.evaluate(() => {
    (window as any).fixture.failUndo = true;
  });
  const undo = page.locator('[data-auto-learned]').getByRole('button');
  await undo.click();
  await expect(undo).toHaveAttribute('title', /重试|Try again/);
  await page.evaluate(() => {
    (window as any).fixture.failUndo = false;
  });
  await undo.click();
  await expect(page.locator('[data-auto-learned]')).toHaveCount(0);
  expect(await page.evaluate(() => (window as any).fixture.undoRequests)).toEqual([
    'rule-a',
    'rule-a',
  ]);
  await page.evaluate(() => {
    const bridge = (window as any).fixture;
    bridge.emitTo('capsule', 'vocab:suggested', [
      { ruleId: 'rule-b', pattern: '错词', replacement: '正确词', expiresAtMs: Date.now() + 5000 },
    ]);
    bridge.emitTo('capsule', 'capsule:state', {
      state: 'recording',
      sessionId: 'new-recording',
      level: 0.2,
    });
  });
  await expect(page.locator('[data-auto-learned]')).toHaveCount(0);
  await expect(page.locator('.ol-capsule-pill')).toHaveAttribute('data-recording', 'true');
});

test('the five-second deadline closes the notice without calling undo', async ({ page }) => {
  await showLearned(page);
  await expect(page.locator('[data-auto-learned]')).toBeVisible();
  await expect(page.locator('[data-auto-learned]')).toHaveCount(0, { timeout: 6500 });
  expect(await page.evaluate(() => (window as any).fixture.undoRequests)).toEqual([]);
});

test('a refused undo does not falsely dismiss an unchanged learned record', async ({ page }) => {
  await showLearned(page, 10000);
  await page.evaluate(() => {
    (window as any).fixture.refuseUndo = true;
  });
  const notice = page.locator('[data-auto-learned]');
  await notice.getByRole('button').click();
  await expect(notice).toBeVisible();
  await expect(notice.getByRole('button')).toHaveAttribute('title', /重试|Try again/);
  expect(await page.evaluate(() => (window as any).fixture.undoRequests)).toEqual(['rule-a']);
});
