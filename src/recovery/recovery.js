import {request,exit,runtimeEvents} from './protocol.js'
import {taskFeed} from './task-feed.js'
import {recoveryPlan} from './service-recovery.js'
import {h} from './dom.js'
const out=document.querySelector('pre')
const issue=document.querySelector('#issue')
const report=e=>{issue.textContent=e.code==='writeUnknown'?'结果未确认，刷新诊断后再决定是否继续。':e.detail||e.message}
const run=fn=>async event=>{
 const button=event?.currentTarget instanceof HTMLButtonElement?event.currentTarget:null
 if(button)button.disabled=true
 issue.textContent=''
 try{await fn()}catch(e){report(e)}finally{if(button)button.disabled=false}
}
function action(label,fn){
 const button=h('button','',label)
 button.onclick=run(fn)
 return button
}
function review(row,text,yes,no){
 const controls=h('div')
 const decide=fn=>async()=>{
  controls.inert=true
  try{await fn()}finally{controls.inert=false}
 }
 const confirm=action('确认',decide(yes))
 confirm.dataset.confirm=''
 const cancel=action('取消',decide(no))
 cancel.dataset.cancel=''
 controls.append(cancel,confirm)
 row.replaceChildren(h('span','',text),controls)
 cancel.focus()
}
const tasks=taskFeed({load:params=>request('tasks.snapshot',params),report})
runtimeEvents.addEventListener('tasks.changed',({detail})=>tasks.changed(detail.revision))
tasks.subscribe(({active})=>{
 const list=document.querySelector('#tasks')
 list.replaceChildren()
 if(!active.length)list.textContent='当前没有运行中的任务'
 for(const task of active){
  const row=h('div','row',h('span','',task.name,h('small','',task.source+' · '+task.id)))
  if(task.canStop&&(task.native||task.external)){
   row.append(action('停止',async()=>{
    const reply=await request('tasks.control',{id:task.id,source:task.source,action:'stop'})
    if(!reply.dispatched)throw Error('未能转交停止请求，请核对任务来源。')
    await tasks.refresh()
   }))
  }else row.append(h('small','',task.state==='stopping'?'正在停止':'当前无法停止'))
  list.append(row)
 }
})
async function approvals(){
 const list=document.querySelector('#approvals')
 const saved=await request('tools.approvals')
 list.replaceChildren()
 if(!saved.length)list.textContent='没有保存的免问规则'
 for(const item of saved){
  const name=item.plugin+' · '+(item.tool||'插件默认规则')
  const scope=item.source+' · '+item.mode+' · 修订 '+item.stamp.slice(0,12)
  const row=h('div','row',h('span','',name,h('small','',scope)))
  row.append(action('撤回',()=>review(row,'撤回 '+name+'（'+scope+'）的免问授权？',async()=>{
   await request('tools.revoke',item)
   await approvals()
  },approvals)))
  list.append(row)
 }
}
const states={dormant:'按需启动',starting:'正在连接',available:'响应正常',busy:'忙碌',checking:'正在检查',
 unresponsive:'无响应',disconnected:'连接断开',terminated:'已退出',unconfirmed:'退出状态未知'}
