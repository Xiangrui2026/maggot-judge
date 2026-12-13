import { Component, inject, OnDestroy } from '@angular/core';
import { ActivatedRoute, RouterLink } from '@angular/router';
import { FormsModule } from '@angular/forms';
import { NzButtonModule } from 'ng-zorro-antd/button';
import { NzInputModule } from 'ng-zorro-antd/input';
import { NzEmptyModule } from 'ng-zorro-antd/empty';
import { NzTabsModule } from 'ng-zorro-antd/tabs';
import { NzPaginationModule } from 'ng-zorro-antd/pagination';
import { NzSpinModule } from 'ng-zorro-antd/spin';
import { NzResultModule } from 'ng-zorro-antd/result';
import { Icon, Api, Summary, phase, stamp, stage, statuses } from './ui';
@Component({
  selector: 'mj-lobby',
  imports: [
    FormsModule,
    RouterLink,
    Icon,
    NzButtonModule,
    NzInputModule,
    NzTabsModule,
    NzEmptyModule,
    NzPaginationModule,
    NzSpinModule,
    NzResultModule,
  ],
  templateUrl: './lobby.html',
})
export class Lobby implements OnDestroy {
  api = inject(Api);
  view: string = inject(ActivatedRoute).snapshot.data['view'] || 'hall';
  manage = this.view === 'manage';
  hall = this.view === 'hall';
  title = this.hall ? '考试大厅' : this.manage ? '考试管理' : '我的考试';
  intro = this.hall
    ? this.api.user
      ? '查看开放和受邀的考试，选择一场开始答题。'
      : '浏览公开考试，登录后可查看受邀考试和答题进度。'
    : this.manage
      ? '管理试卷、考生答卷与成绩复核。'
      : '继续上次的答题，或查看已交卷考试的成绩与排名。';
  tabs = this.hall
    ? ['全部考试', '进行中', '未开始', '已结束']
    : this.manage
      ? ['全部考试', '已发布', '草稿', '待复核']
      : ['全部记录', '答题中', '待出分', '已出分'];
  index = 0;
  query = '';
  items: Summary[] = [];
  loading = false;
  error = '';
  page = 1;
  stamp = stamp;
  now = this.api.now();
  timer = 0;
  get allowed() {
    return this.hall || (this.manage ? this.api.user?.teacher : !!this.api.user);
  }
  constructor() {
    if (this.allowed) {
      void this.load();
      this.timer = window.setInterval(() => {
        this.now = this.api.now();
        if (
          this.items.some(
            (i) => i.state === 'analyzing' || i.progress === 'queued' || i.progress === 'review'
          )
        )
          void this.load(true);
      }, 15000);
    }
  }
  ngOnDestroy() {
    clearInterval(this.timer);
  }
  async load(silent = false) {
    if (!silent) this.loading = true;
    try {
      this.items = (await this.api.get<{ items: Summary[] }>('/exams?view=' + this.view)).items;
      this.now = this.api.now();
      this.error = '';
      if (!silent) this.page = 1;
    } catch (e) {
      this.error = this.api.message(e);
    } finally {
      this.loading = false;
    }
  }
  state(i: Summary) {
    return this.manage
      ? stage[i.state]
      : i.progress
        ? i.progress === 'failed'
          ? '待复核'
          : statuses[i.progress]
        : phase(i.settings, this.now);
  }
  link(i: Summary) {
    return this.manage
      ? '/manage/' + i.id
      : i.progress && !['running', 'paused'].includes(i.progress)
        ? '/results/' + i.id
        : '/exam/' + i.id;
  }
  action(i: Summary) {
    return this.manage
      ? i.pending
        ? '复核答卷'
        : '管理考试'
      : i.progress === 'graded'
        ? '查看成绩'
        : i.progress === 'paused' || i.progress === 'running'
          ? '继续考试'
          : i.progress
            ? '查看进度'
            : phase(i.settings, this.now) === '进行中'
              ? '进入考试'
              : '查看详情';
  }
  rank(i: Summary) {
    return this.hall ? ['进行中', '未开始', '已结束'].indexOf(phase(i.settings, this.now)) : 0;
  }
  get matches() {
    const term = this.query.toLowerCase().trim();
    return this.items.filter((i) => (i.settings.title + ' ' + i.author).toLowerCase().includes(term));
  }
  inTab(i: Summary, n: number) {
    if (!n) return true;
    if (this.manage)
      return n === 1 ? i.state === 'published' : n === 2 ? i.state !== 'published' : i.pending > 0;
    if (this.hall) return phase(i.settings, this.now) === this.tabs[n];
    return n === 1
      ? ['running', 'paused'].includes(i.progress || '')
      : n === 2
        ? ['queued', 'review', 'failed'].includes(i.progress || '')
        : i.progress === 'graded';
  }
  count(n: number) {
    return this.matches.filter((i) => this.inTab(i, n)).length;
  }
  get filtered() {
    return this.matches
      .filter((i) => this.inTab(i, this.index))
      .sort(
        (a, b) =>
          this.rank(a) - this.rank(b) ||
          (this.hall && this.rank(a) === 1 ? a.settings.opens - b.settings.opens : b.created - a.created)
      );
  }
  get cards() {
    return this.filtered.slice((this.page - 1) * 9, this.page * 9);
  }
}
