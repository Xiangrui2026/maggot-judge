import { RichView } from './rich-view';
import { Component, inject, HostListener, OnDestroy } from '@angular/core';
import { ActivatedRoute, Router, RouterLink } from '@angular/router';
import { NzButtonModule } from 'ng-zorro-antd/button';
import { NzSpinModule } from 'ng-zorro-antd/spin';
import { NzAlertModule } from 'ng-zorro-antd/alert';
import { NzModalModule } from 'ng-zorro-antd/modal';
import { NzProgressModule } from 'ng-zorro-antd/progress';
import { NzUploadModule, NzUploadFile } from 'ng-zorro-antd/upload';
import {
  paperLinks,
  Icon,
  PdfViewer,
  Api,
  Attempt,
  Failure,
  letter,
  kinds,
  stamp,
  clock,
  select,
  data,
} from './ui';
@Component({
  selector: 'mj-sit',
  imports: [
    RichView,
    RouterLink,
    Icon,
    PdfViewer,
    NzButtonModule,
    NzSpinModule,
    NzProgressModule,
    NzModalModule,
    NzUploadModule,
    NzAlertModule,
  ],
  templateUrl: './sit.html',
})
export class Sit implements OnDestroy {
  api = inject(Api);
  router = inject(Router);
  id = inject(ActivatedRoute).snapshot.params['id'];
  url = '/attempts/' + this.id;
  a?: Attempt;
  loading = true;
  error = '';
  problem = '';
  busy = false;
  dirty = false;
  saving = false;
  stale = false;
  remaining = 0;
  timer = 0;
  retry = 0;
  paper = false;
  card = false;
  whole = false;
  links = paperLinks([]);
  parents = new Map<number, number>();
  page = 1;
  confirm = false;
  done = false;
  letter = letter;
  kinds = kinds;
  stamp = stamp;
  clock = clock;
  private chain: Promise<void> = Promise.resolve();
  private epoch = 0;
  private destroyed = false;
  constructor() {
    void this.load();
  }
  get qs() {
    return this.a?.questions || [];
  }
  get numbers() {
    return this.qs.map((_, i) => i + 1).filter((n) => this.qs[n - 1].kind !== 'written');
  }
  get written() {
    return this.qs.length > this.numbers.length;
  }
  get answered() {
    return this.numbers.filter((n) => this.a?.answers[n]?.length).length;
  }
  get pdf() {
    return '/api/exams/' + this.a?.exam.id + '/files/paper';
  }
  get locked() {
    return this.stale || this.busy || !this.remaining || this.api.expired();
  }
  async load() {
    this.error = '';
    this.loading = true;
    try {
      const a = await this.api.get<Attempt>(this.url);
      if (this.destroyed) return;
      this.a = a;
      this.whole = !!a.paperAnswers;
      this.links = paperLinks(this.qs);
      this.parents.clear();
      for (const [i, q] of this.qs.entries()) {
        for (const ref of q.text.matchAll(/【客观题 ([^】\n]+)】/g)) {
          const n = this.links.get(ref[1]);
          if (n) this.parents.set(n, i + 1);
        }
      }
      this.problem = '';
      this.stale = false;
      this.dirty = false;
      clearInterval(this.timer);
      this.tick();
      if (!this.done) this.timer = window.setInterval(() => this.tick(), 500);
    } catch (e) {
      this.error = this.api.message(e);
    } finally {
      this.loading = false;
    }
  }
  tick() {
    const a = this.a;
    if (!a || this.done) return;
    const now = this.api.now();
    this.remaining = Math.max(0, Math.min(a.deadline - (a.pausedAt || now), a.exam.settings.closes - now));
    if ((!['running', 'paused'].includes(a.state) || this.remaining <= 0) && !this.busy) {
      this.done = true;
      this.dirty = false;
      this.card = false;
      this.paper = false;
      this.confirm = false;
      clearInterval(this.timer);
      void this.router.navigate(['/results', a.exam.id], { replaceUrl: true });
    }
  }
  async answerMode(whole: boolean) {
    if (this.locked || !this.a || this.whole === whole) return;
    if (!this.a.hasSheet) {
      this.whole = whole;
      this.card = false;
      return;
    }
    this.busy = true;
    clearTimeout(this.retry);
    try {
      await this.chain;
      if (this.stale) return;
      this.whole = whole;
      await this.change('save');
      this.api.note(whole ? '将从已上传的 PDF 识别客观题' : '将按在线答题卡计分');
    } catch (e) {
      this.whole = !!this.a.paperAnswers;
      this.handle(e);
      if (this.dirty) this.schedule(3000);
    } finally {
      this.busy = false;
      this.tick();
    }
  }
  choose(n: number, l: string) {
    if (this.locked || !this.a || this.whole) return;
    select(this.qs[n - 1], this.a.answers, n, l);
    this.epoch++;
    this.dirty = true;
    this.schedule(200);
  }
  schedule(ms: number) {
    clearTimeout(this.retry);
    this.retry = window.setTimeout(() => this.flush(), ms);
  }
  flush() {
    clearTimeout(this.retry);
    this.chain = this.chain.then(async () => {
      if (this.destroyed || this.done || this.stale || !this.dirty || !this.a) return;
      this.saving = true;
      try {
        await this.change('save');
      } catch (e) {
        this.handle(e);
        if (!this.stale && !this.api.expired()) this.schedule(3500);
      } finally {
        this.saving = false;
      }
    });
    return this.chain;
  }
  handle(e: unknown) {
    if (e instanceof Failure && e.status === 409) this.stale = true;
    this.problem = this.api.message(e);
  }
  async change(action: 'save' | 'submit' | 'pause' | 'resume') {
    const a = this.a!;
    const epoch = this.epoch;
    const updated = await this.api.put<Attempt>(this.url, {
      action,
      version: a.version,
      answers: a.answers || {},
      paperAnswers: this.whole && a.hasSheet,
    });
    if (epoch === this.epoch) this.dirty = false;
    Object.assign(a, updated);
    this.problem = '';
  }
  async run(action: 'submit' | 'pause' | 'resume') {
    if (this.locked) return;
    this.busy = true;
    this.confirm = false;
    clearTimeout(this.retry);
    try {
      await this.chain;
      if (this.stale) return;
      await this.change(action);
      if (action === 'pause') {
        this.paper = false;
        this.card = false;
        aClear(this.a!);
      }
      if (action === 'resume') await this.load();
    } catch (e) {
      this.handle(e);
      if (this.dirty) this.schedule(3000);
    } finally {
      this.busy = false;
      this.tick();
    }
  }
  before = (file: NzUploadFile) => {
    void this.upload(file.originFileObj || (file as unknown as File));
    return false;
  };
  async upload(file: File) {
    if (this.locked || !this.a) return;
    if (file.size > 20 * 1024 * 1024) {
      this.api.fail(new Error('文件超过 20 MB'));
      return;
    }
    this.busy = true;
    try {
      await this.flush();
      if (this.dirty || this.stale) return;
      const r = await this.api.post<{ version: number; paperAnswers: boolean }>(
        this.url + '/sheet',
        data({ version: this.a.version, paperAnswers: this.whole }, { sheet: file })
      );
      this.a.hasSheet = true;
      this.a.paperAnswers = r.paperAnswers;
      this.a.version = r.version;
      this.problem = '';
      this.api.note('答题纸已保存');
    } catch (e) {
      this.handle(e);
    } finally {
      this.busy = false;
      this.tick();
    }
  }
  submit() {
    this.card = false;
    if ((this.written || this.whole) && !this.a?.hasSheet) {
      this.jump(0);
      this.api.fail(new Error(this.whole ? '请先上传含客观题的整卷 PDF' : '请先上传主观题答题纸 PDF'));
      return;
    }
    this.confirm = true;
  }
  jump(n: number) {
    this.card = false;
    const target = document.getElementById('q' + n);
    target?.focus({ preventScroll: true });
    target?.scrollIntoView({
      block: 'start',
      behavior: window.matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth',
    });
  }
  preview(n = 1) {
    this.page = n;
    this.paper = true;
  }
  @HostListener('window:online') online() {
    if (this.dirty) void this.flush();
  }
  @HostListener('document:visibilitychange') visibility() {
    if (document.hidden && this.dirty) void this.flush();
    if (!document.hidden) this.tick();
  }
  @HostListener('window:beforeunload', ['$event']) protect(e: BeforeUnloadEvent) {
    if (this.dirty || this.busy) e.preventDefault();
  }
  leave() {
    return !(this.dirty || this.busy) || window.confirm('仍有内容未保存，离开页面可能丢失更改。确定离开？');
  }
  ngOnDestroy() {
    this.destroyed = true;
    clearInterval(this.timer);
    clearTimeout(this.retry);
  }
}
function aClear(a: Attempt) {
  a.questions = [];
  a.answers = {};
}
