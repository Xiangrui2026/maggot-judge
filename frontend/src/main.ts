import { Component, inject, provideAppInitializer, provideZoneChangeDetection } from '@angular/core';
import { bootstrapApplication } from '@angular/platform-browser';
import { registerLocaleData } from '@angular/common';
import zh from '@angular/common/locales/zh';
import { provideHttpClient } from '@angular/common/http';
import {
  provideRouter,
  Router,
  RouterOutlet,
  RouterLink,
  RouterLinkActive,
  NavigationStart,
  withInMemoryScrolling,
  Routes,
} from '@angular/router';
import { provideNzI18n, zh_CN } from 'ng-zorro-antd/i18n';
import { provideNzIcons } from 'ng-zorro-antd/icon';
import { NzButtonModule } from 'ng-zorro-antd/button';
import { NzDropDownModule } from 'ng-zorro-antd/dropdown';
import { NzAlertModule } from 'ng-zorro-antd/alert';
import { NzAvatarModule } from 'ng-zorro-antd/avatar';
import { NzModalModule } from 'ng-zorro-antd/modal';
import { Api, Icon, iconSet } from './ui';
import { Lobby } from './lobby';

registerLocaleData(zh);
const routes: Routes = [
  { path: '', component: Lobby, title: '考试大厅 · Maggot Judge' },
  { path: 'history', component: Lobby, title: '我的考试 · Maggot Judge', data: { view: 'history' } },
  { path: 'manage', component: Lobby, title: '考试管理 · Maggot Judge', data: { view: 'manage' } },
  {
    path: 'manage/new',
    loadComponent: () => import('./manage').then((m) => m.Manage),
    title: '创建考试 · Maggot Judge',
  },
  {
    path: 'manage/:id',
    loadComponent: () => import('./manage').then((m) => m.Manage),
    title: '管理考试 · Maggot Judge',
  },
  {
    path: 'review/:id',
    loadComponent: () => import('./review').then((m) => m.Review),
    title: '人工复核 · Maggot Judge',
  },
  {
    path: 'bank',
    loadComponent: () => import('./bank').then((m) => m.Bank),
    title: '主观题库 · Maggot Judge',
  },
  {
    path: 'exam/:id',
    loadComponent: () => import('./detail').then((m) => m.DetailPage),
    title: '考试详情 · Maggot Judge',
  },
  {
    path: 'sit/:id',
    loadComponent: () => import('./sit').then((m) => m.Sit),
    title: '在线答题 · Maggot Judge',
    canDeactivate: [(c: { leave: () => boolean }) => c.leave()],
  },
  {
    path: 'results/:id',
    loadComponent: () => import('./results').then((m) => m.Results),
    title: '成绩查询 · Maggot Judge',
  },
  {
    path: 'admin',
    loadComponent: () => import('./admin').then((m) => m.Admin),
    title: '模型与密钥 · Maggot Judge',
  },
  { path: '**', redirectTo: '' },
];
@Component({
  selector: 'mj-root',
  imports: [
    Icon,
    RouterLink,
    RouterLinkActive,
    RouterOutlet,
    NzAvatarModule,
    NzButtonModule,
    NzDropDownModule,
    NzModalModule,
    NzAlertModule,
  ],
  templateUrl: './app.html',
})
class App {
  api = inject(Api);
  router = inject(Router);
  failed = location.search.includes('login=failed');
  constructor() {
    this.router.events.subscribe((e) => {
      if (e instanceof NavigationStart) this.api.error.set('');
    });
  }
  get sitting() {
    return this.router.url.startsWith('/sit/');
  }
  get user() {
    return this.api.user;
  }
}
bootstrapApplication(App, {
  providers: [
    provideZoneChangeDetection({ eventCoalescing: true }),
    provideHttpClient(),
    provideNzI18n(zh_CN),
    provideNzIcons(iconSet),
    provideRouter(routes, withInMemoryScrolling({ scrollPositionRestoration: 'top' })),
    provideAppInitializer(() => inject(Api).init()),
  ],
}).catch(() => {
  document.body.textContent = '加载失败，请刷新后再试。';
});
