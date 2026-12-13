import {Component,Input,inject} from '@angular/core';
import {FormsModule} from '@angular/forms';
import {NzSelectModule} from 'ng-zorro-antd/select';
import {NzInputModule} from 'ng-zorro-antd/input';
import {NzButtonModule} from 'ng-zorro-antd/button';
import {NzInputNumberModule} from 'ng-zorro-antd/input-number';
import {NzPopconfirmModule} from 'ng-zorro-antd/popconfirm';
import {NzModalModule} from 'ng-zorro-antd/modal';
import {Icon,Question,Kind,kinds,letter,MathText,Api,BankEntry} from './ui';
@Component({selector:'mj-editor',imports:[FormsModule,Icon,NzInputModule,NzInputNumberModule,NzSelectModule,NzButtonModule,NzPopconfirmModule,NzModalModule,MathText],templateUrl:'./editor.html'})
export class Editor {
 @Input()questions:Question[]=[];@Input()locked=false;
 letter=letter;kinds=kinds;types=Object.keys(kinds) as Kind[];
 bank=false;items:BankEntry[]=[];api=inject(Api);term='';
 get filtered(){return this.items.filter(b=>(b.title+b.question.text).toLowerCase().includes(this.term.toLowerCase()))}
 async open(){try{this.items=(await this.api.get<{items:BankEntry[]}>('/bank')).items;this.bank=true}catch(e){this.api.fail(e)}}
 add(item?:Question){this.questions.push(item?structuredClone(item):{kind:'single',text:'',points:5,partial:0,options:['','','',''],correct:[],rubric:''});this.bank=false}
 track(index:number){return index}
 change(q:Question,kind:Kind){
  q.kind=kind;q.correct=[];q.partial=0;
  q.options=kind==='written'?[]:kind==='bool'?['正确','错误']:q.options.length?q.options:['','','',''];
 }
 toggle(q:Question,l:string){q.correct=q.correct.includes(l)?q.correct.filter(k=>k!==l):q.kind==='multi'?[...q.correct,l].sort():[l]}
 move(i:number,d:number){this.questions.splice(i+d,0,...this.questions.splice(i,1))}
}
