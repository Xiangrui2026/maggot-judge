// Read-only smoke test. Never submits forms, logs secrets or prints login URLs.
import assert from 'node:assert/strict';
import { chromium } from '@playwright/test';

const origin = 'https://judge.shitpool.click';
const browser = await chromium.launch({ channel: process.platform === 'win32' ? 'chrome' : undefined });
try {
  const page = await browser.newPage({ baseURL: origin, viewport: { width: 1440, height: 960 } });
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.name));
  page.on('console', (m) => {
    if (m.type() === 'error' && m.text().includes('Content Security Policy')) errors.push('CSP');
  });
  const index = await page.goto('/');
  assert.equal(index.status(), 200);
  assert.ok(index.headers()['content-security-policy']);
  await page.getByRole('heading', { name: '考试大厅' }).waitFor();
  await page.locator('section.empty, .tiles').first().waitFor();
  assert.equal(await page.locator('.top-inner').evaluate((el) => getComputedStyle(el).display), 'flex');
  assert.equal(await page.locator('.hero-art').evaluate((el) => getComputedStyle(el).position), 'absolute');
  for (const width of [1440, 390, 320]) {
    await page.setViewportSize({ width, height: 900 });
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth);
    console.log(width, 'overflow', overflow);
    assert.ok(overflow <= 1);
    if (width !== 320)
      await page.screenshot({
        path: '.local/public-' + width + '.png',
        fullPage: true,
        animations: 'disabled',
      });
  }
  for (const [path, expected] of Object.entries({
    '/api/health': 200,
    '/api/me': 200,
    '/api/exams': 200,
    '/api/admin/models': 401,
    '/api/admin/analysis-prompt': 401,
    '/api/exams/unavailable/figures/unavailable': 401,
    '/api/exams/unavailable/pages/1': 401,
    '/api/exams/unavailable/results': 401,
    '/api/exams/unavailable/progress': 401,
    '/api/bank': 401,
    '/api/shiku': 401,
  })) {
    const res = await page.evaluate(async (path) => {
      const response = await fetch(path);
      return {
        status: response.status,
        body: ['/api/me', '/api/health'].includes(path) ? await response.json() : null,
      };
    }, path);
    console.log(path, res.status);
    assert.equal(res.status, expected);
    if (path === '/api/me') {
      assert.equal(res.body.dev, false);
      assert.equal(res.body.user, null);
    }
    if (path === '/api/health') assert.equal(res.body.ok, true);
  }
  await page.goto('/history');
  await page.getByText('登录后查看我的考试').waitFor();
  assert.deepEqual(errors, []);
  const dest = page.waitForURL((u) => u.host === 'iam.shitpool.click');
  await page.getByRole('link', { name: '登录 Maggot IAM' }).click();
  await dest;
  await page.locator('input[type=password]').first().waitFor({ timeout: 15000 });
  console.log('Public UI, SPA and IAM sign-in page OK');
} finally {
  await browser.close();
}
