import { RichView } from './rich-view';
import { Component, inject, OnDestroy } from '@angular/core';
import { DecimalPipe } from '@angular/common';
import { ActivatedRoute, RouterLink } from '@angular/router';
import { NzTableModule } from 'ng-zorro-antd/table';
import { NzButtonModule } from 'ng-zorro-antd/button';
import { NzResultModule } from 'ng-zorro-antd/result';
import { NzSpinModule } from 'ng-zorro-antd/spin';
import { Icon, Score, Api, stamp, letter, kinds } from './ui';
@Component({
  selector: 'mj-results',
  imports: [
    RichView,
    Icon,
    RouterLink,
    NzResultModule,
    NzButtonModule,
    NzTableModule,
    NzSpinModule,
    DecimalPipe,
  ],
  templateUrl: './results.html',
})
export class Results implements OnDestroy {
  api = inject(Api);
  id = inject(ActivatedRoute).snapshot.params['id'];
  stamp = stamp;
  letter = letter;
  kinds = kinds;
  r?: Score;
  error = '';
  timer = 0;
  loading = false;
  gone = false;
  exporting = '';
  constructor() {
    void this.load();
  }
  async export() {
    if (!this.r || this.exporting) return;
    this.exporting = '正在排版';
    try {
      const fresh = await this.api.get<Score>('/exams/' + this.id + '/results');
      if (fresh.state !== 'graded' || this.gone) return;
      this.r = fresh;
      const { exportReport } = await import('./report-pdf');
      await exportReport(fresh, this.api.user?.name || '', (msg) => (this.exporting = msg));
      this.api.note('个人成绩报告已生成');
    } catch (e) {
      this.api.fail(e);
    } finally {
      this.exporting = '';
    }
  }
  async load() {
    clearTimeout(this.timer);
    this.loading = true;
    try {
      this.r = await this.api.get<Score>('/exams/' + this.id + '/results');
      this.error = '';
      if (!this.gone && this.r.state !== 'graded') this.timer = window.setTimeout(() => this.load(), 5000);
    } catch (e) {
      this.error = this.api.message(e);
    } finally {
      this.loading = false;
    }
  }
  ngOnDestroy() {
    this.gone = true;
    clearTimeout(this.timer);
  }
}
