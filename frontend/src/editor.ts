import { RichView } from './rich-view';
import { RichEdit } from './rich-edit';
import { compactFigures } from './format';
import { Component, Input, inject } from '@angular/core';
import { FormsModule } from '@angular/forms';
import { NzSelectModule } from 'ng-zorro-antd/select';
import { NzInputModule } from 'ng-zorro-antd/input';
import { NzButtonModule } from 'ng-zorro-antd/button';
import { NzInputNumberModule } from 'ng-zorro-antd/input-number';
import { NzPopconfirmModule } from 'ng-zorro-antd/popconfirm';
import { NzModalModule } from 'ng-zorro-antd/modal';
import { Icon, Question, Kind, kinds, letter, Api, BankEntry, PdfViewer } from './ui';
@Component({
  selector: 'mj-editor',
  imports: [
    FormsModule,
    Icon,
    NzInputModule,
    NzInputNumberModule,
    NzSelectModule,
    NzButtonModule,
    NzPopconfirmModule,
    NzModalModule,
    RichView,
    RichEdit,
    PdfViewer,
  ],
  templateUrl: './editor.html',
})
export class Editor {
  @Input() exam = '';
  @Input() pages = 0;
  @Input() version = 0;
  @Input() questions: Question[] = [];
  @Input() locked = false;
  letter = letter;
  kinds = kinds;
  types = Object.keys(kinds) as Kind[];
  bank = false;
  items: BankEntry[] = [];
  api = inject(Api);
  term = '';
  comparing?: Question;
  source: 'paper' | 'key' = 'paper';
  get pending() {
    return this.questions.flatMap((q, i) => (q.uncertain ? [i] : []));
  }
  get pendingKeys() {
    return this.pending.filter((i) => this.questions[i].key_check);
  }
  needsAnswer(q: Question) {
    return q.kind === 'written' ? !q.rubric.trim() : !q.correct.length;
  }
  get imageCount() {
    return this.questions.reduce((n, q) => n + (q.figures?.length || 0), 0);
  }
  jump(i: number) {
    this.comparing = this.questions[i];
    this.source = this.comparing?.key_check && this.comparing.key_pages?.length ? 'key' : 'paper';
    requestAnimationFrame(() => {
      const card = document.getElementById('edit-q-' + (i + 1));
      card?.focus({ preventScroll: true });
      card?.scrollIntoView({ block: 'start' });
    });
  }
  next(i: number) {
    const targets = this.pending.filter((n) => n !== i);
    if (targets.length) this.jump(targets.find((n) => n > i) ?? targets[0]);
  }
  compare(q: Question) {
    this.comparing = this.comparing === q ? undefined : q;
    this.source = q.key_check && q.key_pages?.length ? 'key' : 'paper';
  }
  get filtered() {
    return this.items.filter((b) =>
      (b.title + b.question.text).toLowerCase().includes(this.term.toLowerCase())
    );
  }
  async open() {
    try {
      this.items = (await this.api.get<{ items: BankEntry[] }>('/bank')).items;
      this.bank = true;
    } catch (e) {
      this.api.fail(e);
    }
  }
  relabel(q: Question, label: string) {
    const old = q.source_no;
    const next = label.trim();
    if (
      old &&
      next &&
      old !== next &&
      q.kind !== 'written' &&
      this.questions.filter((it) => it.source_no === old).length === 1
    ) {
      for (const parent of this.questions)
        if (parent.kind === 'written')
          parent.text = parent.text.replaceAll('【客观题 ' + old + '】', '【客观题 ' + next + '】');
    }
    q.source_no = next;
  }
  linked(q: Question) {
    return this.questions.flatMap((item, i) =>
      item.kind !== 'written' && item.source_no && q.text.includes('【客观题 ' + item.source_no + '】')
        ? [i]
        : []
    );
  }
  add(item?: Question, source = '', parts: Question[] = []) {
    if (item) {
      for (const origin of [item, ...parts]) {
        const copied = structuredClone(origin);
        copied.page = undefined;
        copied.key_pages = [];
        copied.figures?.forEach((f) => (f.origin = source));
        this.questions.push(copied);
      }
    } else
      this.questions.push({
        kind: 'single',
        text: '',
        points: 5,
        partial: 0,
        options: ['', '', '', ''],
        correct: [],
        rubric: '',
      });
    this.bank = false;
  }
  removeOption(q: Question) {
    q.options.pop();
    q.correct = [];
    if (q.key_check) q.uncertain = true;
    compactFigures(q);
  }
  change(q: Question, kind: Kind) {
    q.kind = kind;
    if (q.key_check) q.uncertain = true;
    q.correct = [];
    q.partial = 0;
    q.options =
      kind === 'written'
        ? []
        : kind === 'bool'
          ? ['正确', '错误']
          : q.options.length
            ? q.options
            : ['', '', '', ''];
    compactFigures(q);
  }
  toggle(q: Question, l: string) {
    if (q.key_check) q.uncertain = true;
    q.correct = q.correct.includes(l)
      ? q.correct.filter((k) => k !== l)
      : q.kind === 'multi'
        ? [...q.correct, l].sort()
        : [l];
  }
  move(i: number, d: number) {
    this.questions.splice(i + d, 0, ...this.questions.splice(i, 1));
  }
}
