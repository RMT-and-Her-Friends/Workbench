import {h,icon} from '../dom.js'
import {request,runtimeEvents} from '../protocol.js'
import {role,find,detail,confirmAction,notify,tool} from '../ai/controls.js'
import {editor,button,dialog,setCatalog,validate,macroTools} from './steps.js'
import {editTriggers} from './triggers.js'
import {sideContext,selectPanel,revealGroup,dismissOverlay} from '../views/sidebars.js'

const panel=find('#macro-workspace'),tree=find('.ml-tree'),canvas=find('.mc-canvas'),steps=find('.mc-steps')
const status=role('macro-status'),prompt=find('.mc-prompt'),log=find('.mc-log')
const visible=()=>document.body.classList.contains('macro-mode')
let uuid,edit,library,revision,active,run
const folded=new Set()
let version=0,saved=0,writing,timer,saveError='',logRows=new Map()
let monitoring={errors:{},pending:[]},logOwner

function describeTrigger(t){
  if(t.kind==='hotkey')return t.key
  if(t.kind==='interval')return '每 '+t.seconds+' 秒'
  if(t.kind==='daily')return '每天 '+t.time
  return (t.node.title||t.node.rawName)+' · '+(t.edge==='rising'?'出现':'消失')
}
function enabled(item){return item?.triggers?.filter(t=>t.enabled)??[]}
function triggerState(item,el){
  const list=enabled(item)
  if(!list.length){
    delete el.dataset.triggerState
    return ''
  }
  const errors=list.map(t=>monitoring.errors[t.id]).filter(Boolean)
  const pending=list.some(t=>monitoring.pending.includes(t.id))
  const state=monitoring.paused?'paused':errors.length?'error':pending?'pending':'ready'
  el.dataset.triggerState=state
  const lines=list.map(describeTrigger)
  if(state==='error')lines.push(...errors)
  if(state==='pending')lines.push('等待首次检测')
  if(state==='paused')lines.push('触发已暂停')
  return lines.join('\n')
}
function triggerButtons(){
  const b=role('macro-triggers')
  b.hidden=active?.kind!=='macro'
  b.disabled=!!run
  const count=enabled(active).length
  const info=triggerState(active,b)
  b.title=info||'设置启动方式'
  b.lastChild.textContent=b.dataset.triggerState==='error'?'触发异常':count?'触发器 · '+count:'触发器'
  const any=library?.items.some(item=>enabled(item).length)
  role('macro-resume').hidden=!monitoring.paused
  role('macro-pause').hidden=!any||monitoring.paused
  role('macro-pause').title=monitoring.emergency?'暂停全部触发器，当前宏继续运行。Ctrl+Alt+End 可紧急停止。':'暂停全部触发器。全局急停键不可用，请返回工作台停止。'
}
function applyMonitoring(next){
  const prev=monitoring
  monitoring=next
  triggerButtons()
  if(JSON.stringify(prev)!==JSON.stringify(next))libraryTree()
  if(!prev.paused&&next.paused)notify('已暂停全部触发器，可从标题栏恢复。')
  if(prev.paused&&!next.paused)notify('已恢复触发。')
  for(const [id,error] of Object.entries(next.errors)){
    if(prev.errors[id]===error)continue
    const item=library.items.find(m=>enabled(m).some(t=>t.id===id))
    if(item){notify(item.name+' · '+error);break}
  }
}
async function setPaused(paused){
  try{applyMonitoring(await request('macro.pauseTriggers',{paused}))}
  catch(error){notify(detail(error))}
}
function autoRun({id,macroId,triggerId}){
  // A library dialog may rename, move or delete the selected macro. Its
  // completion must never replace an authorization prompt for a live run.
  if(run||monitoring.paused||!library||find('#macro-triggers[open],#macro-pop[open],#action[open] [data-role^="macro-"]'))return
  const item=parent(macroId)
  const t=enabled(item).find(t=>t.id===triggerId)
  if(!t)return
  if(saved!==version||writing){
    notify('宏库尚未保存，已跳过本次触发。')
    return
  }
  const invalid=validate(item.steps)
  if(invalid){
    notify(item.name+' · '+invalid.msg)
    if(visible()&&active===item)edit.reveal(invalid.node)
    return
  }
  start(false,item,{id,label:describeTrigger(t)})
}

