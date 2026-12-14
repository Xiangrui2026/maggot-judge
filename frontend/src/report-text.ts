import type { PDFPage } from 'pdf-lib';

// The visual layer is rendered by the browser, including equations and CJK fonts.
// Encode the same visible lines as searchable text without uploading the document,
// installing fonts or redistributing system font files. Each simple Type 3 font
// maps up to 240 distinct characters to an empty glyph with an explicit advance.
type Line = { text: string; left: number; top: number; right: number; height: number };
function lines(leaf: HTMLElement) {
  const visible: Line[] = [];
  const root = leaf.getBoundingClientRect();
  const tree = document.createTreeWalker(leaf, NodeFilter.SHOW_TEXT);
  const expressions = new Set<HTMLElement>();
  const range = document.createRange();
  while (tree.nextNode()) {
    const node = tree.currentNode as Text;
    if (!node.data.trim()) continue;
    const parent = node.parentElement!;
    // A tall question may be clipped on either side of a page break. Exclude
    // everything outside this slice, including text from adjacent pages.
    const clip = parent.closest('.rp-slice')?.getBoundingClientRect() ?? root;
    const inView = (box: DOMRect) => {
      const center = (box.top + box.bottom) / 2;
      return (
        box.width > 0 &&
        box.height > 0 &&
        center >= clip.top &&
        center < clip.bottom &&
        box.right > root.left &&
        box.left < root.right
      );
    };
    const expression = parent.closest<HTMLElement>('[data-formula]');
    if (expression) {
      if (expressions.has(expression)) continue;
      expressions.add(expression);
      const box = (expression.querySelector('.katex') || expression).getBoundingClientRect();
      const text = expression.dataset['formula']?.trim();
      if (text && inView(box))
        visible.push({ text, left: box.left, top: box.top, right: box.right, height: box.height });
      continue;
    }
    range.selectNodeContents(node);
    if (!Array.from(range.getClientRects()).some(inView)) continue;
    let line: Line | undefined;
    let i = 0;
    for (const ch of node.data) {
      range.setStart(node, i);
      i += ch.length;
      range.setEnd(node, i);
      const box = range.getBoundingClientRect();
      if (!inView(box) || ch.charCodeAt(0) < 32) continue;
      if (!line || Math.abs(box.top - line.top) > 1 || box.left < line.left || box.left - line.right > 3) {
        line = { text: ch, left: box.left, top: box.top, right: box.right, height: box.height };
        visible.push(line);
      } else {
        line.text += ch;
        line.right = Math.max(line.right, box.right);
      }
    }
  }
  return visible;
}
function hex(n: number, width = 2) {
  return n.toString(16).padStart(width, '0').toUpperCase();
}
// CMap destinations are UTF-16BE, including surrogate pairs for supplementary characters.
function cmap(chars: string[]) {
  const pairs = chars.map(
    (ch, i) =>
      '<' +
      hex(i + 1) +
      '> <' +
      ch
        .split('')
        .map((c) => hex(c.charCodeAt(0), 4))
        .join('') +
      '>'
  );
  const groups: string[] = [];
  for (let i = 0; i < pairs.length; i += 100) {
    const chunk = pairs.slice(i, i + 100);
    groups.push(chunk.length + ' beginbfchar', ...chunk, 'endbfchar');
  }
  return [
    '/CIDInit /ProcSet findresource begin',
    '12 dict begin',
    'begincmap',
    '/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def',
    '/CMapName /Judge-UCS def',
    '/CMapType 2 def',
    '1 begincodespacerange',
    '<00> <FF>',
    'endcodespacerange',
    ...groups,
    'endcmap',
    'CMapName currentdict /CMap defineresource pop',
    'end',
    'end',
    '',
  ].join('\n');
}
export function addTextLayer(page: PDFPage, leaf: HTMLElement) {
  const rect = leaf.getBoundingClientRect();
  const sx = page.getWidth() / rect.width;
  const sy = page.getHeight() / rect.height;
  const items = lines(leaf);
  const chars = Array.from(new Set(items.flatMap((l) => Array.from(l.text))));
  if (!chars.length) return;
  const ctx = page.doc.context;
  const blank = ctx.register(ctx.flateStream('1000 0 d0\n'));
  const codes = new Map<string, { font: string; code: string }>();
  for (let i = 0; i < chars.length; i += 240) {
    const chunk = chars.slice(i, i + 240);
    const names = chunk.map((_, i) => 'c' + (i + 1));
    const font = ctx.register(
      ctx.obj({
        Type: 'Font',
        Subtype: 'Type3',
        FontBBox: [0, -180, 1000, 820],
        FontMatrix: [0.001, 0, 0, 0.001, 0, 0],
        CharProcs: Object.fromEntries(names.map((n) => [n, blank])),
        Resources: {},
        Encoding: { Type: 'Encoding', Differences: [1, ...names] },
        FirstChar: 1,
        LastChar: chunk.length,
        Widths: chunk.map(() => 1000),
        ToUnicode: ctx.register(ctx.flateStream(cmap(chunk))),
      })
    );
    const key = page.node.newFontDictionary('Report', font).toString();
    chunk.forEach((c, n) => codes.set(c, { font: key, code: hex(n + 1) }));
  }
  const stream = ['q', 'BT', '3 Tr'];
  let last = '';
  for (const line of items) {
    const word = Array.from(line.text);
    const width = ((line.right - line.left) * sx) / word.length;
    const height = line.height * sy;
    const y = (rect.bottom - line.top) * sy - height * 0.81;
    for (let i = 0; i < word.length;) {
      const x = (line.left - rect.left) * sx + width * i;
      const { font } = codes.get(word[i])!;
      let body = '';
      while (i < word.length && codes.get(word[i])!.font === font) body += codes.get(word[i++])!.code;
      if (font !== last) {
        stream.push(font + ' 1 Tf');
        last = font;
      }
      stream.push(
        [
          width.toFixed(4),
          '0',
          '0',
          height.toFixed(3),
          x.toFixed(3),
          y.toFixed(3),
          'Tm',
          '<' + body + '>',
          'Tj',
        ].join(' ')
      );
    }
  }
  stream.push('ET', 'Q', '');
  page.node.addContentStream(ctx.register(ctx.flateStream(stream.join('\n'))));
}
