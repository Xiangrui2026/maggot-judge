import { addTextLayer } from './report-text';
import { PDFDocument, PageSizes } from 'pdf-lib';
import html2canvas from 'html2canvas-pro';
import { fragment, picture } from './format';
import { typeset } from './rich-view';
import { Score, Report, letter, kinds, stamp, pad, Figure } from './ui';

// A separate document is built from the student's result. No surrounding
// administration controls, navigation or leaderboard rows are copied.
function el(tag: string, cls: string, text?: string | number) {
  const node = document.createElement(tag);
  node.className = cls;
  if (text != null) node.textContent = String(text);
  return node;
}
function section(cls: string, ...nodes: HTMLElement[]) {
  const n = el('div', cls);
  n.append(...nodes);
  return n;
}
function rich(value: string, exam = '', figures?: Figure[]) {
  const wrap = el('div', 'rich-view');
  const body = fragment(value);
  for (const node of body.querySelectorAll<HTMLElement>('[data-formula]')) {
    typeset(node, node.dataset['formula'] || '', node.dataset['display'] === '1');
  }
  for (const node of body.querySelectorAll<HTMLElement>('[data-figure]')) {
    const n = Number(node.dataset['figure']);
    if (!figures?.[n - 1]) throw new Error('配图编号无效，请联系教师核对试题。');
    node.replaceWith(picture(exam, figures, n));
  }
  wrap.append(body);
  return wrap;
}
function intro(s: Score, name: string) {
  const title = el('h1', '', s.exam.settings.title);
  const data = section(
    'rp-meta',
    el('span', '', name),
    el('span', '', s.submitted ? '交卷于 ' + stamp(s.submitted, true) : ''),
    el('span', '', s.exam.author + ' · 出卷')
  );
  const score = section('rp-score-value', el('span', '', s.score), el('span', '', ' / ' + s.max));
  const hero = section(
    'rp-hero',
    section('rp-score', el('div', '', '我的成绩'), score),
    ...[
      ['当前名次', '#' + s.rank],
      ['客观题原始分', s.objective],
      ['主观题原始分', s.written],
    ].map(([k, v]) => section('rp-sub', el('div', '', k), el('b', '', v)))
  );
  const box = section('rp-intro', el('div', 'rp-kicker', '个人成绩报告'), title, data, hero);
  if (s.report?.length) {
    const list = el('div', 'rp-bars');
    for (const written of [false, true]) {
      const rows = s.report.filter((q) => (q.question.kind === 'written') === written);
      if (!rows.length) continue;
      const obtained = Math.round(rows.reduce((n, q) => n + q.points, 0) * 100) / 100;
      const max = Math.round(rows.reduce((n, q) => n + q.question.points, 0) * 100) / 100;
      const pct = Math.round((obtained / max) * 1000) / 10;
      const bar = el('div', 'rp-fill');
      bar.style.width = pct + '%';
      list.append(
        section(
          'rp-bar-row' + (written ? ' written' : ''),
          el('b', '', written ? '主观题' : '客观题'),
          section('rp-track', bar),
          el('span', 'rp-percent', pct + '%'),
          el('span', 'rp-raw', obtained + ' / ' + max)
        )
      );
    }
    box.append(list);
  } else {
    box.append(el('div', 'rp-note', '逐题分析将在考试截止后开放。届时可重新导出完整报告。'));
  }
  box.append(
    el(
      'div',
      'rp-caption',
      '名次按导出时已登记的成绩计算，同分并列。' + (s.exam.settings.maximum ? '总分按本场折算规则核算。' : '')
    )
  );
  return box;
}
function question(q: Report, exam: string) {
  const node = el('article', 'rp-question');
  node.dataset['question'] = String(q.number);
  node.append(
    section(
      'rp-heading',
      el('b', 'rp-num', pad(q.number)),
      el(
        'b',
        'rp-kind',
        kinds[q.question.kind] + (q.question.source_no ? ' · 原卷 ' + q.question.source_no : '')
      ),
      el(
        'span',
        'rp-earned' + (q.points === q.question.points ? ' full' : ''),
        q.points + ' / ' + q.question.points + ' 分'
      )
    )
  );
  node.append(rich(q.question.text, exam, q.question.figures));
  if (q.correct) {
    for (const [j, opt] of q.question.options.entries()) {
      const l = letter(j);
      const state = q.correct.includes(l) ? ' correct' : q.answer.includes(l) ? ' wrong' : '';
      node.append(section('rp-choice' + state, el('b', '', l), rich(opt, exam, q.question.figures)));
    }
    node.append(
      section(
        'rp-answers',
        el('span', '', '我的选择　' + (q.answer.join('、') || '未作答')),
        el('b', '', '正确答案　' + q.correct.join('、'))
      )
    );
  }
  node.append(section('rp-feedback', el('b', '', '解题分析'), rich(q.comment || '暂无分析')));
  return node;
}
function blocks(s: Score, name: string) {
  const items = [intro(s, name)];
  if (s.calculation) {
    const c = s.calculation;
    const panel = section(
      'rp-conversion',
      el('h2', '', '分数折算'),
      el('b', '', '原始分 ' + s.raw + '　→　计入总分 ' + c.score)
    );
    for (const row of c.parts)
      panel.append(section('rp-part', el('span', '', row.label), el('b', '', row.points + ' 分')));
    panel.append(rich(c.explanation));
    items.push(panel);
  }
  for (const row of s.report || []) items.push(question(row, s.exam.id));
  return items;
}
const pageHeight = 949;
function sheet(master: HTMLElement, n: number, title: string) {
  const box = el('div', 'rp-page');
  const mark = document.createElement('img');
  mark.src = '/mark.svg';
  mark.alt = '';
  const top = section(
    'rp-header',
    mark,
    el('b', '', 'Maggot Judge'),
    el('span', '', '考试分析  /  ' + (n === 1 ? '个人报告' : title))
  );
  const body = el('div', 'rp-content');
  const foot = section(
    'rp-foot',
    el('span', '', '仅供本人查阅   ·   ' + stamp(Date.now() / 1000, true) + ' 导出'),
    el('span', 'rp-count')
  );
  box.append(top, body, foot);
  master.append(box);
  return body;
}
function boundaries(node: HTMLElement) {
  const y = node.getBoundingClientRect().top;
  const spans: { a: number; b: number }[] = [];
  function add(box: DOMRect) {
    if (box.height > 0 && box.height < pageHeight - 6)
      spans.push({ a: box.top - y - 1, b: box.bottom - y + 1 });
  }
  for (const b of node.querySelectorAll(
    'tr,img,.katex,.rp-heading,.rp-answers,.rp-choice,.rp-hero,.rp-part,.rp-feedback'
  ))
    add(b.getBoundingClientRect());
  const text = document.createTreeWalker(node, NodeFilter.SHOW_TEXT);
  const range = document.createRange();
  while (text.nextNode()) {
    range.selectNodeContents(text.currentNode);
    for (const b of range.getClientRects()) add(b);
  }
  return (start: number, limit: number) => {
    let end = limit;
    for (let attempt = 0; attempt < 128; attempt++) {
      let next = end;
      for (const { a, b } of spans) if (a < end && b > end) next = Math.min(next, Math.floor(a));
      if (next === end) break;
      if (next <= start + 40) return limit;
      end = next;
    }
    return end;
  };
}
function pages(stage: HTMLElement, items: HTMLElement[], title: string) {
  const all: HTMLElement[] = [];
  const next = () => {
    const body = sheet(stage, all.length + 1, title);
    all.push(body.parentElement!);
    return body;
  };
  let current = next();
  let used = 0;
  for (const item of items) {
    const h = Math.ceil(item.getBoundingClientRect().height) + 2;
    if (used && h > pageHeight - used && (h <= pageHeight || pageHeight - used < 240)) {
      current = next();
      used = 0;
    }
    if (h <= pageHeight - used) {
      current.append(item);
      used += h + 22;
      continue;
    }
    // Keep short questions together, and split long questions only between
    // visible lines, table rows and diagrams. Never trim a remainder.
    const cut = boundaries(item);
    let offset = 0;
    while (offset < h) {
      if (offset > 0) {
        const label = item.dataset['question'];
        const continuation = el(
          'div',
          'rp-continuation',
          label ? '第 ' + label + ' 题 · 续' : '分数折算 · 续'
        );
        current.append(continuation);
        used += Math.ceil(continuation.getBoundingClientRect().height) + 22;
      }
      const limit = Math.min(h, offset + pageHeight - used);
      const end = limit === h ? h : cut(offset, limit);
      const viewport = el('div', 'rp-slice');
      viewport.style.height = end - offset + 'px';
      const clone = item.cloneNode(true) as HTMLElement;
      clone.style.position = 'relative';
      clone.style.top = -offset + 'px';
      viewport.append(clone);
      current.append(viewport);
      used += end - offset + 22;
      offset = end;
      if (offset < h) {
        current = next();
        used = 0;
      }
    }
    item.remove();
  }
  all.forEach((p, i) => {
    p.querySelector('.rp-count')!.textContent = pad(i + 1) + '   /   ' + pad(all.length);
  });
  return all;
}
async function waitImages(root: HTMLElement) {
  try {
    await Promise.all(Array.from(root.querySelectorAll('img'), (v) => v.decode()));
  } catch {
    throw new Error('配图未能加载，请刷新成绩后重试。');
  }
}
export async function exportReport(s: Score, username: string, progress: (v: string) => void) {
  const stage = el('div', 'rp-stage');
  stage.setAttribute('aria-hidden', 'true');
  document.body.append(stage);
  try {
    const measure = el('div', 'rp-measure');
    stage.append(measure);
    const items = blocks(s, username);
    measure.append(...items);
    await waitImages(measure);
    await document.fonts.ready;
    for (const tbl of measure.querySelectorAll<HTMLElement>('table,.katex-display')) {
      if (tbl.scrollWidth > measure.clientWidth) {
        const ratio = (measure.clientWidth - 2) / tbl.scrollWidth;
        tbl.style.fontSize =
          Math.max(8, Math.floor(parseFloat(getComputedStyle(tbl).fontSize) * ratio)) + 'px';
        if (tbl.tagName === 'TABLE') {
          tbl.classList.add('rp-wide');
        }
        if (tbl.scrollWidth > measure.clientWidth) {
          const ratio = (measure.clientWidth - 2) / tbl.scrollWidth;
          const holder = el('div', 'rp-fit');
          holder.style.height = Math.ceil(tbl.offsetHeight * ratio + 16) + 'px';
          tbl.replaceWith(holder);
          holder.append(tbl);
          tbl.style.transformOrigin = 'top left';
          tbl.style.transform = 'scale(' + ratio + ')';
        }
      }
    }
    const leaves = pages(stage, items, s.exam.settings.title);
    measure.remove();
    await waitImages(stage);
    const file = await PDFDocument.create();
    file.setTitle(s.exam.settings.title + ' · 个人成绩报告');
    file.setAuthor('Maggot Judge');
    const [w, h] = PageSizes.A4;
    for (const [i, leaf] of leaves.entries()) {
      progress('正在导出 ' + (i + 1) + ' / ' + leaves.length);
      const canvas = await html2canvas(leaf, {
        backgroundColor: '#ffffff',
        scale: 2,
        logging: false,
        windowWidth: 1200,
        windowHeight: 1300,
        useCORS: false,
        allowTaint: false,
        imageTimeout: 20000,
        ignoreElements: (node) =>
          node.tagName === 'MJ-ROOT' || (node.classList.contains('rp-page') && node !== leaf),
      });
      const blob = await new Promise<Blob | null>((ok) => canvas.toBlob(ok, 'image/jpeg', 0.95));
      canvas.width = canvas.height = 0;
      if (!blob) throw new Error('无法生成 PDF 页面，请关闭其他标签页后重试。');
      const image = await file.embedJpg(await blob.arrayBuffer());
      const page = file.addPage([w, h]);
      page.drawImage(image, { x: 0, y: 0, width: w, height: h });
      addTextLayer(page, leaf);
      leaf.remove();
    }
    const bytes = await file.save();
    const url = URL.createObjectURL(new Blob([new Uint8Array(bytes)], { type: 'application/pdf' }));
    const link = document.createElement('a');
    link.href = url;
    link.download =
      (s.exam.settings.title
        .replace(/[\\/:*?"<>|]/g, '_')
        .trim()
        .slice(0, 80) || '考试') + '-个人成绩报告.pdf';
    document.body.append(link);
    link.click();
    link.remove();
    window.setTimeout(() => URL.revokeObjectURL(url), 60000);
  } finally {
    stage.remove();
  }
}