function saveState(){
  const b=role('macro-save')
  b.lastChild.textContent=saveError?'重试保存':writing?'保存中':version===saved?'已保存':'保存'
  b.title=saveError||'保存宏库 (Ctrl+S)'
  b.classList.toggle('mc-failed',!!saveError)
  b.disabled=!library||!!writing||version===saved||!!run
}
function persist(){
  clearTimeout(timer)
  if(writing)return writing
  if(!library||version===saved)return Promise.resolve(true)
  writing=(async()=>{
    try{
      while(saved!==version){
        const target=version
        const result=await request('macro.put',{library,revision})
        revision=result.revision
        saved=target
        saveError=''
        applyMonitoring(result.triggers)
      }
      return true
    }catch(error){
      saveError=detail(error)
      notify(saveError)
      return false
    }finally{writing=null;saveState()}
  })()
  saveState()
  return writing
}
function changed(){
  if(!library)return
  version++
  clearTimeout(timer)
  timer=setTimeout(persist,240)
  saveState()
  if(!run)resetLog()
}
export async function flushMacros(){
  if(run){
    const {done}=run
    stop()
    await Promise.race([done,new Promise(resolve=>setTimeout(resolve,3500))])
  }
  return persist()
}
export function leaveMacros(){
  document.body.classList.remove('macro-mode')
  edit.sidebar.dismiss()
  sideContext('chat')
  tree.querySelector('[aria-current]')?.removeAttribute('aria-current')
  find('.chat-item.active')?.setAttribute('aria-current','true')
}
export function macroKeys(e){
  if(e.key==='Escape'&&run){
    stop()
    return true
  }
  if(!visible()||find('dialog[open]'))return false
  if(e.key==='Escape'&&(dismissOverlay()||edit.sidebar.dismiss()))return true
  if(e.ctrlKey||e.metaKey){
    if(e.key.toLowerCase()==='s'){e.preventDefault();persist();return true}
    if(e.key==='Enter'){e.preventDefault();role('macro-run').click();return true}
  }
  return e.key==='Escape'
}
function actions(){
  const busy=!!run
  const current=active?.kind==='macro'
  edit.sidebar.state(current,busy)
  tree.inert=busy
  steps.inert=busy
  find('.mc-title').inert=busy
  for(const name of ['macro-new','macro-folder'])role(name).disabled=busy||!library
  role('macro-run').hidden=busy||!current
  role('macro-run').disabled=!current||!active.steps.some(s=>!s.disabled)
  role('macro-stop').hidden=!busy
  role('macro-stop').disabled=!!run?.stopping
  role('macro-live').hidden=!busy
  role('macro-live').classList.toggle('mc-other',busy&&run.item!==active)
  triggerButtons()
  saveState()
}
async function loadLibrary(){
  tree.replaceChildren()
  actions()
  try{
    const loaded=await request('macro.open')
    library=loaded.library
    revision=loaded.revision
    applyMonitoring(loaded.triggers)
    resetLog()
    render()
  }catch(error){
    tree.replaceChildren(h('p','',detail(error)),button('','重新读取',loadLibrary,'reload'))
  }
}

