import {Component,inject} from '@angular/core';
import {FormsModule} from '@angular/forms';
import {NzButtonModule} from 'ng-zorro-antd/button';
import {NzSelectModule} from 'ng-zorro-antd/select';
import {NzInputModule} from 'ng-zorro-antd/input';
import {NzTableModule} from 'ng-zorro-antd/table';
import {NzModalModule} from 'ng-zorro-antd/modal';
import {NzPopconfirmModule} from 'ng-zorro-antd/popconfirm';
import {NzAlertModule} from 'ng-zorro-antd/alert';
import {NzResultModule} from 'ng-zorro-antd/result';
import {Api,Icon,stamp} from './ui';
type Provider='deepseek'|'openai'|'anthropic';
type Task='analyze'|'read'|'grade'|'calculate';
interface Model{id:string;model:string;provider:Provider;updated:number}
interface Config{items:Model[];tasks:Record<Task,string|null>;demo:boolean}
@Component({selector:'mj-admin',imports:[Icon,FormsModule,NzButtonModule,NzSelectModule,NzInputModule,NzTableModule,NzModalModule,NzAlertModule,NzPopconfirmModule,NzResultModule],templateUrl:'./admin.html'})
export class Admin{
 api=inject(Api);stamp=stamp;config?:Config;modal=false;busy=false;active='';testing='';error='';
 provider:Provider='deepseek';model='deepseek-flash';key='';editing=false;
 tasks:{id:Task;label:string}[]=[{id:'analyze',label:'试卷与答案解析'},{id:'read',label:'扫描答题卡识别'},{id:'grade',label:'主观题评分'},{id:'calculate',label:'成绩折算'}];
 providers={deepseek:'DeepSeek',openai:'OpenAI',anthropic:'Anthropic'};
 constructor(){if(this.api.user?.admin&&this.api.user.strong)void this.load()}
 async load(){try{this.config=await this.api.get<Config>('/admin/models')}catch(e){this.api.fail(e)}}
 edit(m?:Model){this.editing=!!m;this.model=m?.model||'deepseek-flash';this.provider=m?.provider||'deepseek';this.key='';this.error='';this.modal=true}
 close(){this.key='';this.modal=false}
 async save(){
  this.busy=true;this.error='';
  try{
   if(!this.editing&&this.config?.items.some(m=>m.model===this.model.trim()&&m.provider===this.provider)){this.error='该模型已存在，请选择替换密钥。';return}
   const request=this.api.put('/admin/models',{provider:this.provider,model:this.model,key:this.key});
   this.key='';await request;this.close();this.api.note('密钥已加密保存');await this.load()
  }catch(e){this.error=this.api.message(e)}finally{this.busy=false}
 }
 async remove(m:Model){
  try{await this.api.request('/admin/models/'+m.id,'DELETE');this.api.note('已删除模型及密钥');await this.load()}
  catch(e){this.api.fail(e)}
 }
 async probe(m:Model){
  this.testing=m.id;
  try{await this.api.post('/admin/models/'+m.id+'/test');this.api.note('模型连接成功')}
  catch(e){this.api.fail(e)}finally{this.testing=''}
 }
 async assign(){this.active='assign';
  try{await this.api.post('/admin/tasks',this.config?.tasks);this.api.note('任务模型已更新')}
  catch(e){this.api.fail(e)}finally{this.active=''}
 }
 get all(){return this.tasks.every(t=>this.config?.tasks[t.id])}
}
