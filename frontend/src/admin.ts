import { Component, inject } from '@angular/core';
import { FormsModule } from '@angular/forms';
import { NzButtonModule } from 'ng-zorro-antd/button';
import { NzSelectModule } from 'ng-zorro-antd/select';
import { NzInputModule } from 'ng-zorro-antd/input';
import { NzTableModule } from 'ng-zorro-antd/table';
import { NzModalModule } from 'ng-zorro-antd/modal';
import { NzPopconfirmModule } from 'ng-zorro-antd/popconfirm';
import { NzAlertModule } from 'ng-zorro-antd/alert';
import { NzResultModule } from 'ng-zorro-antd/result';
import { describePulse } from './stream';
import { Api, Icon, stamp } from './ui';
type Thinking = 'default' | 'off' | 'low' | 'medium' | 'high';
type Provider = 'deepseek' | 'openai' | 'anthropic' | 'compatible' | 'mineru';
type Task = 'analyze' | 'read' | 'grade' | 'calculate' | 'layout' | 'grade_fast' | 'grade_strong';
interface Prompt {
  revision: number;
  value: string;
  updated: number;
  default: string;
  format: string;
}
interface Model {
  environment?: boolean;
  thinking: Thinking;
  endpoint: string;
  id: string;
  model: string;
  provider: Provider;
  updated: number;
}
interface Config {
  layoutUnavailable?: boolean;
  items: Model[];
  tasks: Record<Task, string | null>;
  demo: boolean;
}
@Component({
  selector: 'mj-admin',
  imports: [
    Icon,
    FormsModule,
    NzButtonModule,
    NzSelectModule,
    NzInputModule,
    NzTableModule,
    NzModalModule,
    NzAlertModule,
    NzPopconfirmModule,
    NzResultModule,
  ],
  templateUrl: './admin.html',
})
export class Admin {
  api = inject(Api);
  stamp = stamp;
  config?: Config;
  layout: string | null = null;
  savingLayout = false;
  modal = false;
  busy = false;
  active = '';
  testing = '';
  phase = '';
  private testRequest?: AbortController;
  ngOnDestroy() {
    this.testRequest?.abort();
  }
  adjusting = '';
  thinking: Thinking = 'off';
  levels: { value: Thinking; label: string }[] = [
    { value: 'default', label: '模型默认' },
    { value: 'off', label: '关闭' },
    { value: 'low', label: '低' },
    { value: 'medium', label: '中' },
    { value: 'high', label: '高' },
  ];
  error = '';
  prompt?: Prompt;
  draft = '';
  savingPrompt = false;
  endpoint = '';
  replacing?: string;
  provider: Provider = 'deepseek';
  model = 'deepseek-flash';
  key = '';
  editing = false;
  tasks: { id: Task; label: string; fallback?: string }[] = [
    { id: 'analyze', label: '试卷与答案解析' },
    { id: 'read', label: '扫描答题卡识别' },
    { id: 'grade', label: '主观题评分' },
    { id: 'calculate', label: '成绩折算' },
    { id: 'grade_fast', label: '简单填空与客观复查', fallback: '沿用原任务模型' },
    { id: 'grade_strong', label: '推导、实验与配图题', fallback: '沿用主观题评分模型' },
  ];
  providers = {
    deepseek: 'DeepSeek',
    openai: 'OpenAI',
    anthropic: 'Anthropic',
    compatible: '自定义 OpenAI 兼容接口',
    mineru: 'MinerU',
  };
  constructor() {
    if (this.api.user?.admin && this.api.user.strong) {
      void this.load();
      void this.loadPrompt();
    }
  }
  async load() {
    try {
      this.config = await this.api.get<Config>('/admin/models');
      this.layout = this.config.tasks.layout;
    } catch (e) {
      this.api.fail(e);
    }
  }
  async loadPrompt() {
    try {
      this.prompt = await this.api.get<Prompt>('/admin/analysis-prompt');
      this.draft = this.prompt.value;
    } catch (e) {
      this.api.fail(e);
    }
  }
  async savePrompt(reset = false) {
    if (!this.prompt) return;
    this.savingPrompt = true;
    try {
      this.prompt = await this.api.put<Prompt>('/admin/analysis-prompt', {
        revision: this.prompt.revision,
        value: this.draft,
        reset,
      });
      this.draft = this.prompt.value;
      this.api.note(reset ? '已恢复默认提示词' : '已保存，新提交的解析任务将生效');
    } catch (e) {
      this.api.fail(e);
    } finally {
      this.savingPrompt = false;
    }
  }
  modelLabel(m: Model) {
    return (
      (m.endpoint
        ? m.endpoint.replace(/^https:\/\//, '').replace(/\/chat\/completions$/, '')
        : this.providers[m.provider]) +
      ' / ' +
      m.model +
      (m.environment ? ' · 环境变量' : '')
    );
  }
  get layoutProfile() {
    return this.config?.items.find((m) => m.provider === 'mineru' && m.id === this.layout);
  }
  get layoutMode() {
    return ['vlm', 'pipeline'].find(
      (name) => !this.config?.items.some((m) => !m.environment && m.provider === 'mineru' && m.model === name)
    );
  }
  addLayout() {
    this.edit();
    this.provider = 'mineru';
    this.model = this.layoutMode || 'vlm';
    this.thinking = 'default';
  }
  async saveLayout() {
    if (!this.config || this.savingLayout) return;
    this.savingLayout = true;
    const layout = this.layout ?? null;
    try {
      await this.api.post('/admin/tasks', { layout });
      this.config.tasks.layout = layout;
      this.config.layoutUnavailable = false;
      this.api.note(layout ? 'MinerU 版面解析已启用' : '已切换为本地 PDF 提取');
    } catch (e) {
      this.api.fail(e);
    } finally {
      this.savingLayout = false;
    }
  }
  edit(m?: Model) {
    this.replacing = m?.id;
    this.endpoint = m?.endpoint || '';
    this.editing = !!m;
    this.model = m?.model || 'deepseek-flash';
    this.provider = m?.provider || 'deepseek';
    this.thinking = m?.thinking ?? 'off';
    this.key = '';
    this.error = '';
    this.modal = true;
  }
  close() {
    this.key = '';
    this.modal = false;
  }
  async save() {
    this.busy = true;
    this.error = '';
    try {
      if (
        this.provider !== 'compatible' &&
        !this.editing &&
        this.config?.items.some(
          (m) => !m.environment && m.model === this.model.trim() && m.provider === this.provider
        )
      ) {
        this.error = '该模型已存在，请选择替换密钥。';
        return;
      }
      const request = this.api.put<{ id: string }>('/admin/models', {
        provider: this.provider,
        model: this.model,
        key: this.key,
        thinking: this.thinking,
        endpoint: this.provider === 'compatible' ? this.endpoint.trim() : '',
        replace: this.replacing,
      });
      this.key = '';
      const result = await request;
      this.close();
      this.api.note('密钥已加密保存');
      await this.load();
      if (this.provider === 'mineru') this.layout = result.id;
    } catch (e) {
      this.error = this.api.message(e);
    } finally {
      this.busy = false;
    }
  }
  async remove(m: Model) {
    try {
      await this.api.request('/admin/models/' + m.id, 'DELETE');
      this.api.note('已删除模型及密钥');
      await this.load();
    } catch (e) {
      this.api.fail(e);
    }
  }
  async adjust(m: Model, select: HTMLSelectElement) {
    this.adjusting = m.id;
    try {
      const result = await this.api.put<{ thinking: Thinking; updated: number }>(
        '/admin/models/' + m.id + '/thinking',
        { thinking: select.value }
      );
      Object.assign(m, result);
      this.api.note('已更新思考强度，下一次调用生效');
    } catch (e) {
      select.value = m.thinking;
      this.api.fail(e);
    } finally {
      this.adjusting = '';
    }
  }
  async probe(m: Model) {
    if (this.testing) return;
    this.testing = m.id;
    this.phase =
      m.provider === 'mineru' ? '正在解析一页合成样卷…' : '等待模型回复，开启思考后可能需要更长时间…';
    this.testRequest = new AbortController();
    try {
      const result = await this.api.request<{
        streamed: boolean;
        thinkingFallback: boolean;
        boxes?: number;
        visuals?: number;
      }>(
        '/admin/models/' + m.id + '/test',
        'POST',
        {},
        {
          signal: this.testRequest.signal,
          onPulse: (p) => {
            this.phase = describePulse(p) + (p.bytes ? ' · ' + p.bytes + ' 字节' : '');
          },
        }
      );
      if (m.provider === 'mineru') {
        this.api.note(
          'MinerU 连接成功，样卷返回 ' +
            result.boxes +
            ' 个版面元素，其中有 ' +
            result.visuals +
            ' 个可用图表或公式区域'
        );
        return;
      }
      this.api.note(
        result.thinkingFallback
          ? '连接成功，接口不支持所选思考强度，已使用模型默认设置'
          : result.streamed
            ? '模型连接成功，已收到流式响应'
            : '模型连接成功，但接口仅返回了普通 JSON，请检查流式设置'
      );
    } catch (e) {
      if (!this.testRequest.signal.aborted) this.api.fail(e);
    } finally {
      this.testRequest = undefined;
      this.testing = '';
    }
  }
  async assign() {
    this.active = 'assign';
    try {
      const tasks = Object.fromEntries(this.tasks.map(({ id }) => [id, this.config?.tasks[id] ?? null]));
      await this.api.post('/admin/tasks', tasks);
      this.api.note('任务模型已更新');
    } catch (e) {
      this.api.fail(e);
    } finally {
      this.active = '';
    }
  }
  get all() {
    return this.tasks.every((t) => t.fallback || this.config?.tasks[t.id]);
  }
}
