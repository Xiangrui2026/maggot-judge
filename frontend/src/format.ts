import DOMPurify from 'dompurify';
import { marked } from 'marked';
import type { Figure, Question } from './ui';

// The same allow-list is used for pasted content, edited text, and model output.
// External media and arbitrary attributes never become DOM nodes in a question.
const tags = [
  'p',
  'br',
  'strong',
  'b',
  's',
  'del',
  'i',
  'em',
  'u',
  'sup',
  'sub',
  'ul',
  'ol',
  'li',
  'h1',
  'h2',
  'h3',
  'h4',
  'blockquote',
  'code',
  'pre',
  'hr',
  'table',
  'thead',
  'tbody',
  'tfoot',
  'tr',
  'th',
  'td',
  'colgroup',
  'col',
];
export function clean(html: string): DocumentFragment {
  const parsed =
    DOMPurify.sanitize(html, {
      ALLOWED_TAGS: tags,
      ALLOWED_ATTR: ['rowspan', 'colspan', 'start'],
      ALLOW_DATA_ATTR: false,
      ALLOW_ARIA_ATTR: false,
      RETURN_DOM_FRAGMENT: true,
    }) ?? document.createDocumentFragment();
  for (const cell of parsed.querySelectorAll('[colspan],[rowspan]')) {
    for (const key of ['rowspan', 'colspan']) {
      const n = Number(cell.getAttribute(key));
      if (!Number.isInteger(n) || n < 1 || n > 100) cell.removeAttribute(key);
    }
  }
  return parsed;
}

const special = /(\[\[图[1-9]\d?\]\]|\$\$[\s\S]*?\$\$|\$[^$\n]+\$|\\\([\s\S]*?\\\)|\\\[[\s\S]*?\\\])/g;
export function fragment(raw: string) {
  const tokens: string[] = [];
  // Protect TeX grouping, table pipes and backslashes from Markdown tokenization.
  const safe = raw
    .replace(/[\uE000\uE001]/g, '')
    .replace(special, (s) => '\uE000' + (tokens.push(s) - 1) + '\uE001');
  const normalized = safe.replace(
    /<\/?(?:img|video|audio|iframe|link|script|object|svg|source|style)\b[^>]*>/gi,
    ''
  );
  const html = marked.parse(normalized, {
    async: false,
    breaks: true,
    gfm: true,
    renderer: Object.assign(new marked.Renderer(), {
      image: ({ text }: { text: string }) => text.replace(/</g, '&lt;'),
    }),
  });
  const dom = clean(html);
  if (!tokens.length) return dom;
  const tree = document.createTreeWalker(dom, NodeFilter.SHOW_TEXT);
  const texts: Text[] = [];
  while (tree.nextNode())
    if (tree.currentNode.textContent?.includes('\uE000')) texts.push(tree.currentNode as Text);
  for (const node of texts) {
    const out = document.createDocumentFragment();
    for (const chunk of node.data.split(/(\uE000\d+\uE001)/g)) {
      if (!chunk.startsWith('\uE000')) {
        out.append(chunk);
        continue;
      }
      const raw = tokens[Number(chunk.slice(1, -1))];
      if (!raw) continue;
      const span = document.createElement('span');
      if (raw.startsWith('[[图')) span.dataset['figure'] = raw.slice(3, -2);
      else {
        const display = raw.startsWith('$$') || raw.startsWith('\\[');
        const n = display || raw.startsWith('\\(') ? 2 : 1;
        span.dataset['formula'] = raw.slice(n, -n);
        span.dataset['display'] = display ? '1' : '0';
      }
      out.append(span);
    }
    node.replaceWith(out);
  }
  return dom;
}
export function figureSrc(exam: string, f: Figure) {
  return '/api/exams/' + encodeURIComponent(f.origin || exam) + '/figures/' + encodeURIComponent(f.id);
}
export function picture(exam: string, figures: Figure[] | undefined, index: number) {
  const f = figures?.[index - 1];
  const image = document.createElement('img');
  image.className = 'paper-figure';
  image.alt = f?.alt || '试题插图 ' + index;
  if (f) {
    image.src = figureSrc(exam, f);
    image.decoding = 'async';
    image.title = '查看大图';
  }
  return image;
}

