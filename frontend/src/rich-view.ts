import { Component, Input, OnChanges, ViewChild, ElementRef } from '@angular/core';
import { NzModalModule } from 'ng-zorro-antd/modal';
import { fragment, picture } from './format';
import { Figure } from './ui';
import katex from 'katex';
import 'katex/contrib/mhchem';

export function typeset(host: HTMLElement, tex: string, displayMode = false) {
  try {
    katex.render(tex, host, {
      trust: false,
      throwOnError: true,
      displayMode,
      strict: 'ignore',
      maxExpand: 500,
      maxSize: 10,
    });
  } catch {
    host.textContent = tex;
    host.classList.add('formula-unparsed');
  }
}

@Component({
  selector: 'mj-view',
  imports: [NzModalModule],
  template: `
    <div class="rich-view" #output></div>
    @if (zoom) {
      <nz-modal
        [nzVisible]="true"
        [nzTitle]="zoom.alt"
        [nzWidth]="1050"
        [nzFooter]="null"
        (nzOnCancel)="zoom = null"
        ><ng-container *nzModalContent>
          <div class="image-zoom">
            <img [src]="zoom.src" [alt]="zoom.alt" (click)="actual = !actual" [class.actual]="actual" />
          </div> </ng-container
      ></nz-modal>
    }
  `,
})
export class RichView implements OnChanges {
  @Input({ required: true }) value = '';
  @Input() figures?: Figure[];
  @Input() exam = '';
  @Input() preview = false;
  @ViewChild('output', { static: true }) output!: ElementRef<HTMLDivElement>;
  zoom: HTMLImageElement | null = null;
  actual = false;
  ngOnChanges() {
    const html = fragment(this.value || '');
    for (const item of html.querySelectorAll<HTMLElement>('span[data-formula]')) {
      typeset(item, item.dataset['formula'] || '', item.dataset['display'] === '1');
    }
    for (const item of html.querySelectorAll<HTMLElement>('span[data-figure]')) {
      const index = Number(item.dataset['figure']);
      const f = this.figures?.[index - 1];
      if (!f) {
        item.textContent = '【插图 ' + index + '，请查看试题原卷】';
        continue;
      }
      const image = picture(this.exam, this.figures, index);
      const host = document.createElement('span');
      host.className = 'question-graphic';
      const open = () => {
        this.actual = false;
        this.zoom = image;
      };
      if (!this.preview) {
        image.tabIndex = 0;
        image.setAttribute('role', 'button');
        image.onclick = (e) => {
          e.stopPropagation();
          open();
        };
        image.onkeydown = (e) => {
          if (e.key === 'Enter' || e.key === ' ') {
            e.preventDefault();
            e.stopPropagation();
            open();
          }
        };
      }
      host.append(image);
      image.onerror = () => {
        host.classList.add('missing');
        host.append('图片加载失败，请查看试题原卷。');
      };
      if (/^原(?:表|公式)/.test(f.alt)) {
        const details = document.createElement('details');
        details.className = 'original-table';
        const summary = document.createElement('summary');
        summary.textContent = f.alt.startsWith('原表') ? '查看原表图片' : '查看原公式图片';
        details.append(summary, host);
        item.replaceWith(details);
      } else item.replaceWith(host);
    }
    for (const table of html.querySelectorAll('table')) {
      const wrapper = document.createElement('div');
      wrapper.className = 'table-scroll';
      wrapper.tabIndex = 0;
      wrapper.setAttribute('role', 'region');
      wrapper.setAttribute('aria-label', '数据表格');
      table.replaceWith(wrapper);
      wrapper.append(table);
    }
    this.output.nativeElement.replaceChildren(html);
  }
}
