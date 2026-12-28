import { updates, type Pulse } from './stream';
import {
  Component,
  Input,
  Injectable,
  inject,
  signal,
  ElementRef,
  OnDestroy,
  ViewChild,
  OnChanges,
  SimpleChanges,
  Directive,
} from '@angular/core';
import { NzIconModule } from 'ng-zorro-antd/icon';
import {
  FieldTimeOutline,
  ArrowRightOutline,
  SolutionOutline,
  CalendarOutline,
  BarChartOutline,
  CheckOutline,
  DownOutline,
  LeftOutline,
  RightOutline,
  ExclamationCircleOutline,
  CheckCircleOutline,
  AuditOutline,
  ClockCircleOutline,
  CloudSyncOutline,
  DownloadOutline,
  EyeOutline,
  FormOutline,
  CopyOutline,
  FileTextOutline,
  FolderOpenOutline,
  GlobalOutline,
  ReadOutline,
  AppstoreOutline,
  InfoCircleOutline,
  KeyOutline,
  OrderedListOutline,
  LockOutline,
  LoginOutline,
  LogoutOutline,
  MenuOutline,
  PauseCircleOutline,
  EditOutline,
  PlayCircleOutline,
  PlusOutline,
  ReloadOutline,
  SaveOutline,
  ScanOutline,
  SearchOutline,
  SettingOutline,
  SafetyCertificateOutline,
  DeleteOutline,
  TrophyOutline,
  CloudUploadOutline,
  TeamOutline,
  CloseOutline,
  ExportOutline,
  ArrowUpOutline,
  ArrowDownOutline,
  LinkOutline,
  SendOutline,
  BookOutline,
  RobotOutline,
  ZoomInOutline,
  ZoomOutOutline,
  FilterOutline,
  UserOutline,
  ContainerOutline,
  FilePdfOutline,
  QuestionCircleOutline,
  GithubOutline,
  SwapOutline,
  SafetyOutline,
  TagOutline,
  MoreOutline,
  BellOutline,
} from '@ant-design/icons-angular/icons';

const icons = {
  grid: AppstoreOutline,
  alarm: FieldTimeOutline,
  next: ArrowRightOutline,
  exam: SolutionOutline,
  calendar: CalendarOutline,
  chart: BarChartOutline,
  check: CheckOutline,
  down: DownOutline,
  back: LeftOutline,
  right: RightOutline,
  alert: ExclamationCircleOutline,
  ok: CheckCircleOutline,
  review: AuditOutline,
  time: ClockCircleOutline,
  cloud: CloudSyncOutline,
  download: DownloadOutline,
  eye: EyeOutline,
  edit: FormOutline,
  papers: CopyOutline,
  file: FileTextOutline,
  folder: FolderOpenOutline,
  globe: GlobalOutline,
  teacher: ReadOutline,
  home: AppstoreOutline,
  info: InfoCircleOutline,
  key: KeyOutline,
  list: OrderedListOutline,
  lock: LockOutline,
  login: LoginOutline,
  logout: LogoutOutline,
  menu: MenuOutline,
  pause: PauseCircleOutline,
  pen: EditOutline,
  play: PlayCircleOutline,
  plus: PlusOutline,
  refresh: ReloadOutline,
  save: SaveOutline,
  scan: ScanOutline,
  search: SearchOutline,
  settings: SettingOutline,
  shield: SafetyCertificateOutline,
  trash: DeleteOutline,
  trophy: TrophyOutline,
  upload: CloudUploadOutline,
  people: TeamOutline,
  close: CloseOutline,
  external: ExportOutline,
  moveUp: ArrowUpOutline,
  moveDown: ArrowDownOutline,
  copy: CopyOutline,
  link: LinkOutline,
  send: SendOutline,
  book: BookOutline,
  ai: RobotOutline,
  zoomIn: ZoomInOutline,
  zoomOut: ZoomOutOutline,
  order: OrderedListOutline,
  filter: FilterOutline,
  user: UserOutline,
  layers: ContainerOutline,
  pdf: FilePdfOutline,
  help: QuestionCircleOutline,
  github: GithubOutline,
  swap: SwapOutline,
  cert: SafetyOutline,
  tag: TagOutline,
  dot: MoreOutline,
  bell: BellOutline,
};
export const iconSet = Object.values(icons);
@Component({
  selector: 'mj-i',
  imports: [NzIconModule],
  template: '<nz-icon [nzType]="icons[n].name" [style.font-size.px]="size"/>',
  host: { 'aria-hidden': 'true' },
})
export class Icon {
  icons = icons;
  @Input({ required: true }) n!: keyof typeof icons;
  @Input() size = 18;
}

