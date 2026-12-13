import { test, expect, Page } from '@playwright/test';
function pdf(name:string) {
 let s='%PDF-1.4\n';const offsets:number[]=[];
 const stream='BT /F1 24 Tf 40 670 Td (Exam sheet 1) Tj ET';
 const objs=['<< /Type /Catalog /Pages 2 0 R >>','<< /Type /Pages /Count 1 /Kids [3 0 R] >>','<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>','<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>','<< /Length '+stream.length+' >>\nstream\n'+stream+'\nendstream'];
 objs.forEach((o,i)=>{offsets.push(s.length);s+=i+1+' 0 obj\n'+o+'\nendobj\n'});
 const start=s.length;s+='xref\n0 6\n0000000000 65535 f \n'+offsets.map(n=>String(n).padStart(10,'0')+' 00000 n \n').join('')+'trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n'+start+'\n%%EOF\n';
 return {name,mimeType:'application/pdf',buffer:Buffer.from(s)};
}
const shot=async (p:Page,name:string)=>p.screenshot({path:test.info().outputPath(name+'.png'),fullPage:true,animations:'disabled'});
async function login(p:Page,as:string){await p.goto('/api/login?as_user='+as);await expect(p.locator('h1')).toHaveText('考试大厅')}
async function width(p:Page){expect(await p.evaluate(()=>document.documentElement.scrollWidth-window.innerWidth)).toBeLessThanOrEqual(1)}
test('public hall and mobile sign-in',async({page})=>{
 page.on("response",r=>{if(r.url().includes('/api/'))console.log(r.status(),r.url().split('?')[0])});
 const errors:string[]=[];page.on('pageerror',e=>{errors.push(e.message);console.log(e.message)});page.on('console',m=>{if(m.type()==='error')errors.push(m.text().slice(0,300))});
 await page.goto('/');await expect(page.locator('h1')).toHaveText('考试大厅');await expect(page.locator('section.empty, .tiles').first()).toBeVisible();
 await expect(page.locator('.top-inner')).toHaveCSS('display','flex');
 await expect(page.locator('.hero-art')).toHaveCSS('position','absolute');
 await expect(page.locator('.hero-actions a')).toHaveCSS('background-color','rgb(34, 97, 233)');
 await shot(page,'hall');await page.setViewportSize({width:390,height:844});await width(page);await shot(page,'phone');
 await page.getByRole('link',{name:'我的考试'}).click();await expect(page.getByText('登录后查看我的考试')).toBeVisible();
 expect(errors).toEqual([])
});
test('publish, sit, upload, recalculate, correct, release, and import',async({browser,page})=>{
 const errors:string[]=[];page.on('pageerror',e=>{errors.push(e.message);console.log(e.message)});
 const name='化学竞赛综合测验 '+Date.now().toString().slice(-5);
 await login(page,'teacher');await page.getByRole('link',{name:'创建考试'}).click();
 await page.locator('#title').fill(name);await page.locator('#desc').fill('本场考试包含客观题和主观题，请准备一份 PDF 答题纸。');
 await page.locator('textarea.markdown').first().fill('## 分值\n- 单选 10 分，多选 20 分，判断 10 分，主观题 60 分。');
 await page.locator('textarea.markdown').last().fill('原始分除以二，保留两位小数。');
 await page.locator('label.row input').first().fill('50');
 await page.locator('label.row input').first().press('Tab');
 await page.locator('.rule-line').filter({hasText:'公布榜单'}).locator('button').click();
 await page.locator('.rule-line').filter({hasText:'出分时立即开放'}).locator('button').click();
 const files=page.locator('input[type=file]');await files.nth(0).setInputFiles(pdf('原卷.pdf'));await files.nth(1).setInputFiles(pdf('答案.pdf'));
 await expect(page.getByText('原卷.pdf')).toBeVisible();await shot(page,'new');await page.getByText('创建并解析').click();
 await expect(page.getByText('分享考试')).toBeVisible({timeout:30000});
 await page.getByText('分享考试').click();const link=await page.getByLabel('考试链接').inputValue();await page.keyboard.press('Escape');
 const manage=page.url();
 const student=await browser.newPage({viewport:{width:1440,height:920}});
 student.on('pageerror',e=>{errors.push(e.message);console.log(e.message)});
 await login(student,'student');await student.goto(link);
 await student.getByText('开始考试',{exact:true}).click();await student.getByText('开始计时',{exact:true}).click();
 await expect(student.locator('.question')).toHaveCount(4);
 await student.getByLabel('第1题 B',{exact:true}).click();await student.getByLabel('第2题 A',{exact:true}).click();await student.getByLabel('第2题 C',{exact:true}).click();
 await student.getByLabel('第3题 A',{exact:true}).click();await expect(student.locator('.saved')).toHaveText('已保存');
 await shot(student,'answer');await student.getByText('暂停',{exact:true}).click();
 await expect(student.getByText('考试已暂停')).toBeVisible();
 await student.getByText('继续考试',{exact:true}).click();await expect(student.getByLabel('第1题 B',{exact:true})).toHaveAttribute('aria-pressed','true');
 await student.getByText('预览',{exact:true}).click();await expect(student.locator('canvas')).toBeVisible();await student.keyboard.press('Escape');
 await student.setViewportSize({width:390,height:844});await width(student);await shot(student,'answer-phone');
 await student.locator('.card-toggle').click();await expect(student.locator('.answer-card')).toBeVisible();await student.getByLabel('关闭答题卡').click();
 await student.locator('input[type=file]').first().setInputFiles(pdf('作答.pdf'));await expect(student.getByText('已上传，点击可替换')).toBeVisible();
 await student.locator('.sitbar').getByText('交卷',{exact:true}).click();await student.getByText('确认交卷',{exact:true}).click();
 await expect(student.getByText('答卷已提交')).toBeVisible();await page.goto(manage);
 await expect(page.getByRole('link',{name:'复核',exact:true})).toBeVisible({timeout:32000});await page.getByRole('link',{name:'复核',exact:true}).click();
 await expect(page.locator('.review-grid canvas')).toBeVisible();await shot(page,'review');
 const grade=page.locator('nz-input-number input').last();await grade.fill('50');await grade.press('Tab');await page.locator('textarea').last().fill('实验设计合理，需补充实验结论。');
 await expect(page.locator('.editor-footer')).toContainText('折算分 45');
 await page.getByText('确认并登记成绩').click();await page.locator('.ant-modal-footer .ant-btn-primary').click();
 await expect(student.locator('.stats')).toContainText('45');await expect(student.getByText('实验设计合理，需补充实验结论。')).toBeVisible();
 await expect(student.locator('.report')).toHaveCount(4);await width(student);await shot(student,'results');
 await page.getByText('成绩排名',{exact:true}).click();await expect(page.locator('tbody')).toContainText('student');
 await page.getByText('查看答卷',{exact:true}).click();await page.locator('nz-input-number input').last().fill('60');await page.locator('nz-input-number input').last().press('Tab');
 await expect(page.locator('.editor-footer')).toContainText('折算分 50');await page.getByText('确认并登记成绩').click();await page.locator('.ant-modal-footer .ant-btn-primary').click();
 await page.getByText('批量上传答卷',{exact:true}).click();
 await page.locator('.ant-modal input[type=file]').setInputFiles([pdf('other.pdf'),pdf('student.pdf')]);
 await expect(page.locator('.batch-row')).toHaveCount(2);
 await page.locator('.ant-modal').getByText(/上传并阅卷/).click();
 await page.locator('.ant-modal-footer .ant-btn-primary').last().click();
 await expect(page.getByText('已排队',{exact:true})).toBeVisible();await expect(page.getByText(/已有答卷，不会覆盖/)).toBeVisible();
 await student.reload();await expect(student.locator('.stats')).toContainText('50 / 50');
 expect(errors).toEqual([]);await student.close()
});
test('admin config hides saved keys from browser responses',async({page})=>{
 await login(page,'admin');await page.getByText('模型管理').first().click();
 await expect(page.getByText('添加模型',{exact:true})).toBeVisible();
 await page.getByText('添加模型',{exact:true}).click();
 const secret='local-'+Date.now();
 await page.getByPlaceholder('服务商提供的模型标识').fill('demo-'+Date.now());await page.getByPlaceholder('输入新密钥').fill(secret);
 await page.getByText('加密保存',{exact:true}).click();await expect(page.getByText('已配置',{exact:true}).first()).toBeVisible();
 const res=await page.request.get('/api/admin/models');expect(await res.text()).not.toContain(secret);
 await shot(page,'admin')
});