function parent(id){return library.items.find(i=>i.id===id)}
function path(item){
  const names=[]
  for(let cur=item;cur;cur=parent(cur.parent))names.unshift(cur.name)
  return names
}
const siblings=id=>library.items.filter(i=>(i.parent??null)===id)
function select(item,open=false){
  if(open){
    document.body.classList.add('macro-mode')
    revealGroup('macro-library-toggle')
    find('.chat-item[aria-current]')?.removeAttribute('aria-current')
  }
  if(visible())sideContext(item?.kind==='macro'?'macro':'folder')
  if(open&&item===active){
    libraryTree()
    return
  }
  active=item
  if(visible()&&item?.kind==='macro')selectPanel('ms-actions')
  for(let p=parent(item?.parent);p;p=parent(p.parent))folded.delete(p.id)
  edit.reset()
  if(logOwner!==item)resetLog()
  render()
  canvas.scrollTop=0
  tree.querySelector('[aria-current=true]')?.scrollIntoView({block:'nearest'})
}
function create(kind,dest=visible()?(active?.kind==='folder'?active.id:active?.parent??null):null){
  const item={id:uuid(),name:'',kind,parent:dest}
  const base=kind==='folder'?'新建文件夹':'新建宏'
  if(kind==='macro')item.steps=[]
  const names=new Set(siblings(dest).map(i=>i.name))
  item.name=base
  for(let i=2;names.has(item.name);i++)item.name=base+' '+i
  library.items.push(item)
  changed()
  select(item,true)
  if(kind==='folder')rename(item)
}
function rename(item){
  confirmAction({title:'重命名'+(item.kind==='macro'?'宏':'文件夹'),value:item.name,label:'保存',action:'macro-rename-ok',accept:name=>{
    item.name=name;changed();render()
  }})
  find('#action input').ariaLabel='名称'
}
function options(item){
  const folder=item.kind==='folder'
  const name=folder?'文件夹':'宏'
  const menu=h('div','mc-choices')
  const d=dialog(item.name,menu)
  const add=(key,label,symbol,fn)=>menu.append(button(key,label,()=>{d.close();fn()},symbol))
  if(folder){
    add('macro-inside','在此新建宏','plus',()=>create('macro',item.id))
    add('macro-subfolder','新建子文件夹','folder',()=>create('folder',item.id))
  }
  add('macro-rename','重命名','pen',()=>rename(item))
  add('macro-move','移动到…','folder',()=>{
    const choices=h('div','mc-choices')
    const dest=dialog('移动'+name,choices)
    for(const f of [null,...library.items.filter(i=>i.kind==='folder')]){
      if((f?.id??null)===(item.parent??null))continue
      let p=f
      while(p&&p!==item)p=parent(p.parent)
      if(p)continue
      choices.append(button('',f?path(f).join(' / '):'宏库根目录',()=>{
        dest.close();item.parent=f?.id??null;changed();select(active)
      },'folder'))
    }
    if(!choices.children.length)choices.append(h('p','','没有其他可用文件夹。'))
  })
  add('macro-delete','删除'+name,'trash',()=>{
    if(siblings(item.id).length)return notify('请先移出或删除文件夹中的内容。')
    confirmAction({title:'删除'+name+'？',description:'将从本机删除「'+item.name+'」，此操作无法恢复。',label:'删除',action:'macro-delete-ok',accept:()=>{
      library.items=library.items.filter(i=>i!==item)
      changed()
      select(active===item?parent(item.parent)||library.items[0]:active)
    }})
  })
}
function libraryTree(){
  const rows=document.createDocumentFragment()
  function visit(id,depth){
    for(const i of siblings(id)){
      const folder=i.kind==='folder'
      const row=h('div','ml-row')
      row.style.paddingLeft=Math.min(depth*13,85)+'px'
      const b=button('',h('span','',i.name),()=>{
        if(folder){
          if(folded.has(i.id))folded.delete(i.id)
          else if(!visible()||active===i)folded.add(i.id)
          if(!visible())return libraryTree()
        }
        select(i,true)
      },folder?'folder':'macro')
      b.title=path(i).join(' / ')
      if(folder){
        b.ariaExpanded=String(!folded.has(i.id))
        b.prepend(icon('down'))
        b.dataset.folderId=i.id
      }else{
        b.dataset.macroId=i.id
        const info=triggerState(i,b)
        if(info){
          b.title+='\n'+info
          const list=enabled(i)
          const hint=list.length===1&&list[0].kind==='hotkey'?list[0].key:list.length
          b.append(h('small','ml-trigger',icon('clock'),String(hint)))
        }
      }
      if(i===active&&visible()){row.classList.add('selected');b.ariaCurrent='true'}
      const more=tool('more','管理 '+i.name,()=>options(i))
      more.dataset.role='macro-menu'
      row.append(b,more)
      rows.append(row)
      if(folder&&!folded.has(i.id))visit(i.id,depth+1)
    }
  }
  visit(null,0)
  tree.replaceChildren(rows)
  if(!library.items.length)tree.append(h('p','','还没有宏'))
}
function render(){
  if(!library)return
  libraryTree()
  const title=find('.mc-title')
  title.replaceChildren()
  if(active){
    const crumbs=path(active)
    crumbs.pop()
    const renameBtn=button('macro-title',h('span','',active.name),()=>rename(active))
    renameBtn.title='重命名 · '+active.name
    renameBtn.append(icon('pen'))
    title.append(h('small','',['宏库',...crumbs].join(' / ')),renameBtn)
  }else title.append(h('strong','','宏库'))
  if(active?.kind==='macro')steps.replaceChildren(edit.section(active.steps))
  else steps.replaceChildren(h('div','mc-empty',icon('macro'),
    h('h3','',active?'在此文件夹中创建宏':'创建第一个宏'),
    h('p','','把常用动作按顺序组合，随时在本机运行。'),
    button('macro-first','新建宏',()=>create('macro'),'plus')))
  actions()
}

