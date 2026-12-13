import {
  Component,
  ElementRef,
  EventEmitter,
  Input,
  OnDestroy,
  Output,
  ViewChild,
  inject,
  NgZone,
} from '@angular/core';
import { FormsModule } from '@angular/forms';
import { NzButtonModule } from 'ng-zorro-antd/button';
import { NzInputModule } from 'ng-zorro-antd/input';
import { NzModalModule } from 'ng-zorro-antd/modal';
import { Editor, Node as TipNode } from '@tiptap/core';
import StarterKit from '@tiptap/starter-kit';
import { TableKit } from '@tiptap/extension-table';
import { Superscript } from '@tiptap/extension-superscript';
import { Subscript } from '@tiptap/extension-subscript';
import { RichView, typeset } from './rich-view';
import { clean, compactFigures, fragment, picture, serialize } from './format';
import { Api, Figure, Icon, MathText, Question, Rect } from './ui';

@Component({
  selector: 'mj-rich',
  imports: [FormsModule, NzInputModule, NzButtonModule, NzModalModule, Icon, RichView, MathText],
  templateUrl: './rich-edit.html',
})
export class RichEdit implements OnDestroy {
  @Input() value = '';
  @Output() valueChange = new EventEmitter<string>();
  @Input() label = '编辑内容';
  @Input() placeholder = '点击编辑';
  @Input() locked = false;
  @Input() markdown = false;
  @Input() exam = '';
  @Input() pages = 0;
  @Input() version = 0;
  @Input() question?: Question;
  @ViewChild('mount') mount?: ElementRef<HTMLElement>;
  api = inject(Api);
  private zone = inject(NgZone);
  active = false;
  editor?: Editor;
  figures: Figure[] = [];
  source = false;
  raw = '';
  issue = '';
  equation = false;
  formula = '';
  display = false;
  cropping = false;
  page = 1;
  rect: Rect = [0, 0, 0, 0];
  start?: [number, number];
  alt = '';
  loaded = false;
  failed = false;
  uploading = false;
  rowCount = 3;
  colCount = 3;
  askTable = false;
  get ready() {
    return this.rect[2] - this.rect[0] >= 5 && this.rect[3] - this.rect[1] >= 5;
  }
  get src() {
    return '/api/exams/' + this.exam + '/pages/' + this.page;
  }
  get selectedImage() {
    return this.editor?.getAttributes('questionFigure')['index'] as number | undefined;
  }
  open() {
    if (this.locked) return;
    this.figures = structuredClone(this.question?.figures || []);
    this.issue = '';
    this.raw = this.value || '';
    this.source = false;
    this.active = true;
  }
  private content(value: string) {
    const el = document.createElement('div');
    el.append(fragment(value));
    return el.innerHTML;
  }
  init() {
    const self = this;
    const FigureNode = TipNode.create({
      name: 'questionFigure',
      group: 'inline',
      inline: true,
      atom: true,
      draggable: true,
      addAttributes() {
        return { index: { default: 1, parseHTML: (el) => Number(el.dataset['figure']) } };
      },
      parseHTML() {
        return [{ tag: 'span[data-figure]' }];
      },
      renderHTML({ node }) {
        return ['span', { 'data-figure': node.attrs['index'] }];
      },
      addNodeView() {
        return ({ node }) => {
          const image = picture(self.exam, self.figures, node.attrs['index']);
          image.title = '点击选中，拖动移位或按 Delete 删除';
          return { dom: image };
        };
      },
    });
    const Formula = TipNode.create({
      name: 'judgeFormula',
      group: 'inline',
      inline: true,
      atom: true,
      addAttributes() {
        return {
          tex: { default: '', parseHTML: (el) => el.dataset['formula'] },
          display: { default: false, parseHTML: (el) => el.dataset['display'] === '1' },
        };
      },
      parseHTML() {
        return [{ tag: 'span[data-formula]' }];
      },
      renderHTML({ node }) {
        return [
          'span',
          { 'data-formula': node.attrs['tex'], 'data-display': node.attrs['display'] ? '1' : '0' },
        ];
      },
      addNodeView() {
        return ({ node, getPos, editor }) => {
          const el = document.createElement('span');
          el.className = 'equation';
          el.title = '双击修改公式';
          typeset(el, node.attrs['tex'], node.attrs['display']);
          el.ondblclick = () =>
            self.zone.run(() => {
              const pos = getPos();
              if (pos != null) editor.commands.setNodeSelection(pos);
              self.editFormula();
            });
          return { dom: el };
        };
      },
    });
    if (!this.mount) return;
    this.editor?.destroy();
    this.editor = new Editor({
      element: this.mount.nativeElement,
      injectCSS: false,
      extensions: [
        StarterKit.configure({
          link: false,
          heading: { levels: [1, 2, 3] },
          codeBlock: false,
          trailingNode: false,
        }),
        TableKit.configure({ table: { resizable: false } }),
        Superscript,
        Subscript,
        FigureNode,
        Formula,
      ],
      content: this.content(this.raw),
      autofocus: 'end',
      editorProps: {
        attributes: {
          'aria-label': this.label,
          role: 'textbox',
          'aria-multiline': 'true',
          spellcheck: 'false',
        },
        transformPastedHTML: (html) => {
          const host = document.createElement('div');
          host.append(clean(html));
          return host.innerHTML;
        },
        handlePaste: (_, event) => {
          const text = event.clipboardData?.getData('text/plain')?.trimEnd();
          if (!text?.includes('\t') || this.editor?.isActive('table')) return false;
          const rows = text.split(/\r?\n/).map((line) => line.split('\t'));
          const width = Math.max(...rows.map((r) => r.length));
          if (width > 50 || rows.length > 200) {
            this.issue = '表格一次最多粘贴 200 行和 50 列。';
            return true;
          }
          this.editor
            ?.chain()
            .focus()
            .insertContent({
              type: 'table',
              content: rows.map((r, i) => ({
                type: 'tableRow',
                content: Array.from({ length: width }, (_, j) => ({
                  type: i ? 'tableCell' : 'tableHeader',
                  content: [{ type: 'paragraph', content: r[j] ? [{ type: 'text', text: r[j] }] : [] }],
                })),
              })),
            })
            .run();
          return true;
        },
      },
    });
  }
  toggle() {
    if (!this.editor) return;
    if (this.source) this.editor.commands.setContent(this.content(this.raw));
    else this.raw = serialize(this.editor.getHTML(), true);
    this.source = !this.source;
  }
  apply() {
    if (!this.editor) return;
    const value = this.source ? this.raw : serialize(this.editor.getHTML(), this.markdown);
    this.valueChange.emit(value);
    if (this.question) {
      this.question.figures = this.figures;
      compactFigures(this.question);
    }
    this.close();
  }
  close() {
    this.editor?.destroy();
    this.editor = undefined;
    this.active = false;
    this.equation = false;
    this.cropping = false;
    this.askTable = false;
  }
  ngOnDestroy() {
    this.editor?.destroy();
  }
  editFormula() {
    const attrs = this.editor?.getAttributes('judgeFormula');
    this.formula = attrs?.['tex'] || '';
    this.display = !!attrs?.['display'];
    this.equation = true;
  }
  applyFormula() {
    const tex = this.formula.trim();
    if (!tex) return;
    this.editor
      ?.chain()
      .focus()
      .insertContent({ type: 'judgeFormula', attrs: { tex, display: this.display } })
      .run();
    this.equation = false;
  }
  setPage(n: number) {
    this.page = n;
    this.loaded = false;
    this.failed = false;
    this.rect = [0, 0, 0, 0];
    this.start = undefined;
  }
  crop() {
    const f = this.selectedImage && this.figures[this.selectedImage - 1];
    this.setPage(f ? f.page : this.question?.page || 1);
    if (f) this.rect = [...f.rect];
    this.alt = f ? f.alt : '';
    this.cropping = true;
    this.issue = '';
  }
  point(e: PointerEvent): [number, number] {
    const box = (e.currentTarget as HTMLElement).getBoundingClientRect();
    const coord = (v: number) => Math.round(Math.min(1000, Math.max(0, 1000 * v)));
    return [coord((e.clientX - box.x) / box.width), coord((e.clientY - box.y) / box.height)];
  }
  begin(e: PointerEvent) {
    if (!this.loaded || !e.isPrimary || this.uploading) return;
    e.preventDefault();
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    this.start = this.point(e);
    this.move(e);
  }
  move(e: PointerEvent) {
    if (!this.start || !e.isPrimary) return;
    const [x, y] = this.point(e);
    const [a, b] = this.start;
    this.rect = [Math.min(x, a), Math.min(y, b), Math.max(x, a), Math.max(y, b)];
  }
  async cut() {
    if (!this.ready || !this.loaded || this.uploading) return;
    this.uploading = true;
    try {
      const figure = await this.api.post<Figure>('/exams/' + this.exam + '/figures', {
        version: this.version,
        page: this.page,
        rect: this.rect,
      });
      figure.alt = this.alt.trim() || '试题插图';
      const index = this.figures.push(figure);
      this.editor?.chain().focus().insertContent({ type: 'questionFigure', attrs: { index } }).run();
      this.cropping = false;
      this.issue = '';
    } catch (e) {
      this.issue = this.api.message(e);
    } finally {
      this.uploading = false;
    }
  }
  insertTable() {
    this.editor
      ?.chain()
      .focus()
      .insertTable({
        rows: Math.min(50, Math.max(1, Math.floor(this.rowCount || 3))),
        cols: Math.min(20, Math.max(1, Math.floor(this.colCount || 3))),
        withHeaderRow: true,
      })
      .run();
    this.askTable = false;
  }
}
