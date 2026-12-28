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
async function download(p: Page, file: string, minPages = 2) {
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
  expect(doc.getPageCount()).toBeGreaterThanOrEqual(minPages);
  if (minPages === 1) expect(doc.getPageCount()).toEqual(1);
  for (const leaf of doc.getPages()) {
    expect(leaf.getWidth()).toBeCloseTo(595.28, 1);
    expect(leaf.getHeight()).toBeCloseTo(841.89, 1);
  }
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
  const stream = page.waitForResponse(
    (r) => r.url().endsWith('/calculate') && r.request().method() === 'POST'
  );
  await grade.fill('50');
  await grade.press('Tab');
  await editRich(page, '学生可见评语', '实验设计合理，需补充实验结论。');
  expect((await stream).headers()['content-type']).toContain('text/event-stream');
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
  await page.goto(manage);
  const matrix = page.locator('.question-progress');
  await expect(matrix).toContainText('2/2 已完成');
  const regrade = page.getByRole('button', { name: '重阅第 4 题' });
  await expect(regrade).toBeEnabled();
  const second = await page.context().newPage();
  await second.goto(manage);
  await second.getByRole('button', { name: '重阅第 4 题' }).click();
  const otherRubric = second.getByLabel('本题评分标准');
  await otherRubric.fill('另一个窗口尚未提交的标准');
  await second.locator('.ant-modal input[type=checkbox]').check();
  await expect(second.getByRole('button', { name: '确认重阅' })).toBeEnabled();
  await page.bringToFront();
  await regrade.click();
  const submit = page.getByRole('button', { name: '确认重阅' });
  const rubric = page.getByLabel('本题评分标准');
  await rubric.fill('实验设计 30 分，控制变量 20 分，结论 10 分。');
  await expect(submit).toBeDisabled();
  await expect(page.locator('.ant-modal')).toContainText('1 份已登记成绩');
  const consent = page.locator('.ant-modal input[type=checkbox]');
  await consent.check();
  await expect(submit).toBeEnabled();
  await rubric.fill('实验设计 30 分，控制变量 20 分，结论 10 分。按原题号核对。');
  await expect(consent).not.toBeChecked();
  await expect(submit).toBeDisabled();
  await rubric.fill('实验设计 30 分，控制变量 20 分，结论 10 分。');
  await consent.check();
  await expect(submit).toBeEnabled();
  await shot(page, 'regrade');
  await submit.click();
  await expect(page.getByText(/加入重阅队列，共 2 份答卷/)).toBeVisible();
  await expect(page.getByRole('link', { name: '复核', exact: true })).toHaveCount(2);
  await expect(matrix).toContainText('2/2 已完成');
  await second.bringToFront();
  const staleSubmit = second.getByRole('button', { name: '确认重阅' });
  if (await staleSubmit.isEnabled()) await staleSubmit.click();
  await expect(second.getByText(/试卷已在其他窗口更新/)).toBeVisible();
  await expect(second.locator('.notice[role=alert]')).toHaveCount(0);
  await expect(otherRubric).toHaveValue('另一个窗口尚未提交的标准');
  await expect(staleSubmit).toBeDisabled();
  await second.getByRole('button', { name: '载入最新评分标准' }).click();
  await expect(otherRubric).toHaveValue('实验设计 30 分，控制变量 20 分，结论 10 分。');
  await expect(staleSubmit).toBeDisabled();
  await second.close();
  await regrade.click();
  await expect(rubric).toHaveValue('实验设计 30 分，控制变量 20 分，结论 10 分。');
  await expect(submit).toBeDisabled();
  expect(errors).toEqual([]);
  await student.close();
});
test('admin config hides saved keys from browser responses', async ({ page }) => {
  await login(page, 'admin');
  await page.getByText('模型管理').first().click();
  await expect(page.getByText('添加模型', { exact: true })).toBeVisible();
  await page.getByText('添加模型', { exact: true }).click();
  const secret = 'local-' + Date.now();
  const model = 'demo-' + Date.now();
  await page.getByPlaceholder('服务商提供的模型标识').fill(model);
  await page.locator('.ant-modal .thinking-level').selectOption('medium');
  await page.getByPlaceholder('输入新密钥').fill(secret);
  await page.getByText('加密保存', { exact: true }).click();
  await expect(page.getByText('已配置', { exact: true }).first()).toBeVisible();
  const res = await page.request.get('/api/admin/models');
  expect(await res.text()).not.toContain(secret);
  const level = page.getByLabel(model + ' 思考强度');
  await expect(level).toHaveValue('medium');
  await level.selectOption('high');
  await expect(page.getByText('已更新思考强度，下一次调用生效')).toBeVisible();
  await page.reload();
  await expect(level).toHaveValue('high');
  await shot(page, 'admin');
  let release!: () => void;
  const waiting = new Promise<void>((resolve) => (release = resolve));
  await page.route('**/api/admin/models/*/test', async (route) => {
    expect(route.request().headers().accept).toBe('text/event-stream');
    await waiting;
    await route.fulfill({
      contentType: 'text/event-stream',
      body: 'data: {"pulse":{"phase":"thinking","bytes":42,"stream":true}}\n\ndata: {"result":{"streamed":true,"thinkingFallback":true}}\n\n',
    });
  });
  await page.getByRole('button', { name: '测试连接' }).first().click();
  await expect(page.getByRole('progressbar', { name: '测试连接中' })).toBeVisible();
  release();
  await expect(page.getByText(/连接成功，接口不支持所选思考强度/)).toBeVisible();
  await expect(page.getByRole('progressbar', { name: '测试连接中' })).toHaveCount(0);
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
  for (const select of (await page.locator('.assign nz-select').all()).slice(0, 4)) {
    await select.click();
    await page.locator('nz-option-item:visible').filter({ hasText: 'custom-vision' }).click();
  }
  await page.getByRole('button', { name: '保存分配' }).click();
  await expect(page.getByText('任务模型已更新')).toBeVisible();
  await page.reload();
  await expect(page.locator('.assign nz-select-item').filter({ hasText: 'custom-vision' })).toHaveCount(4);
  await shot(page, 'custom-model');
  await page.getByRole('button', { name: '添加 MinerU 密钥' }).click();
  await expect(page.locator('.ant-modal')).toContainText('省略 Bearer');
  await expect(page.locator('.ant-modal .thinking-level')).toHaveValue('vlm');
  await expect(page.getByPlaceholder('服务商提供的模型标识')).toHaveCount(0);
  const token = 'fake-layout-' + Date.now();
  await page.getByPlaceholder('输入新密钥').fill(token);
  await page.getByRole('button', { name: '加密保存', exact: true }).click();
  await expect(page.locator('.ant-modal')).toHaveCount(0);
  const layout = page.locator('nz-select[aria-label="试卷版面解析"]');
  await expect(layout).toContainText('MinerU / vlm');
  await layout.click();
  await expect(page.locator('nz-option-item:visible').filter({ hasText: 'custom-vision' })).toHaveCount(0);
  await page.keyboard.press('Escape');
  await page.getByRole('button', { name: '保存版面设置' }).click();
  await expect(page.getByRole('status').filter({ hasText: 'MinerU 版面解析已启用' })).toBeVisible();
  const strong = page.locator('.assign nz-select[aria-label="推导、实验与配图题"]');
  await strong.click();
  await expect(page.locator('nz-option-item:visible').filter({ hasText: 'MinerU' })).toHaveCount(0);
  await page.locator('nz-option-item:visible').filter({ hasText: 'custom-vision' }).click();
  await page.getByRole('button', { name: '保存分配' }).click();
  await expect(page.getByText('任务模型已更新')).toBeVisible();
  await page.reload();
  await expect(layout).toContainText('MinerU / vlm');
  await expect(strong).toContainText('custom-vision');
  expect(await (await page.request.get('/api/admin/models')).text()).not.toContain(token);
  await shot(page, 'layout-config');
  await layout.hover();
  await layout.locator('.ant-select-clear').click();
  await page.getByRole('button', { name: '保存版面设置' }).click();
  await expect(page.getByRole('status').filter({ hasText: '已切换为本地 PDF 提取' })).toBeVisible();
  await page.reload();
  await expect(layout).toContainText('仅使用本地 PDF 提取');
  await expect(strong).toContainText('custom-vision');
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
  const event = page.waitForEvent('download');
  await page.getByRole('button', { name: '导出校对标注' }).click();
  const file = await event;
  expect(file.suggestedFilename()).toBe('annotations.json');
  const snapshot = JSON.parse(await (await import('node:fs/promises')).readFile(await file.path(), 'utf8'));
  expect(Object.keys(snapshot).sort()).toEqual(['questions', 'version']);
  expect(snapshot.questions).toHaveLength(4);
  for (const q of snapshot.questions) {
    expect(Object.keys(q).sort()).toEqual(['number', 'pictures', 'stem']);
    expect(q.stem).toMatch(/^[a-f0-9]{64}$/);
    for (const f of q.pictures) expect(Object.keys(f).sort()).toEqual(['field', 'page', 'rect']);
  }
  expect(snapshot.questions.flatMap((q: { pictures: unknown[] }) => q.pictures)).toHaveLength(3);
  await page.getByRole('button', { name: '重新校对配图' }).click();
  await page.locator('.ant-modal-footer .ant-btn-primary').last().click();
  await expect(page.getByText(/已重新校对配图/)).toBeVisible({ timeout: 40000 });
  await expect(gallery).toHaveCount(3);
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
  await expect(page.getByRole('button', { name: '用原卷建副本' })).toBeVisible();
  await page.getByRole('button', { name: '用原卷建副本' }).click();
  await page.locator('.ant-modal-footer .ant-btn-primary').click();
  await page.waitForURL('**/manage/*?copy=1');
  await expect(page.locator('#title')).toHaveValue(/副本/);
  await page.getByText(/试题与评分 · 4/).click();
  await expect(page.locator('.editor .paper-figure')).toHaveCount(4);
  await expect(page.locator('.editor table')).toContainText('温度');
  await expect(page.getByText('批量上传答卷')).toHaveCount(0);
  await expect(student.locator('.report .paper-figure')).toHaveCount(4);
  await student.close();
  expect(errors).toEqual([]);
});

