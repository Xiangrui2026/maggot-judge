import { test, expect, Page } from '@playwright/test';
function pdf(name: string, art = false) {
  let s = '%PDF-1.4\n';
  const offsets: number[] = [];
  const stream =
    'BT /F1 24 Tf 40 670 Td (Exam sheet 1) Tj ET' +
    (art
      ? ' 0.07 0.18 0.58 RG 2 w 94 490 113 113 re S 310 490 m 370 610 l 430 490 l h S 0 0 0 RG 1 w 66 282 320 96 re S 225 282 m 225 378 l S 66 330 m 386 330 l S'
      : '');
  const objs = [
    '<< /Type /Catalog /Pages 2 0 R >>',
    '<< /Type /Pages /Count 1 /Kids [3 0 R] >>',
    '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>',
    '<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>',
    '<< /Length ' + stream.length + ' >>\nstream\n' + stream + '\nendstream',
  ];
  objs.forEach((o, i) => {
    offsets.push(s.length);
    s += i + 1 + ' 0 obj\n' + o + '\nendobj\n';
  });
  const start = s.length;
  s +=
    'xref\n0 6\n0000000000 65535 f \n' +
    offsets.map((n) => String(n).padStart(10, '0') + ' 00000 n \n').join('') +
    'trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n' +
    start +
    '\n%%EOF\n';
  return { name, mimeType: 'application/pdf', buffer: Buffer.from(s) };
}
const shot = async (p: Page, name: string) =>
  p.screenshot({ path: test.info().outputPath(name + '.png'), fullPage: true, animations: 'disabled' });