export interface User {
  name: string;
  teacher: boolean;
  admin: boolean;
  strong: boolean;
}
export interface Settings {
  title: string;
  description: string;
  opens: number;
  closes: number;
  minutes: number;
  private: boolean;
  invites: string[];
  pause: boolean;
  leaderboard: boolean;
  scoring: string;
  parse_note: string;
  rules: string;
  maximum: number | null;
  precheck: boolean;
  reports_early: boolean;
}
export type Stage = 'analyzing' | 'failed' | 'draft' | 'published';
export type Status = 'running' | 'paused' | 'queued' | 'review' | 'failed' | 'graded';
export interface Summary {
  id: string;
  settings: Settings;
  author: string;
  state: Stage;
  created: number;
  version: number;
  total: number;
  progress?: Status;
  attempt?: string;
  score?: number;
  submitted?: number;
  entries: number;
  pending: number;
}
export type Kind = 'single' | 'multi' | 'bool' | 'written';
export type Rect = [number, number, number, number];
export interface Figure {
  id: string;
  page: number;
  rect: Rect;
  alt: string;
  origin?: string;
}
export interface Question {
  source_no?: string;
  figures?: Figure[];
  notice?: string;
  kind: Kind;
  text: string;
  options: string[];
  points: number;
  partial: number;
  correct: string[];
  rubric: string;
  page?: number;
  key_pages?: number[];
  key_check?: 'missing' | 'conflict';
  key_note?: string;
  uncertain?: boolean;
}
export interface AnalysisProgress {
  pulse?: Pulse;
  stage:
    | 'read'
    | 'read-check'
    | 'evidence-check'
    | 'transcribe'
    | 'evidence'
    | 'mark'
    | 'calculate'
    | 'prepare'
    | 'queued'
    | 'render'
    | 'layout'
    | 'verify'
    | 'outline'
    | 'answers'
    | 'match'
    | 'extract'
    | 'figures'
    | 'validate'
    | 'score';
  done: number;
  total: number;
  detail: string;
  saved: number;
  extracted?: number;
  planned?: number;
  tries: number;
  updated: number;
  started: number;
  due: number;
  ahead?: number;
  error?: string;
}
export interface Exam extends Summary {
  matrix: {
    number: number;
    total: number;
    done: number;
    dead: number;
    deadGraded?: number;
    running: number;
  }[];
  analysis?: AnalysisProgress;
  pageCount: number;
  promptRevision: number;
  paper: string;
  key: string;
  questions: Question[];
  error: string;
  attempts: Attempt[];
}
export type Answers = Record<number, string[]>;
export type Marks = Record<number, { points: number; comment: string }>;
export interface Calculation {
  score: number;
  parts: { label: string; points: number }[];
  explanation: string;
}
export interface Report {
  number: number;
  question: Question;
  answer: string[];
  correct?: string[];
  points: number;
  machine?: number;
  comment: string;
}
export interface Attempt {
  grading?: AnalysisProgress;
  paperAnswers?: boolean;
  scanRecord?: Record<
    number,
    { state: 'read' | 'blank' | 'unclear' | 'conflict' | 'missing'; pages: number[]; answer: string[] }
  >;
  scanWarning?: string;
  gradingWarning?: string;
  id: string;
  exam: Summary;
  state: Status;
  name: string;
  imported: boolean;
  started: number;
  deadline: number;
  pausedAt?: number;
  submitted: number;
  hasSheet: boolean;
  score?: number;
  version: number;
  answers: Answers;
  questions: Question[];
  objective?: number;
  proposed?: Marks;
  reviewed?: Marks;
  error?: string;
  rules?: string;
  calculation?: Calculation;
  history?: { time: number; score: number; marks: Marks; answers: Answers; calculation?: Calculation }[];
}
export interface Detail extends Omit<Summary, 'attempt'> {
  objective: number;
  written: number;
  points: number;
  attempt?: Attempt;
}
export interface Score extends Attempt {
  rank: number;
  max: number;
  board?: { rank: number; score: number; me: boolean }[];
  marks?: Marks;
  written: number;
  raw: number;
  report?: Report[];
}
export interface BankEntry {
  linked?: Question[];
  exam: string;
  title: string;
  question: Question;
  number: number;
}
export function paperLinks(questions: Question[]) {
  const index = new Map<string, number>();
  for (const [i, q] of questions.entries())
    if (q.source_no && q.kind !== 'written') index.set(q.source_no, i + 1);
  return index;
}
export const kinds: Record<Kind, string> = {
  single: '单选题',
  multi: '多选题',
  bool: '判断题',
  written: '主观题',
};
export const statuses: Record<Status, string> = {
  running: '答题中',
  paused: '已暂停',
  queued: '阅卷中',
  review: '待复核',
  failed: '待处理',
  graded: '已出分',
};
export const stage: Record<Stage, string> = {
  analyzing: '待处理',
  failed: '解析失败',
  draft: '待发布',
  published: '已发布',
};
export const letter = (n: number) => String.fromCharCode(65 + n);
export const pad = (n: number) => String(n).padStart(2, '0');
export const stamp = (n: number, year = false) => {
  const d = new Date(n * 1000);
  return (
    (year ? d.getFullYear() + '/' : '') +
    pad(d.getMonth() + 1) +
    '/' +
    pad(d.getDate()) +
    ' ' +
    pad(d.getHours()) +
    ':' +
    pad(d.getMinutes())
  );
};
export function localDate(n: number) {
  const d = new Date(n * 1000);
  return new Date(d.valueOf() - d.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
}
export function clock(n: number) {
  n = Math.max(Math.floor(n), 0);
  return [Math.floor(n / 3600), Math.floor(n / 60) % 60, n % 60].map(pad).join(':');
}
export function data(meta: unknown, files: Record<string, File | null>) {
  const f = new FormData();
  f.set('meta', JSON.stringify(meta));
  for (const [key, v] of Object.entries(files)) if (v) f.set(key, v);
  return f;
}
export function select(q: Question, answers: Answers, n: number, l: string) {
  const vals = answers[n] || [];
  answers[n] = vals.includes(l)
    ? vals.filter((x) => x !== l)
    : q.kind === 'multi'
      ? [...vals, l].sort()
      : [l];
}
export function phase(s: Settings, t: number) {
  return t < s.opens ? '未开始' : t < s.closes ? '进行中' : '已结束';
}
export function total(q: Question[]) {
  return Math.round(q.reduce((a, b) => a + Number(b.points || 0), 0) * 100) / 100;
}
export class Failure extends Error {
  constructor(
    public status: number,
    msg: string
  ) {
    super(msg);
  }
}
@Injectable({ providedIn: 'root' })
export class Api {
  user: User | null = null;
  dev = false;
  unavailable = false;
  expired = signal(false);
  toast = signal('');
  error = signal('');
  private timer = 0;
  private drift = 0;
  async init() {
    try {
      const r = await this.get<{ user: User | null; dev: boolean }>('/me');
      this.user = r.user;
      this.dev = r.dev;
    } catch {
      this.unavailable = true;
      this.error.set('服务连接失败，请检查网络并刷新');
    }
  }
  now() {
    return Math.floor((Date.now() + this.drift) / 1000);
  }
  login(target = location.pathname, strong = false) {
    return '/api/login?next=' + encodeURIComponent(target) + (strong ? '&strong=true' : '');
  }
  async logout() {
    try {
      await this.post('/logout');
      location.assign('/');
    } catch (e) {
      this.fail(e);
    }
  }
  async request<T>(
    path: string,
    method = 'GET',
    body?: unknown,
    live?: { signal: AbortSignal; onPulse: (p: Pulse) => void }
  ): Promise<T> {
    const form = body instanceof FormData;
    let res: Response;
    try {
      res = await fetch('/api' + path, {
        method,
        headers: {
          'X-Judge': '1',
          ...(!form && { 'Content-Type': 'application/json' }),
          ...(live && { Accept: 'text/event-stream' }),
        },
        body: form ? body : JSON.stringify(body),
        cache: 'no-store',
        signal: live
          ? AbortSignal.any([live.signal, AbortSignal.timeout(580000)])
          : AbortSignal.timeout(
              path.endsWith('/test') || path.endsWith('/calculate') ? 570000 : form ? 240000 : 20000
            ),
      });
    } catch {
      throw new Failure(0, '连接中断，请检查网络后重试');
    }
    if (live && res.ok && res.headers.get('content-type')?.startsWith('text/event-stream')) {
      for await (const event of updates<T>(res)) {
        if (event.error) throw new Failure(event.status || 503, event.error);
        if (event.pulse) live.onPulse(event.pulse);
        if (event.result !== undefined) return event.result;
      }
      throw new Failure(
        0,
        path.endsWith('/test') ? '连接测试中断，请重试。' : '未收到完整核算结果，请重试。成绩尚未登记。'
      );
    }
    const reply = await res.json().catch(() => ({}));
    if (!res.ok) {
      if (res.status === 401 && this.user) this.expired.set(true);
      throw new Failure(
        res.status,
        reply.error ||
          (
            {
              400: '请求格式有误',
              401: '请先登录',
              403: '没有操作权限',
              404: '未找到记录',
              413: '文件太大，请压缩后重试',
              422: '请检查填写的内容',
            } as Record<number, string>
          )[res.status] ||
          '服务暂不可用，请稍后重试'
      );
    }
    if (reply.now) this.drift = reply.now * 1000 - Date.now();
    return reply as T;
  }
  get<T>(path: string) {
    return this.request<T>(path);
  }
  post<T>(path: string, body: unknown = {}) {
    return this.request<T>(path, 'POST', body);
  }
  put<T>(path: string, body: unknown) {
    return this.request<T>(path, 'PUT', body);
  }
  note(text: string) {
    this.toast.set(text);
    window.clearTimeout(this.timer);
    this.timer = window.setTimeout(() => this.toast.set(''), 3400);
  }
  fail(e: unknown) {
    this.error.set(this.message(e));
  }
  message(e: unknown) {
    return e instanceof Error ? e.message : '操作失败，请重试';
  }
}
@Directive({ selector: '[mjMath]' })
export class MathText implements OnChanges {
  @Input({ required: true }) mjMath = '';
  el = inject(ElementRef<HTMLElement>);
  private generation = 0;
  async ngOnChanges() {
    const id = ++this.generation;
    const e = this.el.nativeElement;
    if (!this.mjMath.includes('$') && !this.mjMath.includes('\\')) {
      e.textContent = this.mjMath;
      return;
    }
    const { default: katex } = await import('katex');
    await import('katex/contrib/mhchem');
    if (this.generation !== id) return;
    e.replaceChildren();
    for (const text of this.mjMath.split(
      /(\$\$[\s\S]*?\$\$|\$[^$\n]+\$|\\\([\s\S]*?\\\)|\\\[[\s\S]*?\\\])/g
    )) {
      if (!text) continue;
      const displayMode = text.startsWith('$$') || text.startsWith('\\[');
      const n = displayMode || text.startsWith('\\(') ? 2 : 1;
      if (!/^(?:\$|\\\(|\\\[)/.test(text) || text.length <= 2 * n) {
        e.append(document.createTextNode(text));
        continue;
      }
      const span = document.createElement('span');
      e.append(span);
      try {
        katex.render(text.slice(n, -n), span, {
          trust: false,
          strict: 'ignore',
          throwOnError: true,
          displayMode,
          maxExpand: 500,
          maxSize: 10,
        });
      } catch {
        span.textContent = text;
      }
    }
  }
}
@Component({ selector: 'mj-pdf', imports: [Icon], templateUrl: './pdf.html' })
export class PdfViewer implements OnChanges, OnDestroy {
  @Input({ required: true }) src = '';
  @Input() title = '原卷';
  @Input() page = 1;
  @ViewChild('canvas', { static: true }) canvas!: ElementRef<HTMLCanvasElement>;
  state = '正在加载 PDF…';
  num = 1;
  pages = 0;
  scale = 1;
  private task?: import('pdfjs-dist').PDFDocumentLoadingTask;
  private download?: AbortController;
  private render?: import('pdfjs-dist').RenderTask;
  private doc?: import('pdfjs-dist').PDFDocumentProxy;
  private token = 0;
  private async release() {
    this.download?.abort();
    this.download = undefined;
    this.render?.cancel();
    this.render = undefined;
    const task = this.task;
    this.task = undefined;
    this.doc = undefined;
    await task?.destroy();
  }
  async ngOnChanges(changes: SimpleChanges) {
    if (!changes['src'] && this.download) return;
    if (!changes['src'] && this.doc) {
      await this.show(this.page);
      return;
    }
    const token = ++this.token;
    try {
      await this.release();
      if (token !== this.token) return;
      // The service sends the whole PDF. Own the abortable fetch so closing
      // a preview never tears down a worker with a pending network reader.
      this.download = new AbortController();
      const response = await fetch(this.src, { signal: this.download.signal, cache: 'no-store' });
      if (!response.ok) throw new Error('PDF 加载失败');
      const data = await response.arrayBuffer();
      if (token !== this.token) return;
      const lib = await import('pdfjs-dist');
      if (token !== this.token) return;
      lib.GlobalWorkerOptions.workerSrc = '/pdf/pdf.worker.min.mjs';
      this.task = lib.getDocument({
        data,
        cMapUrl: '/pdf/cmaps/',
        cMapPacked: true,
        standardFontDataUrl: '/pdf/fonts/',
        isEvalSupported: false,
        isOffscreenCanvasSupported: false,
        maxImageSize: 32_000_000,
      });
      const doc = await this.task.promise;
      if (token !== this.token) return;
      this.download = undefined;
      this.doc = doc;
      this.pages = this.doc.numPages;
      await this.show(this.page);
    } catch {
      if (token === this.token) {
        this.download = undefined;
        this.state = '预览不可用，请下载 PDF 查看';
      }
    }
  }
  jump(field: HTMLInputElement) {
    const page = Number(field.value.trim());
    if (Number.isInteger(page) && page >= 1 && page <= this.pages && page !== this.num) {
      void this.show(page);
    }
    field.value = String(this.num);
  }
  async show(n: number) {
    if (!this.doc) return;
    const token = ++this.token;
    this.state = '加载中…';
    this.render?.cancel();
    this.num = Math.min(this.pages, Math.max(1, n));
    try {
      const page = await this.doc.getPage(this.num);
      if (token !== this.token) return;
      const base = page.getViewport({ scale: 1 });
      const viewport = page.getViewport({
        scale: Math.min(2100 / Math.max(base.width, base.height), 1560 / base.width),
      });
      const canvas = this.canvas.nativeElement;
      canvas.width = viewport.width;
      canvas.height = viewport.height;
      this.render = page.render({ canvas, viewport });
      await this.render.promise;
      if (token === this.token) {
        this.state = '';
        canvas.parentElement?.scrollTo({ left: 0, top: 0 });
      }
    } catch {
      if (token === this.token) this.state = '预览不可用，请下载 PDF 查看';
    }
  }
  ngOnDestroy() {
    this.token++;
    void this.release().catch(() => {
      /* The preview has already closed. */
    });
  }
}