test('report release, missed questions, equations, tables and full export from filtered results', async ({
  page,
}) => {
  await login(page, 'student');
  const twoDaysAgo = Math.floor(Date.now() / 1000) - 86400 * 2;
  const exam = {
    id: 'demo-report',
    settings: { title: '化学竞赛模拟卷 · 反应速率与平衡', maximum: 100 },
    author: '化学教研组',
  };
  const summary = {
    exam,
    state: 'graded',
    rank: 3,
    score: 87.5,
    max: 100,
    raw: 44,
    objective: 18,
    written: 26,
    submitted: twoDaysAgo,
    board: [
      { score: 99.99, rank: 1, me: false },
      { score: 91.23, rank: 2, me: false },
      { score: 87.5, rank: 3, me: true },
    ],
  };
  const report = [
    {
      number: 1,
      question: {
        kind: 'single',
        points: 8,
        text: '在恒温条件下，加入合适的催化剂，对可逆反应的影响是',
        options: ['增大平衡常数', '只加快正反应', '降低反应的活化能', '提高平衡时产物的浓度'],
      },
      points: 8,
      answer: ['C'],
      correct: ['C'],
      comment: '判断正确。催化剂改变反应路径，使体系更快达到平衡。温度不变时，平衡常数保持不变。',
    },
    {
      number: 2,
      question: {
        kind: 'multi',
        points: 12,
        text: '对放热反应 $\\ce{N2(g) + 3H2(g) <=> 2NH3(g)}$，哪些操作能使平衡向右移动？',
        options: ['恒温压缩容器体积', '恒容加入氦气', '移走部分氨气', '降低温度'],
      },
      points: 10,
      answer: ['A', 'C'],
      correct: ['A', 'C', 'D'],
      comment: '正确考虑了压强和浓度对平衡的影响。还应留意题干中的“放热”，降温有利于放热方向，漏选 D。',
    },
    {
      number: 3,
      question: {
        kind: 'written',
        points: 30,
        text:
          '恒温下测得反应物的浓度与时间如下。请判断反应级数，计算速率常数并注明单位。' +
          '\n\n| 时间 / s | 0 | 20 | 40 | 60 |\n| --- | --- | --- | --- | --- |\n| 浓度 / (mol·L⁻¹) | 0.80 | 0.40 | 0.20 | 0.10 |',
      },
      points: 26,
      answer: [],
      comment:
        '每隔 20 s 浓度减半，你正确判断为一级反应，并写出了半衰期公式。\n\n$$k=\\frac{\\ln 2}{t_{1/2}}=0.0347\\,\\mathrm{s}^{-1}$$\n\n计算结果正确，末行遗漏速率常数的单位，扣 4 分。建议最后用量纲再核对一遍。',
    },
  ];
  const calculation = {
    score: 87.5,
    parts: [
      { label: '客观题', points: 22.5 },
      { label: '主观题', points: 65 },
    ],
    explanation: '客观题 18 ÷ 20 × 25 + 主观题 26 ÷ 30 × 75 = 87.5 分。',
  };
  let open = false;
  await page.route('**/api/exams/demo-report/results', (r) =>
    r.fulfill({ json: open ? { ...summary, report, calculation } : summary })
  );
  await page.goto('/results/demo-report');
  await expect(page.locator('h1')).toHaveText(exam.settings.title);
  await expect(page.locator('.report')).toHaveCount(0);
  await expect(page.locator('body')).toContainText('当前可下载成绩摘要');
  await download(page, 'summary', 1);
  open = true;
  await page.getByRole('button', { name: '刷新', exact: true }).click();
  await expect(page.locator('.report')).toHaveCount(3);
  await expect(page.locator('.report table tbody')).toContainText('0.80');
  await expect(page.locator('.report .katex')).toHaveCount(2);
  await expect(page.locator('.formula-unparsed')).toHaveCount(0);
  await page.getByRole('button', { name: '跳到第 3 题', exact: false }).click();
  await expect(page.locator('#analysis-3')).toBeFocused();
  await page.getByRole('button', { name: '返回题号' }).last().click();
  await expect(page.locator('#question-index')).toBeFocused();
  await page.setViewportSize({ width: 320, height: 800 });
  await width(page);
  await page.getByRole('button', { name: '失分题 2' }).click();
  await expect(page.locator('.report')).toHaveCount(2);
  await expect(page.locator('#analysis-1')).toHaveCount(0);
  await download(page, 'chemistry');
  const { execFileSync } = await import('node:child_process');
  const extract = (file: string) =>
    execFileSync('pdftotext', ['-enc', 'UTF-8', test.info().outputPath(file + '.pdf'), '-'], {
      encoding: 'utf8',
    }).replace(/\s/g, '');
  const full = extract('chemistry');
  const brief = extract('summary');
  expect(full).toContain('个人成绩报告');
  expect(full).toContain('加入合适的催化剂');
  expect(full).toContain('漏选D');
  expect(full).toContain('速率常数');
  expect(full).toContain('0.80');
  expect(brief).toContain('成绩');
  expect(brief).not.toContain('催化剂');
  for (const text of [brief, full]) {
    expect(text).not.toContain('99.99');
    expect(text).not.toContain('91.23');
    expect(text).not.toContain('匿名成绩榜单');
  }
  await expect(page.locator('.rp-stage')).toHaveCount(0);
  await page.getByRole('button', { name: '全部 3' }).click();
  await expect(page.locator('.report')).toHaveCount(3);
  await width(page);
  await page.setViewportSize({ width: 1300, height: 900 });
  await shot(page, 'report-detail');
});
test('long report retains each table row and the final feedback exactly once', async ({ page }) => {
  await login(page, 'student');
  const rows = Array.from({ length: 65 }, (_, i) => '测量点' + String(i + 1).padStart(3, '0'));
  const grid =
    '给定以下实验记录，请对照空白组分析。\n\n| 序号 | 温度 | 用时 |\n| --- | --- | --- |\n' +
    rows.map((id, i) => '| ' + id + ' | ' + (20 + i) + ' | ' + (100 - i) + ' |').join('\n') +
    '\n\n以上为全部实验记录。';
  const reply = {
    exam: { id: 'long', author: 'teacher', settings: { title: '实验数据与统计' } },
    state: 'graded',
    score: 16,
    objective: 0,
    written: 16,
    max: 20,
    rank: 1,
    submitted: 1,
    report: [
      {
        number: 1,
        question: { kind: 'written', points: 20, text: grid },
        points: 16,
        comment: '实验结论正确，注意核对记录中的单位。',
      },
    ],
  };
  await page.route('**/api/exams/long/results', (r) => r.fulfill({ json: reply }));
  await page.goto('/results/long');
  await expect(page.locator('.report tbody tr')).toHaveCount(65);
  await download(page, 'long', 3);
  const { execFileSync } = await import('node:child_process');
  const text = execFileSync('pdftotext', ['-enc', 'UTF-8', test.info().outputPath('long.pdf'), '-'], {
    encoding: 'utf8',
  }).replace(/\s/g, '');
  for (const phrase of [...rows, '以上为全部实验记录', '实验结论正确'])
    expect(text.split(phrase).length, phrase).toBe(2);
  expect(text).toContain('第1题·续');
});
test('teacher watches parsing progress, sees retry time and resumes a failed step', async ({ page }) => {
  await login(page, 'teacher');
  const now = Math.floor(Date.now() / 1000);
  let state = 'analyzing';
  let resumed = 0;
  const exam = {
    id: 'inprogress',
    created: now - 360,
    author: 'teacher',
    version: 3,
    questions: [],
    attempts: [],
    pageCount: 0,
    settings: {
      title: '化学竞赛模拟试卷',
      description: '',
      invites: [],
      opens: now - 600,
      closes: now + 3600,
      minutes: 60,
      scoring: '每题十分',
      parse_note: '',
      rules: '',
      private: false,
    },
    analysis: {
      stage: 'extract',
      done: 3,
      total: 9,
      detail: '提取第 4 题的图文与评分标准（试卷第 4 页，答案第 7、8 页）',
      error: '上游模型网关超时（HTTP 504），请稍后重试或切换模型',
      tries: 1,
      due: now + 90,
      started: now - 360,
      updated: now,
      saved: 9,
    },
  };
  await page.route('**/api/exams/inprogress/manage', (r) =>
    r.fulfill({ json: { ...exam, state, error: state === 'failed' ? '试卷解析遇到限流' : '', now } })
  );
  await page.route('**/api/exams/inprogress/progress', (r) => {
    const analysis = resumed
      ? {
          ...exam.analysis,
          done: 4,
          saved: 10,
          tries: 0,
          due: 0,
          error: undefined,
          detail: '提取第 5 题',
          pulse: { phase: 'receiving', stream: true, bytes: 713, time: now },
        }
      : exam.analysis;
    return r.fulfill({
      contentType: 'text/event-stream',
      body: 'data: ' + JSON.stringify({ state, version: 3, analysis }) + '\n\n',
    });
  });
  await page.route('**/api/exams/inprogress/retry', (r) => {
    resumed++;
    state = 'analyzing';
    return r.fulfill({ json: { ok: true } });
  });
  await page.goto('/manage/inprogress');
  const panel = page.locator('.processing');
  await expect(panel.getByRole('progressbar')).toHaveAttribute('value', '3');
  await expect(panel.getByRole('progressbar')).toHaveAttribute('max', '9');
  await expect(panel).toContainText('已保存 9 个处理结果');
  await expect(panel).toContainText('自动重试');
  await expect(panel).toContainText('HTTP 504');
  await shot(page, 'processing');
  await page.setViewportSize({ width: 320, height: 720 });
  await width(page);
  await shot(page, 'processing-phone');
  state = 'failed';
  Object.assign(exam.analysis, { extracted: 8, planned: 9, saved: 36 });
  await page.reload();
  await expect(page.getByText('已提取 8 / 9 道原题', { exact: true })).toBeVisible();
  await expect(page.getByText('共 0 道题 · 0 分')).toHaveCount(0);
  await expect(page.getByRole('button', { name: '发布考试' })).toBeDisabled();
  await width(page);
  await page.getByRole('button', { name: '继续解析' }).click();
  await expect(panel).toContainText('提取题目、图表与公式');
  expect(resumed).toEqual(1);
  await expect(panel.getByRole('progressbar')).toHaveAttribute('value', '4');
  await expect(panel).toContainText('正在流式接收');
  await expect(panel).toContainText('713 字节');
  await width(page);
  await shot(page, 'processing-stream');
});
test('teacher compares flagged questions against source pages and saves reviewed state', async ({ page }) => {
  await login(page, 'teacher');
  const now = Math.floor(Date.now() / 1000);
  const { PDFDocument } = await import('pdf-lib');
  const ref = await PDFDocument.create();
  ref.addPage().drawText('Reference, p.1', { x: 40, y: 650 });
  ref.addPage().drawText('Q1, part 2. K = 0.125', { x: 40, y: 650 });
  const answer = Buffer.from(await ref.save());
  const exam = {
    id: 'compare',
    author: 'teacher',
    created: now - 360,
    version: 2,
    state: 'draft',
    pageCount: 1,
    attempts: [],
    paper: '竞赛原题',
    key: '参考答案',
    settings: {
      title: '化学竞赛模拟试卷',
      description: '',
      invites: [],
      opens: now - 600,
      closes: now + 3600,
      minutes: 60,
      scoring: '每题十分',
      parse_note: '',
      rules: '',
      private: false,
    },
    questions: [1, 2].map((n) => ({
      kind: 'written',
      page: 1,
      key_pages: [2],
      uncertain: true,
      notice: '请对照原件，确认公式与图示。',
      text: n + '. 阅读下图，计算平衡常数 $K$。',
      rubric: '由平衡浓度计算 $K = 0.125$，写出推导过程。',
      options: [],
      correct: [],
      points: 10,
      figures: [],
    })),
    now,
  };
  await page.route('**/api/exams/compare/manage', (r) => r.fulfill({ json: exam }));
  await page.route('**/api/exams/compare', (r) => {
    const body = r.request().postDataJSON();
    expect(body.publish).toBe(false);
    exam.questions = body.questions;
    return r.fulfill({ json: { ok: true } });
  });
  await page.route('**/api/exams/compare/files/*', (r) =>
    r.fulfill({
      contentType: 'application/pdf',
      body: r.request().url().endsWith('/key') ? answer : pdf('demo.pdf', true).buffer,
    })
  );
  await page.goto('/manage/compare');
  const nav = page.getByRole('navigation', { name: '待核对的试题' });
  await nav.getByRole('button', { name: '核对第 1 题' }).click();
  const left = page.locator('.proof-original');
  await expect(left.locator('canvas')).toBeVisible();
  await expect(left).toContainText('1 / 1');
  await left.getByRole('button', { name: '参考答案' }).click();
  const pageNumber = left.getByRole('textbox', { name: '跳转页码' });
  await expect(pageNumber).toHaveValue('2');
  await pageNumber.fill('1');
  await pageNumber.press('Enter');
  await expect(pageNumber).toHaveValue('1');
  await left.getByRole('button', { name: '下一页' }).click();
  await expect(pageNumber).toHaveValue('2');
  await expect(left.locator('canvas')).toBeVisible();
  await page.screenshot({ path: test.info().outputPath('compare.png'), animations: 'disabled' });
  await page.locator('#edit-q-1').getByRole('button', { name: '标为已核对' }).click();
  await expect(nav).toContainText('待核对 1 题');
  await page.getByRole('button', { name: '下一处' }).click();
  await expect(page.locator('#edit-q-2 canvas')).toBeVisible();
  await page.setViewportSize({ width: 320, height: 720 });
  await width(page);
  await nav.scrollIntoViewIfNeeded();
  await expect(nav.getByRole('button', { name: '核对第 2 题' })).toBeVisible();
  await page.screenshot({ path: test.info().outputPath('proof-nav.png'), animations: 'disabled' });
  await page.getByRole('button', { name: '保存草稿' }).click();
  await expect(page.getByText('草稿已保存')).toBeVisible();
  await page.reload();
  await expect(nav).toContainText('待核对 1 题');
  await page.getByRole('button', { name: '恢复待核对' }).click();
  await expect(nav).toContainText('待核对 2 题');
});
test('teacher sees live per-paper marking updates and teacher-only warnings', async ({ page }) => {
  await login(page, 'teacher');
  const now = Math.floor(Date.now() / 1000);
  const make = (id: string, name: string, state: string) => ({
    id,
    name,
    state,
    submitted: now,
    imported: true,
    hasSheet: true,
  });
  const exam = {
    id: 'streaming-grade',
    author: 'teacher',
    created: now - 300,
    version: 1,
    state: 'published',
    questions: [],
    settings: {
      title: '化学竞赛模拟试卷',
      description: '',
      invites: [],
      opens: now - 200,
      closes: now + 9000,
      minutes: 60,
      scoring: '',
      rules: '',
      parse_note: '',
      private: false,
      maximum: 100,
    },
    attempts: [
      make('s1', '模拟学生甲', 'queued'),
      make('s2', '模拟学生乙', 'queued'),
      { ...make('s3', '模拟学生丙', 'review'), gradingWarning: '需核对跨页作答' },
    ],
  };
  await page.route('**/api/exams/streaming-grade/manage', (r) => r.fulfill({ json: exam }));
  await page.route('**/api/exams/streaming-grade/progress', (r) =>
    r.fulfill({
      contentType: 'text/event-stream',
      body:
        'data: ' +
        JSON.stringify({
          state: 'published',
          version: 1,
          matrix: [
            { number: 4, total: 3, done: 2, dead: 1, running: 1 },
            { number: 5, total: 3, done: 3, dead: 2, running: 0, deadGraded: 2 },
          ],
          sheets: {
            s1: {
              stage: 'mark',
              done: 3,
              total: 8,
              detail: '评阅第 4 题的作答与给分点',
              pulse: { phase: 'receiving', stream: true, time: now, bytes: 815 },
            },
            s2: {
              stage: 'mark',
              done: 0,
              total: 1,
              pulse: { phase: 'thinking', stream: true, time: now, bytes: 640 },
            },
          },
        }) +
        '\n\n',
    })
  );
  await page.goto('/manage/streaming-grade');
  await expect(page.locator('.question-progress')).toContainText('2/3 已完成');
  await expect(page.locator('.question-progress')).toContainText('1 份暂记零分');
  await expect(page.locator('.question-progress')).toContainText('2 份评分失败后已核定');
  await expect(page.locator('.question-progress')).not.toContainText('2 份暂记零分');
  await expect(page.getByRole('button', { name: '重阅第 4 题' })).toBeDisabled();
  const table = page.locator('tbody');
  await expect(table).toContainText('815 字节');
  await expect(table).toContainText('有作答需要核对');
  await expect(table.locator('progress[value]')).toHaveAttribute('value', '3');
  await expect(table.getByRole('progressbar', { name: '模型正在思考' })).toBeVisible();
  await expect(table).toContainText('640 字节');
  await page.locator('nz-switch button').click();
  await expect(table).toContainText('评阅第 4 题');
  await shot(page, 'grading-stream');
  await page.setViewportSize({ width: 320, height: 720 });
  await width(page);
});
test('interrupted conversion stays unregistered and a new edit replaces the stale preview', async ({
  page,
}) => {
  await login(page, 'teacher');
  const review = {
    id: 'live',
    exam: { id: 'sim', settings: { title: '流式折算练习' } },
    version: 1,
    state: 'review',
    name: '模拟学生',
    hasSheet: false,
    history: [],
    answers: {},
    proposed: { 1: { points: 6, comment: '样例评语' } },
    questions: [{ kind: 'written', text: '样例题目', points: 10, rubric: '评分依据', figures: [] }],
    rules: '原始分乘二',
    calculation: { score: 12, parts: [], explanation: '折算至 20 分' },
  };
  let submissions = 0;
  await page.route('**/api/attempts/live/review', (r) => {
    if (r.request().method() === 'POST') submissions++;
    return r.fulfill({ json: review });
  });
  let release!: () => void;
  const pending = new Promise<void>((resolve) => (release = resolve));
  let staleSeen!: () => void;
  const stale = new Promise<void>((resolve) => (staleSeen = resolve));
  await page.route('**/api/attempts/live/calculate', async (r) => {
    const n = r.request().postDataJSON().marks[1].points;
    expect(r.request().headers()['accept']).toBe('text/event-stream');
    const data = (v: unknown) => 'data: ' + JSON.stringify(v) + '\r\n\r\n';
    const head =
      data({ started: true }) +
      ': keepalive\n\n' +
      data({ pulse: { phase: 'receiving', bytes: 337, stream: true } });
    if (n === 7) return r.fulfill({ contentType: 'text/event-stream', body: head });
    if (n === 8) {
      staleSeen();
      await pending;
    }
    return r.fulfill({
      contentType: 'text/event-stream',
      body:
        head +
        data({
          result: {
            token: 'synthetic-preview',
            calculation: { score: n * 2, parts: [], explanation: '原始分乘以二' },
          },
        }),
    });
  });
  await page.goto('/review/live');
  const grade = page.locator('nz-input-number input').last();
  const footer = page.locator('.editor-footer');
  const change = async (n: string) => {
    await grade.fill(n);
    await grade.press('Tab');
  };
  await change('7');
  await expect(footer).toContainText('未收到完整核算结果');
  await expect(footer).toContainText('待核算');
  await change('8');
  await stale;
  await change('9');
  await expect(footer).toContainText('折算分 18');
  release();
  await page.getByText('确认并登记成绩').click();
  await expect(page.locator('.ant-modal-body')).toContainText('18 分');
  expect(submissions).toBe(0);
});
test('embedded objective links and student whole-paper OCR keep the actual mark through review', async ({
  page,
  browser,
}) => {
  await login(page, 'teacher');
  await page.goto('/manage/new');
  await page.locator('#title').fill('化学竞赛 · 分题作答');
  for (const label of ['发布前人工核对', '出分时立即开放'])
    await page.locator('.rule-line').filter({ hasText: label }).locator('button').click();
  const files = page.locator('input[type=file]');
  await files.nth(0).setInputFiles(pdf('试卷.pdf'));
  await files.nth(1).setInputFiles(pdf('参考答案.pdf'));
  await page.getByText('创建并解析').click();
  await expect(page.getByText('发布考试', { exact: true })).toBeVisible({ timeout: 55000 });
  const source = page.getByLabel('第 1 题原卷题号', { exact: true });
  await source.fill('4(1)');
  await source.press('Tab');
  await editRich(
    page,
    '第 4 题题干',
    '4. 观察实验中发生的变化。\n\n【客观题 4(1)】\n\n（3）说明你选择的依据。'
  );
  await expect(page.locator('#edit-q-4 .scan-evidence')).toContainText('原卷 4(1)');
  await source.fill('4(2)');
  await source.press('Tab');
  await expect(page.locator('#edit-q-4 .scan-evidence')).toContainText('原卷 4(2)');
  await page.getByText('发布考试', { exact: true }).click();
  await page.locator('.ant-modal-footer .ant-btn-primary').last().click();
  await expect(page.getByText('分享考试')).toBeVisible();
  await page.getByText('分享考试').click();
  const url = await page.getByLabel('考试链接').inputValue();
  await page.keyboard.press('Escape');
  const student = await browser.newPage({ viewport: { width: 1366, height: 880 } });
  await login(student, 'student');
  await student.goto(url);
  await student.getByText('开始考试', { exact: true }).click();
  await student.getByText('开始计时', { exact: true }).click();
  await expect(student.locator('.question')).toHaveCount(4);
  await student.locator('#q4 .inline-choice').click();
  await expect(student.locator('#q1')).toBeFocused();
  await student.getByLabel('第1题 B', { exact: true }).click();
  await expect(student.locator('.saved')).toHaveText('已保存');
  await student.getByRole('button', { name: '返回第 4 题材料 ↑' }).click();
  await expect(student.locator('#q4')).toBeFocused();
  await shot(student, 'embedded-choice');
  await student.setViewportSize({ width: 360, height: 850 });
  await student.getByRole('button', { name: '整卷 PDF', exact: true }).click();
  await expect(student.locator('#q1 .choice').first()).toBeDisabled();
  await expect(student.locator('#q0')).toContainText('包含所有客观题');
  await student.locator('input[type=file]').first().setInputFiles(pdf('学生整卷.pdf'));
  await expect(student.getByText('已上传，点击可替换')).toBeVisible();
  await student.reload();
  await expect(student.locator('.paper-modes button').last()).toHaveAttribute('aria-pressed', 'true');
  await width(student);
  await shot(student, 'offline-phone');
  await student.locator('.sitbar').getByText('交卷', { exact: true }).click();
  await expect(student.locator('.ant-modal-body')).toContainText('在线答题卡不计分');
  await student.getByText('确认交卷', { exact: true }).click();
  await page.reload();
  await page.getByRole('link', { name: '复核', exact: true }).click();
  const q = page.locator('#review-1');
  await expect(q.locator('.scan-evidence')).toContainText('已识别 · A');
  await expect(q.locator('.letter').first()).toHaveAttribute('aria-pressed', 'true');
  await q.getByRole('button', { name: /答卷第 1 页/ }).click();
  await expect(page.locator('.review-grid canvas')).toBeVisible();
  await shot(page, 'paper-review');
  await q.locator('.letter').nth(1).click();
  await expect(page.locator('.editor-footer')).toContainText('原始分 70');
  await page.getByText('确认并登记成绩').click();
  await page.locator('.ant-modal-footer .ant-btn-primary').click();
  await expect(student.locator('.stats')).toContainText('70');
  await student.locator('#analysis-4 .inline-choice').click();
  await expect(student.locator('#analysis-1')).toBeFocused();
  await expect(student.locator('#analysis-1')).toContainText('原卷 4(2)');
  await width(student);
  await student.close();
});
test('teacher can save an incomplete key and must verify suggestions before publication', async ({
  page,
}) => {
  await login(page, 'teacher');
  const now = Math.floor(Date.now() / 1000);
  const exam = {
    id: 'missing',
    author: 'teacher',
    created: now - 300,
    version: 3,
    state: 'draft',
    pageCount: 1,
    attempts: [],
    paper: '模拟卷',
    key: '参考答案',
    settings: {
      title: '带缺省答案的模拟卷',
      description: '',
      invites: [],
      opens: now - 360,
      closes: now + 3600,
      minutes: 30,
      scoring: '每题 2 分',
      parse_note: '',
      rules: '',
      private: false,
    },
    questions: [1, 2].map((n) => ({
      source_no: String(n),
      page: 1,
      key_pages: [1],
      kind: 'single',
      uncertain: true,
      key_check: n === 1 ? 'missing' : 'conflict',
      key_note: n === 1 ? '未录入答案。请教师核对 $x=3$。' : '',
      text: n + '. 请选择符合题意的一项。',
      options: ['选项一', '选项二'],
      correct: n === 1 ? [] : ['B'],
      points: 2,
      rubric: '教师请核对试题解析。',
      figures: [],
    })),
    now,
  };
  await page.route('**/api/exams/missing/manage', (r) => r.fulfill({ json: exam }));
  await page.route('**/api/exams/missing', (r) => {
    const body = r.request().postDataJSON();
    expect(body.publish).toBe(false);
    exam.questions = body.questions;
    return r.fulfill({ json: { ok: true } });
  });
  await page.route('**/api/exams/missing/files/*', (r) =>
    r.fulfill({ contentType: 'application/pdf', body: pdf('key.pdf', true).buffer })
  );
  await page.goto('/manage/missing');
  const publish = page.locator('.editor-footer').getByRole('button', { name: '发布考试' });
  const jump = page.locator('.key-jump');
  await expect(publish).toBeDisabled();
  await expect(jump).toContainText('核实答案（2）');
  await jump.click();
  const first = page.locator('#edit-q-1');
  await expect(first.locator('.proof-original canvas')).toBeVisible();
  await expect(first.locator('.proof-original')).toContainText('对应第 1 页');
  await expect(first.locator('.key-evidence')).toContainText('未找到参考答案');
  await first.getByText('已分离的核对说明 · 仅教师可见').click();
  await expect(first.locator('.teacher-note .katex')).toBeVisible();
  await expect(first.locator('mj-rich')).not.toHaveCount(0);
  await expect(first.locator('mj-rich').filter({ hasText: '未录入答案' })).toHaveCount(0);
  const confirm = first.getByRole('button', { name: '我已核实答案' });
  await expect(confirm).toBeDisabled();
  await page.getByRole('button', { name: '保存草稿' }).click();
  await expect(page.getByText('草稿已保存')).toBeVisible();
  await page.reload();
  await expect(publish).toBeDisabled();
  await first.getByRole('button', { name: '正确答案 A' }).click();
  await confirm.click();
  await expect(jump).toContainText('核实答案（1）');
  await jump.click();
  const second = page.locator('#edit-q-2');
  await expect(second.locator('.proof-original canvas')).toBeVisible();
  await expect(second.locator('.key-evidence')).toContainText('识别结果与参考答案不一致');
  await page.screenshot({ path: test.info().outputPath('key-check.png'), animations: 'disabled' });
  await page.setViewportSize({ width: 320, height: 760 });
  await jump.click();
  await expect(second).toBeInViewport();
  await expect(page.locator('.editor-footer')).toHaveCSS('display', 'grid');
  expect((await page.locator('.editor-footer').boundingBox())!.height).toBeLessThan(110);
  await width(page);
  await page.screenshot({ path: test.info().outputPath('key-check-mobile.png'), animations: 'disabled' });
  await second.getByRole('button', { name: '我已核实答案' }).click();
  await expect(publish).toBeEnabled();
  await second.getByRole('button', { name: '正确答案 A' }).click();
  await expect(publish).toBeDisabled();
  await second.getByRole('button', { name: '我已核实答案' }).click();
  await page.getByRole('button', { name: '保存草稿' }).click();
  await expect(page.getByText('草稿已保存')).toBeVisible();
  await page.reload();
  await expect(publish).toBeEnabled();
  await expect(second.getByRole('button', { name: '正确答案 A' })).toHaveAttribute('aria-pressed', 'true');
});