function setState(state,text){
  status.dataset.state=state
  status.replaceChildren(icon(({success:'check',error:'close',running:'clock',stopped:'stop'})[state]||'layers'),h('span','',text))
  status.title=text
  if(logRows.size)status.append(h('small','',log.hidden?'展开记录':'收起记录'),icon(log.hidden?'up':'down'))
  status.ariaExpanded=String(!log.hidden)
}
function clearMarks(){
  for(const c of steps.querySelectorAll('[data-state]'))delete c.dataset.state
}
function resetLog(){
  logOwner=null
  prompt.replaceChildren()
  logRows.clear()
  log.replaceChildren()
  log.hidden=true
  clearMarks()
  setState('idle','就绪')
}
function permission(data){
  const {id,ticket,preview,step}=data
  const buttons=h('div','mc-consent')
  const decide=async decision=>{
    buttons.inert=true
    try{await request('macro.decide',{id,ticket,decision})}
    catch(error){notify(detail(error));buttons.inert=false}
  }
  buttons.append(button('macro-deny','拒绝',()=>decide('deny')))
  if(data.rememberable&&!run.pick)buttons.append(button('macro-allow','本次运行允许此工具',()=>decide('chat')))
  const once=button('macro-once','允许一次',()=>decide('once'))
  once.className='primary'
  buttons.append(once)
  prompt.replaceChildren(h('strong','',(run.trigger?run.item.name+' · ':'')+'请确认操作 · '+step.name),
    h('pre','',[step.input,preview].filter(Boolean).join('\n')),buttons)
  role('macro-live').lastChild.textContent='宏等待确认 · '+run.item.name
}
function update(data){
  if(!run||data.id!==run.id)return
  const {nodeId,step,result,ticket}=data
  const target=run.item===active?steps.querySelector('[data-node-id="'+nodeId+'"]'):null
  const implicit=step.name==='list_windows'&&target&&target.dataset.action!=='list_windows'
  if(data.windows&&run.pick){
    if(data.truncated)notify('窗口过多，无法确认标题唯一。请减少打开的窗口后再试。')
    else run.windows=data.windows
  }
  if(ticket&&!run.stopping)permission(data)
  else{
    prompt.replaceChildren()
    role('macro-live').lastChild.textContent='宏运行中 · '+run.item.name
  }
  if(run.pick)return
  if(target){
    target.dataset.state=step.state
    if(!['success','error','denied'].includes(step.state))target.scrollIntoView({block:'nearest'})
  }
  if(!logRows.has(step.seq)){
    const row=h('div','mc-event')
    logRows.set(step.seq,row)
    log.append(row)
  }
  const row=logRows.get(step.seq)
  row.dataset.state=step.state
  const title=step.name==='list_windows'?'列出窗口':target?.querySelector('strong')?.textContent||step.name
  const text=({approval:'等待授权',running:'执行中',success:'已完成',denied:'已拒绝',error:'失败'})[step.state]||'准备执行'
  row.replaceChildren(h('div','',h('span','',step.seq+'  '+title),h('small','',text)))
  const output=implicit?step.output:result??step.output
  if(output!=null && output!==''){
    const body=h('pre','',String(output))
    body.dataset.role='macro-result'
    row.append(body)
  }
  log.scrollTop=log.scrollHeight
  setState('running',run.prefix+title+' · '+text+'　'+run.shortcut)
}
function complete(job,error,stopped=false,ms){
  if(job!==run)return
  run=null
  prompt.replaceChildren()
  if(job.pick){
    job.resolve(error||stopped?null:job.windows)
    if(error&&!stopped)notify(error)
  }else{
    if(stopped){
      for(const el of panel.querySelectorAll('[data-state=running],[data-state=approval]'))el.dataset.state='stopped'
      for(const label of log.querySelectorAll('[data-state=stopped] small'))label.textContent='已停止'
    }
    log.hidden=!logRows.size
    setState(stopped?'stopped':error?'error':'success',job.prefix+(stopped?'已停止':error||'运行完成 · '+ms+' ms'))
    if(job.trigger&&error&&!stopped&&!visible())notify(job.item.name+' · '+error)
    job.resolve()
  }
  actions()
}
function stop(){
  const job=run
  if(!job||job.stopping)return
  job.stopping=true
  prompt.replaceChildren()
  actions()
  setState('running','正在停止…')
  if(!job.started)return
  request('macro.stop',{id:job.id}).catch(error=>{
    if(run===job){job.stopping=false;actions();notify(detail(error))}
  })
}
function start(pick=false,item=active,trigger=null){
  if(run)return
  let resolve
  const done=new Promise(r=>resolve=r)
  const prefix=trigger?item.name+' · '+trigger.label+' · ':''
  const job=run={id:uuid(),shortcut:'Esc 停止',pick,resolve,done,item,trigger,prefix}
  if(!trigger)dismissOverlay()
  role('macro-live').lastChild.textContent=pick?'选择窗口':'宏运行中 · '+item.name
  actions()
  if(!pick){resetLog();logOwner=item;setState('running',prefix+'正在启动…')}
  ;(async()=>{
    if(!pick){
      if(!await persist())return complete(job,saveError)
      if(job.stopping)return complete(job,null,true)
    }
    job.started=true
    await request(pick?'macro.windows':'macro.run',{id:job.id,revision,macroId:item?.id,trigger:trigger?.id})
  })().catch(error=>complete(job,detail(error)))
  return done
}
async function pickWindow(){
  const slot=find('#macro-triggers[open] .mt-approval')
  if(slot)slot.append(prompt)
  const windows=await start(true)
  if(slot)status.before(prompt)
  if(!windows)return
  const options=h('div','mc-choices')
  const d=dialog('选择目标窗口',h('p','','运行时按完整标题查找，重名的窗口需要先区分。'),options)
  return new Promise(resolve=>{
    d.onclose=()=>{d.onclose=null;resolve()}
    for(const w of windows){
      if(!w.title)continue
      const b=button('',h('span','',w.title),()=>{resolve(w.title);d.close()},'screen')
      b.title=w.title
      options.append(b)
    }
    if(!options.children.length)options.append(h('p','','没有可用窗口'))
  })
}

