import { Component, inject, OnDestroy } from '@angular/core';
import { ActivatedRoute, RouterLink, Router } from '@angular/router';
import { NzButtonModule } from 'ng-zorro-antd/button';
import { NzAlertModule } from 'ng-zorro-antd/alert';
import { NzModalModule } from 'ng-zorro-antd/modal';
import { NzSpinModule } from 'ng-zorro-antd/spin';
import { Api, Detail, Icon, phase, stamp } from './ui';
@Component({
  selector: 'mj-detail',
  imports: [RouterLink, NzButtonModule, NzAlertModule, NzModalModule, NzSpinModule, Icon],
  templateUrl: './detail.html',
})
export class DetailPage implements OnDestroy {
  api = inject(Api);
  router = inject(Router);
  id = inject(ActivatedRoute).snapshot.params['id'];
  exam?: Detail;
  error = '';
  stamp = stamp;
  phase = phase;
  now = this.api.now();
  confirm = false;
  busy = false;
  timer = window.setInterval(() => (this.now = this.api.now()), 1000);
  constructor() {
    this.api
      .get<Detail>('/exams/' + this.id)
      .then((e) => {
        this.exam = e;
        this.now = this.api.now();
      })
      .catch((e) => (this.error = this.api.message(e)));
  }
  ngOnDestroy() {
    clearInterval(this.timer);
  }
  async start() {
    this.busy = true;
    try {
      const a = await this.api.post<{ id: string }>('/exams/' + this.id + '/start');
      await this.router.navigate(['/sit', a.id]);
    } catch (e) {
      this.confirm = false;
      this.api.fail(e);
    } finally {
      this.busy = false;
    }
  }
}
