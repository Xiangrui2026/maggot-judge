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
type Provider = 'deepseek' | 'openai' | 'anthropic' | 'compatible';
type Task = 'analyze' | 'read' | 'grade' | 'calculate';
interface Prompt {
  revision: number;
  value: string;
  updated: number;
  default: string;
  format: string;
}
interface Model {
  thinking: Thinking;
  endpoint: string;
  id: string;
  model: string;
  provider: Provider;
  updated: number;
}
interface Config {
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
  tasks: { id: Task; label: string }[] = [
    { id: 'analyze', label: '试卷与答案解析' },
    { id: 'read', label: '扫描答题卡识别' },
    { id: 'grade', label: '主观题评分' },
    { id: 'calculate', label: '成绩折算' },
  ];
  providers = {
    deepseek: 'DeepSeek',
    openai: 'OpenAI',
    anthropic: 'Anthropic',
    compatible: '自定义 OpenAI 兼容接口',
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
      m.model
    );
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
        this.config?.items.some((m) => m.model === this.model.trim() && m.provider === this.provider)
      ) {
        this.error = '该模型已存在，请选择替换密钥。';
        return;
      }
      const request = this.api.put('/admin/models', {
        provider: this.provider,
        model: this.model,
        key: this.key,
        thinking: this.thinking,
        endpoint: this.provider === 'compatible' ? this.endpoint.trim() : '',
        replace: this.replacing,
      });
      this.key = '';
      await request;
      this.close();
      this.api.note('密钥已加密保存');
      await this.load();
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
    this.phase = '等待模型回复，开启思考后可能需要更长时间…';
    this.testRequest = new AbortController();
    try {
      const result = await this.api.request<{ streamed: boolean; thinkingFallback: boolean }>(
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
      await this.api.post('/admin/tasks', this.config?.tasks);
      this.api.note('任务模型已更新');
    } catch (e) {
      this.api.fail(e);
    } finally {
      this.active = '';
    }
  }
  get all() {
    return this.tasks.every((t) => this.config?.tasks[t.id]);
  }
}