export function initMacros(config){
  uuid=config.uuid
  const pickers={pickWindow}
  if(navigator.platform.startsWith('Win'))pickers.pickImage=()=>request('macro.image').catch(error=>{notify(detail(error))})
  edit=editor({uuid,change:changed,render,pickers})
  role('macro-live').onclick=()=>{if(run)select(run.item,true)}
  role('macro-pause').onclick=()=>setPaused(true)
  role('macro-resume').onclick=()=>setPaused(false)
  role('macro-triggers').onclick=()=>{
    if(run||active?.kind!=='macro')return
    const item=active
    editTriggers({item,library,uuid,tools:macroTools(),pickers,errors:monitoring.errors,save:async triggers=>{
      if(!await persist())return false
      const old=item.triggers
      item.triggers=triggers
      changed()
      const ok=await persist()
      if(!ok){item.triggers=old;version=saved;saveError='';saveState()}
      libraryTree()
      triggerButtons()
      return ok
    }})
  }
  role('macro-new').onclick=()=>create('macro')
  role('macro-folder').onclick=()=>create('folder')
  role('macro-run').onclick=()=>{
    if(run||active?.kind!=='macro')return
    const error=validate(active.steps)
    if(error){
      edit.reveal(error.node)
      notify(error.msg)
      return
    }
    start()
  }
  role('macro-save').onclick=persist
  role('macro-stop').onclick=stop
  status.onclick=()=>{
    if(!logRows.size)return
    log.hidden=!log.hidden
    setState(status.dataset.state,status.title)
  }
  runtimeEvents.addEventListener('catalog',({detail})=>{
    setCatalog(detail)
    edit.sidebar.catalog()
    if(library&&!run)render()
  })
  loadLibrary()
  runtimeEvents.addEventListener('macro.triggers',({detail})=>{if(library)applyMonitoring(detail)})
  runtimeEvents.addEventListener('macro.trigger',({detail})=>{if(!config.isClosing())autoRun(detail)})
  runtimeEvents.addEventListener('macro.hotkey',({detail})=>{
    if(run?.id===detail.id)run.shortcut=detail.enabled?'Ctrl + Alt + End 停止':'全局快捷键不可用 · 返回工作台按 Esc'
  })
  runtimeEvents.addEventListener('macro.step',({detail})=>update(detail))
  runtimeEvents.addEventListener('macro.done',({detail})=>{
    if(run?.id===detail.id)complete(run,detail.error,detail.cancelled,detail.ms)
  })
}