let reviewing=false
runtimeEvents.addEventListener('services.recovered',run(async()=>{await services()}))
async function services(){
 if(reviewing)return
 const list=document.querySelector('#services')
 const rows=await request('services.list')
 if(reviewing)return
 list.replaceChildren()
 if(!rows.length)list.textContent='当前没有已启用的服务'
 for(const service of rows){
  const {name,health}=service
  const background={manual:'需人工核对上次运行结果',resuming:'正在恢复后台服务',failed:'后台恢复失败'}
  const status=service.startupIssue||background[service.background]||states[health.status]||health.status
  const row=h('div','row',h('span','',name,h('small','',status+' · '+service.stamp.slice(0,12))))
  const plan=recoveryPlan(service)
  if(plan)row.append(action(plan.label,async()=>{
   if(reviewing)return
   if(plan.retry){await plan.retry();return services()}
   reviewing=true
   try{
    const preview=await plan.prepare()
    const finish=fn=>async()=>{
     try{await fn()}finally{reviewing=false;await services()}
    }
    const names=preview.affected.map(p=>p.service+'（'+p.tasks.length+' 个任务）').join('、')
    review(row,(preview.force?'需要强制结束并重启 ':'准备重启 ')+names,finish(preview.confirm),finish(preview.cancel))
   }catch(e){reviewing=false;throw e}
  }))
  list.append(row)
 }
}
const on=(name,fn)=>document.getElementById(name).onclick=run(fn)
window.rmtRequestClose=exit
on('exit',exit)
on('reset',async()=>{
 const fallback=document.getElementById('bundled').hidden?'下次进入恢复页面':'改用程序随附的默认工作台'
 if(!confirm('清除已安装的工作台和回退记录，'+fallback+'？'))return
 await request('updates.resetUI')
 await refresh()
 out.textContent='已重置，请退出后重新启动。'
})
on('rollback',async()=>{
 await request('updates.rollbackUI')
 await refresh()
 out.textContent='已回退，请退出后重新启动。'
})
async function refresh(){
 const {ui,frontend,switchable}=await request('updates.status')
 document.getElementById('switch').hidden=!switchable||window.rmtRecovery
 on('switch',()=>request('updates.switchUI',{sha256:switchable,workspaces:{}}))
 const bundled=Boolean(frontend.builtinName)
 document.querySelector('#bundled code').textContent=bundled?frontend.builtinName+'.zip':''
 document.getElementById('reset').textContent=bundled?'恢复默认工作台':'清除工作台安装与回退记录'
 document.getElementById('bundled').hidden=!bundled
 const rollback=document.getElementById('rollback')
 rollback.hidden=!frontend.previousVersion
 rollback.textContent='回退到 '+frontend.previousVersion
 document.getElementById('reset').hidden=!frontend.installedVersion&&!frontend.stateWarning
 const {plugins,pluginWarnings:warnings=[]}=await request('tools.catalog')
 const list=document.querySelector('#plugins')
 list.replaceChildren()
 out.textContent=[ui.warning,frontend.stateWarning,bundled&&'默认工作台版本 '+frontend.builtinVersion,
  frontend.installedVersion&&'已安装工作台 '+frontend.installedVersion,'已发现 '+plugins.length+' 个插件',...warnings].filter(Boolean).join('\n')
 for(const p of plugins){
  const button=document.createElement('button')
  button.textContent=(p.enabled?'停用 ':'启用 ')+p.name+' '+p.version
  button.onclick=run(async()=>{
   if(!p.enabled&&!confirm('仅启用信任的插件。该插件可以本机用户身份执行代码。继续启用 '+p.name+'？'))return
   await request('plugins.setEnabled',{name:p.name,stamp:p.stamp,enabled:!p.enabled})
   await refresh()
  })
  list.append(button)
 }
 // 某一份账本损坏时仍保留其他管理入口。
 await Promise.all([tasks.refresh(),services(),approvals()].map(p=>p?.catch(report)))
 document.documentElement.dataset.ready='true'
}
on('refresh',refresh)
on('install',async()=>{
 const file=document.querySelector('input').files[0]
 if(!file)return
 const kind=file.name.toLowerCase().endsWith('.rmtui')?'frontend':'plugin'
 const {ticket,chunk}=await request('updates.begin',{kind,size:file.size})
 for(let offset=0;offset<file.size;offset+=chunk){
  const bytes=new Uint8Array(await file.slice(offset,offset+chunk).arrayBuffer())
  let raw=''
  for(let i=0;i<bytes.length;i+=8192)raw+=String.fromCharCode(...bytes.subarray(i,i+8192))
  await request('updates.append',{ticket,offset,data:btoa(raw)})
 }
 const info=await request('updates.preview',{ticket})
 const name=info.kind==='frontend'?'工作台插件 '+(info.name||''):info.name
 const trust=info.pinned?'文件与本版默认工作台一致。':info.signed?'发布签名已验证。':'未签名，请确认来源可信。'
 const scope=info.kind==='frontend'?'':['本地文件 '+file.name,'SHA-256 · '+info.sha256,...info.disclosures,'仅安装文件，保持停用。'].join('\n')
 if(!confirm('安装 '+name+' '+info.version+'？\n'+trust+'\n'+scope))return request('updates.cancel',{ticket})
 await request('updates.install',{ticket})
 await refresh()
 out.textContent+=info.kind==='frontend'?'\n工作台已安装，可立即切换或重新启动。':'\n插件安装完成。'
})
run(refresh)()
