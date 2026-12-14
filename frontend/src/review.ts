import { describePulse } from './stream';
import { RichView } from './rich-view';
import { RichEdit } from './rich-edit';
import { Component, inject, ChangeDetectorRef, ViewChild } from '@angular/core';
import { FormsModule } from '@angular/forms';
import { ActivatedRoute, RouterLink, Router } from '@angular/router';
import { NzButtonModule } from 'ng-zorro-antd/button';
import { NzInputNumberModule } from 'ng-zorro-antd/input-number';
import { NzInputModule } from 'ng-zorro-antd/input';
import { NzAlertModule } from 'ng-zorro-antd/alert';
import { NzSpinModule } from 'ng-zorro-antd/spin';
import { NzModalModule } from 'ng-zorro-antd/modal';
import {
  Api,
  Attempt,
  Icon,
  PdfViewer,
  paperLinks,
  Marks,
  letter,
  select,
  kinds,
  total,
  Calculation,
  Question,
  stamp,
} from './ui';
@Component({
  selector: 'mj-review',
  imports: [
    RichView,
    RichEdit,
    FormsModule,
    RouterLink,
    Icon,
    PdfViewer,
    NzButtonModule,
    NzInputNumberModule,
    NzAlertModule,
    NzModalModule,
    NzSpinModule,
    NzInputModule,
  ],
  templateUrl: './review.html',
})
export class Review {
  private changes = inject(ChangeDetectorRef);
  api = inject(Api);
  route = inject(ActivatedRoute);
  router = inject(Router);
  path = '/attempts/' + this.route.snapshot.params['id'] + '/review';
  a?: Attempt;
  stamp = stamp;
  links = paperLinks([]);
  scanConfirmed = false;
  scanLabels = {
    read: '已识别',
    blank: '空白',
    conflict: '多处冲突',
    missing: '未定位',
    unclear: '识别不清',
  };
  @ViewChild('paperView') paperView?: PdfViewer;
  get needsConfirmation() {
    const a = this.a;
    return (
      !!a &&
      a.state !== 'graded' &&
      !!a.paperAnswers &&
      a.questions.some((q) => q.kind !== 'written') &&
      (!!a.scanWarning || a.objective == null)
    );
  }
  jump(n: number) {
    const block = document.getElementById('review-' + n);
    block?.focus({ preventScroll: true });
    block?.scrollIntoView({ block: 'start' });
  }
  async showPage(p: number) {
    await this.paperView?.show(p);
    if (window.innerWidth < 1000)
      document.getElementById('paper-preview')?.scrollIntoView({ block: 'start' });
  }
  calc?: Calculation;
  token = '';
  calculating = '';
  private previewRequest?: AbortController;
  private gone = false;
  edited = 0;
  timer = 0;
  issue = '';
  error = '';
  marks: Marks = {};
  busy = false;
  confirm = false;
  select = select;
  letter = letter;
  kinds = kinds;
  total = total;
  constructor() {
    void this.load();
  }
  async load() {
    try {
      const a = await this.api.get<Attempt>(this.path);
      if (this.gone) return;
      for (const [i, q] of a.questions.entries()) {
        this.marks[i + 1] = structuredClone(
          a.reviewed?.[i + 1] ||
            a.proposed?.[i + 1] || {
              points: this.machine(q, a.answers[i + 1]),
              comment: q.kind === 'written' ? '' : q.rubric,
            }
        );
      }
      this.a = a;
      this.links = paperLinks(a.questions);
      this.calc = a.calculation;
      if (a.rules && !this.calc) this.schedule();
    } catch (e) {
      this.error = this.api.message(e);
    }
  }
  machine(q: Question, ans: string[] = []) {
    if (!ans.length || ans.some((x) => !q.correct.includes(x))) return 0;
    return ans.length === q.correct.length ? q.points : q.partial;
  }
  choose(q: Question, n: number, l: string) {
    if (!this.a) return;
    select(q, this.a.answers, n, l);
    this.marks[n].points = this.machine(q, this.a.answers[n]);
    this.schedule();
  }
  get expectsSheet() {
    return this.a?.questions.some((q) => q.kind === 'written');
  }
  get points() {
    return (
      Math.round(Object.values(this.marks).reduce((sum, m) => sum + Number(m.points || 0), 0) * 100) / 100
    );
  }
  get payload() {
    return {
      scanConfirmed: this.scanConfirmed,
      answers: this.a!.answers,
      marks: this.marks,
      version: this.a!.version,
      token: this.token,
    };
  }
  schedule() {
    this.scanConfirmed = false;
    this.edited++;
    this.previewRequest?.abort();
    this.calculating = '';
    this.calc = undefined;
    this.token = '';
    this.issue = '';
    clearTimeout(this.timer);
    if (this.a?.rules) this.timer = window.setTimeout(() => this.preview(false), 1400);
  }
  ngOnDestroy() {
    this.gone = true;
    this.previewRequest?.abort();
    this.edited++;
    clearTimeout(this.timer);
  }
  async preview(open: boolean) {
    clearTimeout(this.timer);
    if (this.gone || !this.a || this.busy) return;
    const invalid = this.a.questions.findIndex((q, i) => {
      const p = this.marks[i + 1].points;
      return p == null || p < 0 || p > q.points;
    });
    if (invalid >= 0) {
      this.issue = '请检查第 ' + (invalid + 1) + ' 题得分';
      return;
    }
    const seq = this.edited;
    this.busy = true;
    this.issue = '';
    try {
      if (this.a.rules && !this.token) {
        this.previewRequest = new AbortController();
        this.calculating = '正在核算…';
        const result = await this.api.request<{ calculation: Calculation; token: string }>(
          this.path.replace('/review', '/calculate'),
          'POST',
          this.payload,
          {
            signal: this.previewRequest.signal,
            onPulse: (p) => {
              if (this.gone) return;
              this.changes.markForCheck();
              if (seq === this.edited)
                this.calculating = describePulse(p) + (p.bytes ? ' · ' + p.bytes + ' 字节' : '');
            },
          }
        );
        if (seq !== this.edited) return;
        this.token = result.token;
        this.calc = result.calculation;
      }
      if (open) this.confirm = true;
    } catch (e) {
      if (seq === this.edited) this.issue = this.api.message(e);
    } finally {
      this.busy = false;
      if (!this.gone) this.changes.markForCheck();
      this.previewRequest = undefined;
      this.calculating = '';
    }
  }
  async save() {
    if (!this.a) return;
    this.busy = true;
    try {
      const r = await this.api.post<{ score: number }>(this.path, this.payload);
      this.api.note('已登记 ' + r.score + ' 分');
      this.confirm = false;
      await this.router.navigate(['/manage', this.a.exam.id]);
    } catch (e) {
      this.confirm = false;
      this.api.fail(e);
    } finally {
      this.busy = false;
    }
  }
}
