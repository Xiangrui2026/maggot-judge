import { RichView } from './rich-view';
import { Component, inject } from '@angular/core';
import { FormsModule } from '@angular/forms';
import { RouterLink } from '@angular/router';
import { NzInputModule } from 'ng-zorro-antd/input';
import { NzPaginationModule } from 'ng-zorro-antd/pagination';
import { NzEmptyModule } from 'ng-zorro-antd/empty';
import { Api, BankEntry, Icon, letter } from './ui';
@Component({
  selector: 'mj-bank',
  imports: [FormsModule, RouterLink, NzInputModule, NzPaginationModule, NzEmptyModule, Icon, RichView],
  template: `
    <div class="row between page-head wrap">
      <div>
        <h1>主观题库</h1>
        <p>来自你创建的考试，可在组卷核对时复用。</p>
      </div>
      <div class="search">
        <mj-i n="search" /><input
          nz-input
          type="search"
          placeholder="搜索题干或考试名称"
          [(ngModel)]="term"
          (ngModelChange)="page = 1"
        />
      </div>
    </div>
    <div class="stack">
      @for (item of filtered.slice((page - 1) * 10, page * 10); track $index) {
        <section class="panel stack">
          <div class="row between wrap">
            <a [routerLink]="['/manage', item.exam]">{{ item.title }} · 第 {{ item.number }} 题</a
            ><span class="muted">{{ item.question.points }} 分</span>
          </div>
          <mj-view [value]="item.question.text" [figures]="item.question.figures" [exam]="item.exam" />
          @if (item.linked?.length) {
            <details>
              <summary>随题复用的客观小问 · {{ item.linked?.length }} 题</summary>
              @for (child of item.linked; track $index) {
                <article class="note">
                  <b>原卷 {{ child.source_no }} · {{ child.points }} 分</b>
                  <mj-view [value]="child.text" [figures]="child.figures" [exam]="item.exam" />
                  @for (opt of child.options; track $index) {
                    <div class="report-option">
                      <b>{{ letter($index) }}.</b
                      ><mj-view [value]="opt" [figures]="child.figures" [exam]="item.exam" />
                    </div>
                  }
                  <b>答案 {{ child.correct.join('、') }}</b>
                  <mj-view [value]="child.rubric" />
                </article>
              }
            </details>
          }
          <details>
            <summary>参考答案与评分标准</summary>
            <mj-view class="note" [value]="item.question.rubric" />
          </details>
        </section>
      } @empty {
        <section class="panel empty"><nz-empty nzNotFoundContent="暂无符合条件的主观题" /></section>
      }
    </div>
    @if (filtered.length > 10) {
      <nz-pagination class="pager" [(nzPageIndex)]="page" [nzTotal]="filtered.length" />
    }
  `,
})
export class Bank {
  api = inject(Api);
  items: BankEntry[] = [];
  term = '';
  page = 1;
  letter = letter;
  constructor() {
    this.api
      .get<{ items: BankEntry[] }>('/bank')
      .then((v) => (this.items = v.items))
      .catch((e) => this.api.fail(e));
  }
  get filtered() {
    return this.items.filter((b) =>
      (b.title + b.question.text).toLowerCase().includes(this.term.toLowerCase())
    );
  }
}