async function login(p: Page, as: string) {
  await p.goto('/api/login?as_user=' + as);
  await expect(p.locator('h1')).toHaveText('考试大厅');
}
async function editRich(p: Page, label: string, value: string, markdown = false) {
  await p
    .getByRole('button', { name: '编辑' + label, exact: true })
    .last()
    .click();
  const modal = p.locator('.rich-dialog');
  const editor = modal.locator('[contenteditable=true]');
  await expect(editor).toBeVisible();
  if (markdown) {
    await modal.getByRole('button', { name: 'Markdown' }).click();
    await modal.getByLabel('Markdown 源码').fill(value);
  } else {
    await editor.fill(value);
  }
  await modal.getByText('应用修改').click();
  await expect(modal).toHaveCount(0);
}
async function download(p: Page, file: string) {
  const ready = p.waitForEvent('download', { timeout: 90000 });
  await p.getByRole('button', { name: '下载 PDF 报告' }).click();
  const dl = await ready;
  expect(dl.suggestedFilename()).toContain('-个人成绩报告.pdf');
  await dl.saveAs(test.info().outputPath(file + '.pdf'));
  const doc = await (
    await import('pdf-lib')
  ).PDFDocument.load(
    await (await import('node:fs/promises')).readFile(test.info().outputPath(file + '.pdf'))
  );
  expect(doc.getPageCount()).toBeGreaterThanOrEqual(2);
  expect(doc.getTitle()).toContain('个人成绩报告');
}
async function width(p: Page) {
  expect(
    await p.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)
  ).toBeLessThanOrEqual(1);
}
test('public hall and mobile sign-in', async ({ page }) => {
  page.on('response', (r) => {
    if (r.url().includes('/api/')) console.log(r.status(), r.url().split('?')[0]);
  });
  const errors: string[] = [];
  page.on('pageerror', (e) => {
    errors.push(e.message);
    console.log(e.message);
  });
  page.on('console', (m) => {
    if (m.type() === 'error') errors.push(m.text().slice(0, 300));
  });
  await page.goto('/');
  await expect(page.locator('h1')).toHaveText('考试大厅');
  await expect(page.locator('section.empty, .tiles').first()).toBeVisible();
  await expect(page.locator('.top-inner')).toHaveCSS('display', 'flex');
  await expect(page.locator('.hero-art')).toHaveCSS('position', 'absolute');
  await expect(page.locator('.hero-actions a')).toHaveCSS('background-color', 'rgb(34, 97, 233)');
  await shot(page, 'hall');
  await page.setViewportSize({ width: 390, height: 844 });
  await width(page);
  await shot(page, 'phone');
  await page.getByRole('link', { name: '我的考试' }).click();
  await expect(page.getByText('登录后查看我的考试')).toBeVisible();
  expect(errors).toEqual([]);
});
test('publish, sit, upload, recalculate, correct, release, and import', async ({ browser, page }) => {
  const errors: string[] = [];
  page.on('pageerror', (e) => {
    errors.push(e.message);
    console.log(e.message);
  });
  const name = '化学竞赛综合测验 ' + Date.now().toString().slice(-5);
  await login(page, 'teacher');
  await page.getByRole('link', { name: '创建考试' }).click();
  await page.locator('#title').fill(name);
  await page.locator('#desc').fill('本场考试包含客观题和主观题，请准备一份 PDF 答题纸。');
  await editRich(
    page,
    '逐题评分说明（Markdown）',
    '## 分值\n- 单选 10 分，多选 20 分，判断 10 分，主观题 60 分。',
    true
  );
  await editRich(page, '总分折算规则（Markdown，可选）', '原始分除以二，保留两位小数。', true);
  await page.locator('label.row input').first().fill('50');
  await page.locator('label.row input').first().press('Tab');
  await page.locator('.rule-line').filter({ hasText: '公布榜单' }).locator('button').click();
  await page.locator('.rule-line').filter({ hasText: '出分时立即开放' }).locator('button').click();
  const files = page.locator('input[type=file]');
  await files.nth(0).setInputFiles(pdf('原卷.pdf'));
  await files.nth(1).setInputFiles(pdf('答案.pdf'));
  await expect(page.getByText('原卷.pdf')).toBeVisible();
  await shot(page, 'new');
  await page.getByText('创建并解析').click();
  await expect(page.getByText('分享考试')).toBeVisible({ timeout: 30000 });
  await page.getByText('分享考试').click();
  const link = await page.getByLabel('考试链接').inputValue();
  await page.keyboard.press('Escape');
  const manage = page.url();
  const student = await browser.newPage({ viewport: { width: 1440, height: 920 } });
  student.on('pageerror', (e) => {
    errors.push(e.message);
    console.log(e.message);
  });
  await login(student, 'student');
  await student.goto(link);
  await student.getByText('开始考试', { exact: true }).click();
  await student.getByText('开始计时', { exact: true }).click();
  await expect(student.locator('.question')).toHaveCount(4);
  await student.getByLabel('第1题 B', { exact: true }).click();
  await student.getByLabel('第2题 A', { exact: true }).click();
  await student.getByLabel('第2题 C', { exact: true }).click();
  await student.getByLabel('第3题 A', { exact: true }).click();
  await expect(student.locator('.saved')).toHaveText('已保存');
  await shot(student, 'answer');
  await student.getByText('暂停', { exact: true }).click();
  await expect(student.getByText('考试已暂停')).toBeVisible();
  await student.getByText('继续考试', { exact: true }).click();
  await expect(student.getByLabel('第1题 B', { exact: true })).toHaveAttribute('aria-pressed', 'true');
  await student.getByText('预览', { exact: true }).click();
  await expect(student.locator('canvas')).toBeVisible();
  await student.keyboard.press('Escape');
  await student.setViewportSize({ width: 390, height: 844 });
  await width(student);
  await shot(student, 'answer-phone');
  await student.locator('.card-toggle').click();
  await expect(student.locator('.answer-card')).toBeVisible();
  await student.getByLabel('关闭答题卡').click();
  await student.locator('input[type=file]').first().setInputFiles(pdf('作答.pdf'));
  await expect(student.getByText('已上传，点击可替换')).toBeVisible();
  await student.locator('.sitbar').getByText('交卷', { exact: true }).click();
  await student.getByText('确认交卷', { exact: true }).click();
  await expect(student.getByText('答卷已提交')).toBeVisible();
  await page.goto(manage);
  await expect(page.getByRole('link', { name: '复核', exact: true })).toBeVisible({ timeout: 32000 });
  await page.getByRole('link', { name: '复核', exact: true }).click();
  await expect(page.locator('.review-grid canvas')).toBeVisible();
  await shot(page, 'review');
  const grade = page.locator('nz-input-number input').last();
  await grade.fill('50');
  await grade.press('Tab');
  await editRich(page, '学生可见评语', '实验设计合理，需补充实验结论。');
  await expect(page.locator('.editor-footer')).toContainText('折算分 45');
  await page.getByText('确认并登记成绩').click();
  await page.locator('.ant-modal-footer .ant-btn-primary').click();
  await expect(student.locator('.stats')).toContainText('45');
  await expect(student.getByText('实验设计合理，需补充实验结论。')).toBeVisible();
  await expect(student.locator('.report')).toHaveCount(4);
  await width(student);
  await shot(student, 'results');
  await download(student, 'personal');
  await page.getByText('成绩排名', { exact: true }).click();
  await expect(page.locator('tbody')).toContainText('student');
  await page.getByText('查看答卷', { exact: true }).click();
  await page.locator('nz-input-number input').last().fill('60');
  await page.locator('nz-input-number input').last().press('Tab');
  await expect(page.locator('.editor-footer')).toContainText('折算分 50');
  await page.getByText('确认并登记成绩').click();
  await page.locator('.ant-modal-footer .ant-btn-primary').click();
  await page.getByText('批量上传答卷', { exact: true }).click();
  await page.locator('.ant-modal input[type=file]').setInputFiles([pdf('other.pdf'), pdf('student.pdf')]);
  await expect(page.locator('.batch-row')).toHaveCount(2);
  await page
    .locator('.ant-modal')
    .getByText(/上传并阅卷/)
    .click();
  await page.locator('.ant-modal-footer .ant-btn-primary').last().click();
  await expect(page.getByText('已排队', { exact: true })).toBeVisible();
  await expect(page.getByText(/已有答卷，不会覆盖/)).toBeVisible();
  await student.reload();
  await expect(student.locator('.stats')).toContainText('50 / 50');
  expect(errors).toEqual([]);
  await student.close();
});
test('admin config hides saved keys from browser responses', async ({ page }) => {
  await login(page, 'admin');
  await page.getByText('模型管理').first().click();
  await expect(page.getByText('添加模型', { exact: true })).toBeVisible();
  await page.getByText('添加模型', { exact: true }).click();
  const secret = 'local-' + Date.now();
  await page.getByPlaceholder('服务商提供的模型标识').fill('demo-' + Date.now());
  await page.getByPlaceholder('输入新密钥').fill(secret);
  await page.getByText('加密保存', { exact: true }).click();
  await expect(page.getByText('已配置', { exact: true }).first()).toBeVisible();
  const res = await page.request.get('/api/admin/models');
  expect(await res.text()).not.toContain(secret);
  await shot(page, 'admin');
});
test('admin controls the versioned system prompt and isolated custom providers', async ({ page }) => {
  await login(page, 'admin');
  await page.goto('/admin');
  const prompt = page.getByLabel('试卷解析系统提示词');
  await expect(prompt).toHaveValue(/保留配图/);
  await prompt.fill('试题卷按从左到右的顺序识别，并检查图表。');
  await page.getByText('保存提示词').click();
  await expect(page.getByText(/版本 1 ·/)).toBeVisible();
  await page.reload();
  await expect(prompt).toHaveValue(/从左到右/);
  await page.getByText('恢复默认').click();
  await page.locator('.ant-popover-buttons .ant-btn-primary').click();
  await expect(prompt).toHaveValue(/保留配图/);
  await page.getByText('添加模型', { exact: true }).click();
  await page.locator('.ant-modal nz-select').first().click();
  await page.locator('nz-option-item').filter({ hasText: '自定义 OpenAI' }).click();
  await page.getByPlaceholder('https://api.example.org/v1').fill('https://models.example.org/v1');
  await page.getByPlaceholder('服务商提供的模型标识').fill('custom-vision');
  const secret = 'test-only-' + Date.now();
  await page.getByPlaceholder('输入新密钥').fill(secret);
  await page.getByRole('button', { name: '加密保存', exact: true }).click();
  await expect(page.locator('.endpoint')).toContainText('models.example.org/v1/chat/completions');
  const res = await page.request.get('/api/admin/models');
  expect(await res.text()).not.toContain(secret);
  await shot(page, 'custom-model');
});
test('original art, teacher cropping, editable tables and private illustrated PDF', async ({
  page,
  browser,
}) => {
  const errors: string[] = [];
  page.on('pageerror', (e) => errors.push(e.message));
  await login(page, 'teacher');
  await page.goto('/manage/new');
  await page.locator('#title').fill('化学竞赛 · 插图与数据表');
  await page.getByLabel('给 AI 的本卷提示').fill('请保留所有图片，不要漏掉选项中的图形。');
  await page.locator('.rule-line').filter({ hasText: '发布前人工核对' }).locator('button').click();
  await page.locator('.rule-line').filter({ hasText: '出分时立即开放' }).locator('button').click();
  const files = page.locator('input[type=file]');
  await files.nth(0).setInputFiles(pdf('竞赛-试题.pdf', true));
  await files.nth(1).setInputFiles(pdf('竞赛-答案.pdf'));
  await page.getByText('创建并解析').click();
  await expect(page.getByText('发布考试', { exact: true })).toBeVisible({ timeout: 65000 });
  const gallery = page.locator('.editor .paper-figure');
  await expect(gallery).toHaveCount(3);
  await expect(gallery.first()).toHaveJSProperty('complete', true);
  await page.getByRole('button', { name: '编辑第 4 题题干' }).click();
  const modal = page.locator('.rich-dialog');
  const box = modal.locator('[contenteditable=true]');
  await expect(box).toBeVisible();
  await box.press('Control+End');
  await box.press('Enter');
  await modal.getByText('截取原图').click();
  const canvas = page.locator('.crop-stage img');
  await expect(canvas).toBeVisible();
  await expect.poll(() => canvas.evaluate((i: HTMLImageElement) => i.naturalWidth)).toBeGreaterThan(100);
  const b = (await canvas.boundingBox())!;
  await page.mouse.move(b.x + b.width * 0.12, b.y + b.height * 0.22);
  await page.mouse.down();
  await page.mouse.move(b.x + b.width * 0.76, b.y + b.height * 0.42, { steps: 8 });
  await page.mouse.up();
  await expect(page.locator('.crop-box')).toBeVisible();
  await shot(page, 'crop');
  await page.getByText('插入图片', { exact: true }).click();
  await expect(box.locator('.paper-figure')).toBeVisible();
  await box.press('Control+End');
  await box.press('Enter');
  await modal.getByRole('button', { name: '表格', exact: true }).click();
  await page.getByRole('button', { name: '插入表格', exact: true }).click();
  const cells = box.locator('th, td');
  await expect(cells).toHaveCount(9);
  for (const [idx, text] of ['序号', '温度 / °C', '时间 / s', 'Ⅰ', '25', '96', 'Ⅱ', '40', '58'].entries()) {
    await cells.nth(idx).click();
    await page.keyboard.insertText(text);
  }
  await box.press('Control+End');
  await modal.getByText('∑ 公式').click();
  await page.getByPlaceholder(/不需要/).fill('k=Ae^{-E_a/(RT)}');
  await page.getByText('插入公式', { exact: true }).click();
  await expect(box.locator('.katex')).toBeVisible();
  await shot(page, 'rich');
  await modal.getByText('应用修改').click();
  await expect(modal).toHaveCount(0);
  await expect(page.locator('.editor table')).toContainText('温度');
  await expect(gallery).toHaveCount(4);
  await page.getByText('发布考试', { exact: true }).click();
  await page.locator('.ant-modal-footer .ant-btn-primary').last().click();
  await expect(page.getByText('分享考试')).toBeVisible();
  const eid = page.url().split('/').pop();
  const manage = page.url();
  const student = await browser.newPage({ viewport: { width: 390, height: 844 } });
  student.on('pageerror', (e) => errors.push(e.message));
  await login(student, 'other');
  await student.goto('/exam/' + eid);
  await student.getByText('开始考试', { exact: true }).click();
  await student.getByText('开始计时', { exact: true }).click();
  await expect(student.locator('.question .paper-figure')).toHaveCount(4);
  await expect(student.locator('.question table')).toContainText('温度');
  await expect(student.locator('.question .katex')).toHaveCount(1);
  await width(student);
  await shot(student, 'illustrated');
  await student.locator('input[type=file]').first().setInputFiles(pdf('作答.pdf'));
  await expect(student.getByText('已上传，点击可替换')).toBeVisible();
  await student.locator('.sitbar').getByText('交卷', { exact: true }).click();
  await student.getByText('确认交卷', { exact: true }).click();
  await expect(student.getByText('答卷已提交')).toBeVisible();
  await page.goto(manage);
  await page.getByRole('link', { name: '复核', exact: true }).click({ timeout: 35000 });
  await expect(page.locator('.review-grid .paper-figure')).toHaveCount(4);
  await page.getByText('确认并登记成绩').click();
  await page.locator('.ant-modal-footer .ant-btn-primary').click();
  await expect(student.locator('.report')).toHaveCount(4);
  await expect(student.locator('.result-board')).toHaveCount(0);
  await expect(student.locator('.report .paper-figure')).toHaveCount(4);
  await width(student);
  await download(student, 'art');
  await student.close();
  expect(errors).toEqual([]);
});
