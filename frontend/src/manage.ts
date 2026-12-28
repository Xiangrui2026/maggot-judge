import { describePulse } from './stream';
import { RichEdit } from './rich-edit';
import { NzQRCodeModule } from 'ng-zorro-antd/qr-code';
import { NgTemplateOutlet } from '@angular/common';
import { Component, inject, NgZone, ChangeDetectorRef, OnDestroy, viewChild } from '@angular/core';
import { FormsModule } from '@angular/forms';
import { Router, RouterLink, ActivatedRoute } from '@angular/router';
import { NzAlertModule } from 'ng-zorro-antd/alert';
import { NzUploadModule, NzUploadFile } from 'ng-zorro-antd/upload';
import { NzButtonModule } from 'ng-zorro-antd/button';
import { NzDatePickerModule } from 'ng-zorro-antd/date-picker';
import { NzFormModule } from 'ng-zorro-antd/form';
import { NzInputModule } from 'ng-zorro-antd/input';
import { NzInputNumberModule } from 'ng-zorro-antd/input-number';
import { NzModalModule } from 'ng-zorro-antd/modal';
import { NzRadioModule } from 'ng-zorro-antd/radio';
import { NzSelectModule } from 'ng-zorro-antd/select';
import { NzSpinModule } from 'ng-zorro-antd/spin';
import { NzSwitchModule } from 'ng-zorro-antd/switch';
import { NzStepsModule } from 'ng-zorro-antd/steps';
import { NzTableModule } from 'ng-zorro-antd/table';
import { NzTabsModule } from 'ng-zorro-antd/tabs';
import {
  Icon,
  Api,
  Failure,
  Exam,
  Settings,
  Attempt,
  AnalysisProgress,
  stamp,
  stage,
  statuses,
  total,
  data,
  PdfViewer,
} from './ui';
import { Editor } from './editor';
import { exportAnnotations } from './golden';
type Slot = 'paper' | 'key';
interface Render {
  id: string;
  title: string;
  has_answers: boolean;
  download_until_ms: number;
}
interface Batch {
  file: File;
  handle: string;
  state: string;
  ok: boolean;
}
@Component({
  selector: 'mj-manage',
  imports: [
    RichEdit,
    NzQRCodeModule,
    NgTemplateOutlet,
    Icon,
    FormsModule,
    RouterLink,
    Editor,
    PdfViewer,
    NzAlertModule,
    NzUploadModule,
    NzButtonModule,
    NzDatePickerModule,
    NzFormModule,
    NzInputModule,
    NzInputNumberModule,
    NzModalModule,
    NzRadioModule,
    NzSelectModule,
    NzSpinModule,
    NzSwitchModule,
    NzStepsModule,
    NzTableModule,
    NzTabsModule,
  ],
  templateUrl: './manage.html',
})
export class Manage implements OnDestroy {
  private zone = inject(NgZone);
  private changes = inject(ChangeDetectorRef);
  api = inject(Api);
  router = inject(Router);
  route = inject(ActivatedRoute);
  id = this.route.snapshot.params['id'] || '';
  exam?: Exam;
  tab = 0;
  stage = stage;
  stamp = stamp;
  statuses = statuses;
  total = total;
  error = '';
  loading = true;
  busy = false;
  regradeNumber = 0;
  private regradeVersion = 0;
  nextRubric = '';
  confirmGraded = false;
  gone = false;
  timer = 0;
  private events?: EventSource;
  private loadSequence = 0;
  preview: Slot | null = null;
  renders: Render[] = [];
  shikuError = '';
  slots: Slot[] = ['paper', 'key'];
  source = { paper: 'upload', key: 'upload' };
  files: Record<Slot, File | null> = { paper: null, key: null };
  jobs: Record<Slot, string | null> = { paper: null, key: null };
  opens = new Date(Math.floor(this.api.now() / 60) * 60000);
  closes = new Date(this.opens.getTime() + 7 * 86400000);
  settings: Settings = {
    title: '',
    description: '',
    opens: 0,
    closes: 0,
    minutes: 90,
    private: false,
    invites: [],
    pause: true,
    leaderboard: false,
    scoring: '',
    parse_note: '',
    rules: '',
    maximum: null,
    precheck: false,
    reports_early: false,
  };
  names = '';
  batch: Batch[] = [];
  uploading = false;
  query = '';
  pendingOnly = false;
  bulk = false;
  sharing = false;
  fix = false;
  shareUrl = location.origin + '/exam/' + this.id;
  action: '' | 'publish' | 'remove' | 'withdraw' | 'import' | 'duplicate' | 'realign' = '';
  describePulse = describePulse;
  phases = {
    figures: '逐页校对配图',
    read: '识别答题卡',
    'read-check': '复查未定位的客观题',
    evidence: '定位作答',
    mark: '主观题阅卷',
    calculate: '分数折算',
    prepare: '读取答卷',
    queued: '排队中',
    'evidence-check': '复查未匹配作答',
    transcribe: '转录跨页作答',
    render: '读取原始材料',
    layout: '识别试卷版面',
    verify: '复查需核对的题目',
    outline: '建立试卷索引',
    answers: '定位参考答案',
    match: '匹配题号和答案',
    extract: '提取题目、图表与公式',
    validate: '核对试题',
    score: '试算总分',
  };
  get url() {
    return '/exams/' + this.id;
  }
  get needsAnalysis() {
    return (
      !!this.exam &&
      (this.settings.scoring.trim() !== this.exam.settings.scoring ||
        this.settings.parse_note.trim() !== this.exam.settings.parse_note ||
        !!this.files.paper ||
        !!this.files.key)
    );
  }
  private editor = viewChild(Editor);
  get uncheckedKeys() {
    return this.locked
      ? []
      : (this.exam?.questions || []).flatMap((q, i) => (q.key_check && q.uncertain ? [i] : []));
  }
  checkNextKey() {
    const index = this.uncheckedKeys[0];
    if (index === undefined) return;
    this.tab = 0;
    requestAnimationFrame(() => this.editor()?.jump(index));
  }
  get locked() {
    return !!this.exam?.attempts.length;
  }
  get live() {
    return this.exam?.state === 'published';
  }
  get pending() {
    return (this.exam?.attempts || []).filter((a) => ['review', 'failed'].includes(a.state)).length;
  }
  get attempts() {
    return (this.exam?.attempts || []).filter(
      (a) =>
        a.name.toLowerCase().includes(this.query.toLowerCase()) &&
        (!this.pendingOnly || ['queued', 'review', 'failed'].includes(a.state))
    );
  }
  get ranking() {
    let rank = 0;
    return (this.exam?.attempts || [])
      .filter((a) => a.state === 'graded' && a.score != null)
      .sort((a, b) => b.score! - a.score! || a.name.localeCompare(b.name))
      .map((a, i, rows) => {
        if (!i || a.score !== rows[i - 1].score) rank = i + 1;
        return { ...a, rank };
      });
  }
  get ready() {
    return this.batch.filter((i) => !i.ok).length;
  }
  constructor() {
    if (!this.api.user?.teacher) {
      this.loading = false;
      this.error = '需要 IAM 教师权限';
      return;
    }
    if (this.id) void this.load(true);
    else {
      this.loading = false;
      void this.shiku();
    }
  }
  ngOnDestroy() {
    this.gone = true;
    clearTimeout(this.timer);
    this.stopEvents();
  }
  private stopEvents() {
    this.events?.close();
    this.events = undefined;
  }
  private follow(e: Exam) {
    if (
      e.state !== 'analyzing' &&
      !(e.state === 'published' && e.attempts.some((a) => a.state === 'queued'))
    ) {
      this.stopEvents();
      return;
    }
    if (this.events || typeof EventSource === 'undefined') return;
    const feed = new EventSource('/api' + this.url + '/progress');
    this.events = feed;
    // EventSource is not consistently patched by Zone.js across browsers.
    feed.onmessage = (event) =>
      this.zone.run(() => {
        if (this.gone || !this.exam || this.events !== feed) return;
        const p = JSON.parse(event.data) as {
          state: string;
          version: number;
          analysis?: AnalysisProgress;
          sheets?: Record<string, AnalysisProgress>;
          matrix?: Exam['matrix'];
        };
        if (p.version < this.exam.version) return;
        if (this.exam.state !== p.state || this.exam.version !== p.version) {
          this.stopEvents();
          void this.load(this.exam.state !== 'published' || p.state !== 'published');
          return;
        }
        if (p.analysis) this.exam.analysis = p.analysis;
        if (p.matrix) this.exam.matrix = p.matrix;
        if (p.sheets) {
          let finished = false;
          for (const row of this.exam.attempts) {
            if (row.state === 'queued' && !p.sheets[row.id]) finished = true;
            row.grading = p.sheets[row.id];
          }
          if (finished) {
            this.stopEvents();
            void this.load();
          }
        }
        this.changes.markForCheck();
      });
    feed.onerror = () =>
      this.zone.run(() => {
        if (this.events !== feed || this.gone) return;
        this.stopEvents();
        clearTimeout(this.timer);
        this.timer = window.setTimeout(() => this.load(), 3800);
      });
  }
  async load(first = false) {
    const sequence = ++this.loadSequence;
    clearTimeout(this.timer);
    try {
      const e = await this.api.get<Exam>(this.url + '/manage');
      e.matrix ??= [];
      if (this.gone || sequence !== this.loadSequence) return;
      const previousPosted = this.postedSheets;
      if (first || this.exam?.state === 'analyzing') {
        this.settings = structuredClone(e.settings);
        this.names = e.settings.invites.join('\n');
        this.opens = new Date(this.settings.opens * 1000);
        this.closes = new Date(this.settings.closes * 1000);
        this.tab =
          e.state === 'published'
            ? 2
            : first && this.route.snapshot.queryParamMap.get('copy') === '1'
              ? 1
              : 0;
      }
      if (
        first ||
        !this.exam ||
        this.exam.state === 'analyzing' ||
        (e.state === 'published' && e.version > this.exam.version)
      )
        this.exam = e;
      else {
        this.exam.attempts = e.attempts;
        this.exam.matrix = e.matrix;
      }
      if (this.staleRubric || previousPosted !== this.postedSheets) this.confirmGraded = false;
      this.error = '';
      if (e.state === 'analyzing' || (e.state === 'published' && this.tab >= 2))
        this.timer = window.setTimeout(
          () => this.load(),
          this.events ? 45000 : e.state === 'analyzing' ? 6800 : 14000
        );
      this.follow(e);
    } catch (e) {
      if (this.gone || sequence !== this.loadSequence) return;
      this.error = this.api.message(e);
      if (
        !this.gone &&
        (this.exam?.state === 'analyzing' || this.exam?.attempts.some((a) => a.state === 'queued'))
      )
        this.timer = window.setTimeout(() => this.load(), 6000);
    } finally {
      if (!this.gone && sequence === this.loadSequence) {
        this.loading = false;
        this.changes.markForCheck();
      }
    }
  }
  async annotations() {
    if (!this.exam) return;
    try {
      await exportAnnotations(this.exam.questions);
      this.api.note('已导出配图位置与题号、题干摘要，不含原文、答案和考生信息。');
    } catch (e) {
      this.api.fail(e);
    }
  }
  get gradingBusy() {
    return this.exam?.attempts.some((a) => ['queued', 'failed'].includes(a.state)) ?? false;
  }
  get postedSheets() {
    if (!this.rubricChanged) {
      return this.exam?.matrix.find((q) => q.number === this.regradeNumber)?.deadGraded ?? 0;
    }
    return this.exam?.attempts.filter((a) => a.hasSheet && a.state === 'graded').length ?? 0;
  }
  get rubricChanged() {
    return this.nextRubric.trim() !== this.exam?.questions[this.regradeNumber - 1]?.rubric.trim();
  }
  get staleRubric() {
    return !!this.regradeNumber && this.regradeVersion !== this.exam?.version;
  }
  get retryable() {
    return this.exam?.matrix.find((q) => q.number === this.regradeNumber)?.dead ?? 0;
  }
  openRegrade(n: number) {
    this.regradeNumber = n;
    this.regradeVersion = this.exam!.version;
    this.nextRubric = this.exam!.questions[n - 1].rubric;
    this.confirmGraded = false;
  }
  async regrade() {
    const n = this.regradeNumber;
    if (
      !n ||
      !this.exam ||
      this.busy ||
      this.staleRubric ||
      this.gradingBusy ||
      (this.postedSheets && !this.confirmGraded)
    )
      return;
    this.busy = true;
    const rubric = this.nextRubric.trim();
    try {
      const result = await this.api.post<{ queued: number; version: number }>(
        this.url + '/questions/' + n + '/regrade',
        {
          version: this.regradeVersion,
          rubric,
          confirmGraded: this.confirmGraded,
          gradedCount: this.postedSheets,
        }
      );
      if (result.version > this.exam.version) {
        this.exam.version = result.version;
        this.exam.questions[n - 1].rubric = rubric;
      }
      this.regradeNumber = 0;
      this.api.note('第 ' + n + ' 题已加入重阅队列，共 ' + result.queued + ' 份答卷');
      await this.load();
    } catch (e) {
      if (e instanceof Failure && e.status === 409) {
        this.confirmGraded = false;
        await this.load();
        // The modal keeps the draft and explains how to load the new rubric.
        // A separate page-reload alert here would tell the teacher to lose it.
        if (this.staleRubric) return;
      }
      this.api.fail(e);
    } finally {
      this.busy = false;
    }
  }
  async shiku() {
    try {
      this.renders = (await this.api.get<{ items: Render[] }>('/shiku')).items;
      this.shikuError = '';
    } catch (e) {
      this.shikuError = this.api.message(e);
    }
  }
  valid(file: File) {
    if (!file.name.toLowerCase().endsWith('.pdf') || file.size > 20 * 1024 * 1024) {
      this.api.fail(new Error('请选择 20 MB 以内的 PDF'));
      return false;
    }
    return true;
  }
  choose = (slot: Slot) => (item: NzUploadFile) => {
    const file = item.originFileObj || (item as unknown as File);
    if (this.valid(file)) this.files[slot] = file;
    return false;
  };
  batchAdd = (item: NzUploadFile) => {
    const file = item.originFileObj || (item as unknown as File);
    if (!this.valid(file)) return false;
    if (this.batch.some((b) => b.file.name === file.name)) {
      this.api.fail(new Error('文件名重复：' + file.name + '。请重命名后再添加。'));
      return false;
    }
    this.batch.push({ file, handle: file.name.replace(/\.pdf$/i, ''), state: '待上传', ok: false });
    return false;
  };
  prepare() {
    const s = this.settings;
    s.invites = this.names
      .split(/[\n,;，；\r]+/)
      .map((v) => v.trim())
      .filter(Boolean);
    if (s.rules.trim() && (!s.maximum || s.maximum <= 0)) {
      this.api.fail(new Error('填写折算规则后，请指定折算后满分'));
      return false;
    }
    s.opens = this.locked ? s.opens : Math.floor(this.opens?.getTime() / 1000);
    s.closes = this.locked ? s.closes : Math.floor(this.closes?.getTime() / 1000);
    if (
      !s.title.trim() ||
      !s.opens ||
      !s.closes ||
      s.closes <= s.opens ||
      !Number.isInteger(s.minutes) ||
      s.minutes < 1 ||
      s.minutes > 1440 ||
      (s.private && !s.invites.length)
    ) {
      this.api.fail(new Error('请检查考试名称、开放时间、时长和内部名单'));
      return false;
    }
    return true;
  }
  async create() {
    if (!this.prepare()) return;
    const meta: { settings: Settings; paper?: string; key?: string } = { settings: this.settings };
    const files: Record<string, File> = {};
    for (const slot of this.slots) {
      if (this.source[slot] === 'upload' && this.files[slot]) files[slot] = this.files[slot]!;
      else if (this.source[slot] === 'shiku' && this.jobs[slot]) meta[slot] = this.jobs[slot]!;
      else {
        this.api.fail(new Error('请补充' + (slot === 'paper' ? '试题卷' : '参考答案')));
        return;
      }
    }
    this.busy = true;
    try {
      const r = await this.api.post<{ id: string }>('/exams', data(meta, files));
      await this.router.navigate(['/manage', r.id]);
    } catch (e) {
      this.api.fail(e);
    } finally {
      this.busy = false;
    }
  }
  async save(publish: boolean) {
    if (publish && this.uncheckedKeys.length) {
      this.checkNextKey();
      return;
    }
    if (this.needsAnalysis) {
      this.tab = 1;
      this.api.fail(new Error('已改动材料或识别提示，请先按当前设置重新解析。'));
      return;
    }
    if (!this.exam || !this.prepare()) {
      this.tab = 1;
      return;
    }
    if (!this.locked && !this.exam.questions.length) {
      this.tab = 0;
      this.api.fail(new Error('请先添加题目'));
      return;
    }
    this.busy = true;
    const tab = this.tab;
    try {
      await this.api.put(this.url, {
        settings: this.settings,
        version: this.exam.version,
        questions: this.locked ? undefined : this.exam.questions,
        publish,
      });
      this.api.note(publish ? '已保存并发布' : '草稿已保存');
      await this.load(true);
      if (!publish && tab === 1) this.tab = 1;
      window.scrollTo(0, 0);
    } catch (e) {
      this.api.fail(e);
    } finally {
      this.busy = false;
    }
  }
  async confirm() {
    const kind = this.action;
    this.action = '';
    if (kind === 'publish' || kind === 'withdraw') await this.save(kind === 'publish');
    if (kind === 'realign' && this.exam) {
      this.busy = true;
      try {
        await this.api.post(this.url + '/realign', { version: this.exam.version });
        this.api.note('已加入配图校对队列');
        await this.load(true);
      } catch (e) {
        this.api.fail(e);
      } finally {
        this.busy = false;
      }
    }
    if (kind === 'duplicate') {
      this.busy = true;
      try {
        const r = await this.api.post<{ id: string }>(this.url + '/duplicate');
        this.api.note('已创建副本，可补充解析提示并重新解析。');
        location.assign('/manage/' + r.id + '?copy=1');
      } catch (e) {
        this.api.fail(e);
      } finally {
        this.busy = false;
      }
    }
    if (kind === 'import') await this.importAll();
    if (kind === 'remove') {
      try {
        await this.api.request(this.url, 'DELETE');
        await this.router.navigate(['/manage']);
      } catch (e) {
        this.api.fail(e);
      }
    }
  }
  async retry(a?: Attempt) {
    if (!a && !this.prepare()) return;
    this.busy = true;
    try {
      await this.api.post(
        (a ? '/attempts/' + a.id : this.url) + '/retry',
        a ? {} : data({ settings: this.settings, version: this.exam!.version }, this.files)
      );
      this.files = { paper: null, key: null };
      this.fix = false;
      await this.load(!a);
    } catch (e) {
      this.api.fail(e);
    } finally {
      this.busy = false;
    }
  }
  async importAll() {
    if (this.uploading) return;
    const handles = this.batch.map((i) => i.handle.trim().toLowerCase());
    if (handles.includes('') || new Set(handles).size !== handles.length) {
      this.api.fail(new Error('请为每份 PDF 填写不同的用户名或邮箱'));
      return;
    }
    this.uploading = true;
    for (const row of this.batch) {
      if (row.ok || this.gone) continue;
      row.state = '上传中';
      try {
        await this.api.post(this.url + '/import', data({ handle: row.handle.trim() }, { sheet: row.file }));
        row.ok = true;
        row.state = '已排队';
      } catch (e) {
        row.state = this.api.message(e);
      }
    }
    this.uploading = false;
    await this.load();
    if (!this.ready) {
      this.api.note('答卷已全部登记');
      this.bulk = false;
      this.batch = [];
    }
  }
  async share(full = false) {
    const s = this.exam!.settings;
    const text = full
      ? [
          s.title,
          stamp(s.opens, true) + ' 至 ' + stamp(s.closes, true),
          '考试时长 ' +
            s.minutes +
            ' 分钟。' +
            (s.private ? '请使用受邀 IAM 账号登录。' : '请使用 IAM 登录。'),
          this.shareUrl,
        ].join('\n')
      : this.shareUrl;
    try {
      await navigator.clipboard.writeText(text);
      this.api.note(full ? '已复制邀请文字' : '已复制考试链接');
    } catch {
      this.api.fail(new Error('请选中链接手动复制'));
    }
  }
}