export function compactFigures(q: Question) {
  const list = q.figures || [];
  const used = new Map<number, number>();
  const reorder = (value: string) =>
    value.replace(/\[\[图([1-9]\d?)\]\]/g, (raw, n) => {
      const num = Number(n);
      if (!list[num - 1]) return raw;
      if (!used.has(num)) used.set(num, used.size + 1);
      return '[[图' + used.get(num) + ']]';
    });
  q.text = reorder(q.text);
  q.options = q.options.map(reorder);
  q.figures = Array.from(used.keys()).map((i) => list[i - 1]);
}

// Markdown is kept for grading instructions. HTML tables retain merged cells.
export function serialize(html: string, markdown: boolean) {
  const content = document.createElement('template');
  content.innerHTML = html;
  for (const atom of content.content.querySelectorAll('span[data-figure],span[data-formula]')) {
    const { figure, formula, display } = (atom as HTMLElement).dataset;
    const fence = display === '1' ? '$$' : '$';
    atom.replaceWith(document.createTextNode(figure ? '[[图' + figure + ']]' : fence + formula + fence));
  }
  const root = document.createElement('div');
  root.append(clean(content.innerHTML));
  // Tiptap always emits one empty paragraph for a blank field.
  if (!root.textContent?.trim() && !root.querySelector('table,hr')) return '';
  if (!markdown) {
    if (
      root.children.length === 1 &&
      root.firstElementChild?.tagName === 'P' &&
      !root.firstElementChild.childElementCount
    )
      return root.textContent || '';
    return root.innerHTML;
  }
  function md(node: Node): string {
    if (node.nodeType === Node.TEXT_NODE) return node.textContent || '';
    if (!(node instanceof HTMLElement)) return '';
    const s = Array.from(node.childNodes).map(md).join('');
    switch (node.tagName) {
      case 'BR':
        return '\n';
      case 'P':
        return s + '\n\n';
      case 'H1':
      case 'H2':
      case 'H3':
      case 'H4':
        return '#'.repeat(+node.tagName.slice(1)) + ' ' + s + '\n\n';
      case 'STRONG':
      case 'B':
        return '**' + s + '**';
      case 'I':
      case 'EM':
        return '*' + s + '*';
      case 'S':
      case 'DEL':
        return '~~' + s + '~~';
      case 'UL':
      case 'OL':
        return (
          Array.from(node.children)
            .map(
              (li, i) =>
                (node.tagName === 'OL' ? i + 1 + '. ' : '- ') + md(li).trim().replaceAll('\n', '\n  ')
            )
            .join('\n') + '\n\n'
        );
      case 'BLOCKQUOTE':
        return (
          s
            .trim()
            .split('\n')
            .map((l) => '> ' + l)
            .join('\n') + '\n\n'
        );
      case 'TABLE': {
        if (node.querySelector('[rowspan],[colspan]')) return node.outerHTML + '\n\n';
        const rows = Array.from((node as HTMLTableElement).rows);
        if (!rows.length) return '';
        const parts = rows.map(
          (row) =>
            '| ' +
            Array.from(row.cells)
              .map((c) => md(c).trim().replaceAll('|', '\\|').replaceAll('\n', '<br>'))
              .join(' | ') +
            ' |'
        );
        parts.splice(1, 0, '| ' + '--- | '.repeat(rows[0].cells.length).trim());
        return parts.join('\n') + '\n\n';
      }
      case 'SUP':
      case 'SUB':
      case 'U':
        return node.outerHTML;
      default:
        return s;
    }
  }
  return md(root).trim();
}
