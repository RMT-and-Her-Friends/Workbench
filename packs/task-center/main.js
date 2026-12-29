let h,icon,copyTaskId

const labels={queued:'排队中',running:'运行中',checking:'确认运行状态中',approval:'待确认',pausing:'暂停中',paused:'已暂停',stopping:'停止中',success:'已完成',error:'失败',stopped:'已停止',skipped:'已跳过'}
function row({id,name,kind,parentId,parentName,detached,saveAs},state){
  const heading=h('div','task-heading',h('strong','',name),saveAs?h('span','task-output',saveAs):null,
    h('span','task-kind',kind),h('span','task-state',labels[state]))
  const code=h('code','',id),info=h('div','task-id','ID',code)
  const el=h('div','task-row',heading,info)
  el.dataset.taskId=id
  el.dataset.state=state
  if(parentId){
    el.dataset.parentId=parentId
    el.dataset.detached=String(detached)
    const copy=h('button','task-copy',icon('copy'))
    copy.title=copy.ariaLabel='复制任务 ID'
    copy.onclick=async()=>{
      try{
        await (copyTaskId?copyTaskId(id):navigator.clipboard.writeText(id))
        copy.replaceChildren(icon('check'))
        setTimeout(()=>copy.replaceChildren(icon('copy')),1400)
      }catch{
        window.getSelection().selectAllChildren(code)
        copy.replaceChildren('按 Ctrl+C 复制')
      }
    }
    const parent=h('span','','父任务 · '+parentName+' #'+parentId.slice(0,8))
    parent.title=parentName+' · '+parentId
    info.append(copy,parent)
  }
  return el
}

function button(role,label,run,glyph){
  const b=h('button','',glyph?icon(glyph):null,label)
  b.type='button'
  b.dataset.role=role
  b.onclick=run
  return b
}

export function activate(ctx){
  const {tasks:service,notify,commands,views}=ctx
  h=views.h
  copyTaskId=views.copyTaskId
  icon=views.icon
  const template=h('template')
  template.innerHTML=`<button data-role="macro-tasks" data-task-center data-icon="layers" aria-haspopup="dialog" aria-controls="macro-tasks" aria-live="polite" title="任务中心 · 查看进行中的任务和最近记录">任务</button>
  <dialog id="macro-tasks" class="task-center" data-role="macro-task-panel" aria-labelledby="task-heading">
    <div class="dialog-title">
      <h2 id="task-heading">任务中心</h2>
      <span role="status"></span>
      <span class="task-actions"></span>
      <button data-role="task-close" data-icon="close" data-dismiss aria-label="关闭" autofocus></button>
    </div>
    <p role="alert"></p>
    <div class="task-list">
      <div class="task-active"></div>
      <section hidden>
        <h3>待确认失败与最近记录</h3>
        <div class="task-history"></div>
      </section>
    </div>
  </dialog>`
  const [open,panel]=template.content.children
  for(const el of template.content.querySelectorAll('[data-icon]'))el.prepend(icon(el.dataset.icon))
  views.mount('titlebar',open)
  views.mount('dialog',panel)
  panel.querySelector('[data-dismiss]').onclick=()=>panel.close()
  const summary=panel.querySelector('[role=status]'),warning=panel.querySelector('[role=alert]')
  const active=panel.querySelector('.task-active'),history=panel.querySelector('.task-history')
  const toolbar=panel.querySelector('.task-actions'),rows=new Map()
  let lastHistory='',lastToolbar=''
  function actionButton(action,close){
    const b=button(action.role,action.label,()=>{
      if(close)panel.close()
      action.run()
    },action.icon)
    b.disabled=!!action.disabled
    b.title=action.title||''
    b.classList.add('task-action')
    return b
  }
  // The shell can still be dispatching a click when the frame serializes a
  // newer snapshot. Keep the node ID for each continuously available control.
  // Revocation retires that button, even if the same action later returns.
  function control(entry,action,permission,label,glyph){
    const {record,controls,el}=entry
    let b=controls.get(action)
    if(!record[permission]){
      b?.remove()
      controls.delete(action)
      return
    }
    if(b)return
    b=button('task-'+action,label,()=>{
      const current=entry.record
      if(panel.open&&rows.get(current.id)===entry&&controls.get(action)===b&&current[permission])
        return service.control(current,action)
    },glyph)
    el.firstChild.insertBefore(b,controls.get('stop')??null)
    controls.set(action,b)
  }
  function render(record,finished=false,pinned=false){
    const {state,id,step,stage,source,startedAt,owner,native,external,name,kind,parentId,parentName,detached,saveAs}=record
    const attrs=service.attributes(record)
    const old=!finished&&rows.get(id)
    const key=JSON.stringify([source,startedAt,owner,native,external,name,kind,parentId,parentName,detached,saveAs,attrs])
    const retained=old&&old.key===key
    const el=retained?old.el:row(record,state),heading=el.firstChild
    const expanded=!!old&&!!old.el.querySelector('details[open]')
    if(retained){
      el.dataset.state=state
      heading.querySelector('.task-state').textContent=labels[state]
      // Provider actions and approvals are bound to a specific presentation.
      for(const child of heading.querySelectorAll('small,.task-action'))child.remove()
      for(const child of el.querySelectorAll('.task-detail,.task-prompt'))child.remove()
    }else Object.assign(el.dataset,attrs)
    const before=heading.querySelector('button')
    if(finished){
      if(record.timedOut)heading.querySelector('.task-state').textContent='运行超时'
      const elapsed=record.ms!=null?' · '+record.ms+' ms':''
      const repeats=record.count>1?' × '+record.count:''
      heading.append(h('small','',new Date(record.endedAt).toLocaleTimeString('zh-CN')+elapsed+repeats))
      if(record.result)el.append(h('pre','',record.result))
    }else if(stage||step){
      heading.insertBefore(h('small','',step?'第 '+step+' 步':stage),before)
    }
    if(record.timeline?.length||record.artifacts?.length){
      const detail=h('details','task-detail')
      detail.append(h('summary','','执行记录'))
      for(const event of record.timeline??[])detail.append(h('div','',
        new Date(event.at).toLocaleTimeString('zh-CN')+' · '+(event.stage||event.state)+(event.step?' · 第 '+event.step+' 步':'')))
      for(const path of record.artifacts??[])detail.append(h('pre','',path))
      detail.open=expanded
      el.append(detail)
    }
    for(const action of service.actions(record,{finished,pinned}))heading.insertBefore(actionButton(action,true),before)
    if(pinned)heading.append(button('task-ack',record.count>1?'确认这 '+record.count+' 次失败':'确认失败',()=>service.acknowledge(record)))
    if(finished)return el
    const entry=retained?old:{key,el,controls:new Map()}
    entry.record=record
    control(entry,'pause','canPause','暂停','pause')
    control(entry,'resume','canResume','继续','play')
    control(entry,'stop','canStop','停止','stop')
    if(state==='approval'){
      const prompt=service.prompt(record)
      if(prompt.length)el.append(h('div','task-prompt',...prompt))
    }
    if(!old)active.append(el)
    else if(!retained){
      const focus=old.el.contains(document.activeElement)&&document.activeElement.dataset.role
      old.el.replaceWith(el)
      if(focus)el.querySelector('[data-role="'+CSS.escape(focus)+'"]')?.focus({preventScroll:true})
    }
    rows.set(id,entry)
  }
  function update({active:list,waiting,errors,recent,failures}){
    open.classList.toggle('task-waiting',waiting>0)
    open.classList.toggle('task-failed',!waiting&&errors>0)
    const label=waiting?'任务待确认 · '+waiting+(errors?' / 失败 '+errors:''):errors?'任务失败 · '+errors:list.length?'任务 · '+list.length:'任务'
    if(open.lastChild.textContent!==label)open.lastChild.textContent=label
    if(!panel.open)return
    summary.textContent=list.length+' 项进行中'+(waiting?' · '+waiting+' 项待确认':'')+(errors?' · '+errors+' 项失败':'')
    const actions=[...commands.menu('tasks.toolbar'),...service.toolbar()],signature=JSON.stringify(actions)
    if(signature!==lastToolbar){
      toolbar.replaceChildren(...actions.map(a=>actionButton(a,false)))
      lastToolbar=signature
    }
    const ids=new Set(list.map(t=>t.id))
    for(const [id,{el}] of rows)if(!ids.has(id)){el.remove();rows.delete(id)}
    for(const record of list){
      const view=JSON.stringify([service.attributes(record),service.actions(record),service.version?.(record)])
      if(rows.get(record.id)?.record.revision!==record.revision||rows.get(record.id)?.view!==view){
        render(record)
        rows.get(record.id).view=view
      }
    }
    const key=[...failures,...recent].map(t=>t.revision+'-'+t.count+JSON.stringify(service.actions(t))).join(',')+'/'+errors
    if(key===lastHistory)return
    lastHistory=key
    history.parentElement.hidden=!recent.length&&!errors
    const pinned=new Set(failures.map(t=>t.id))
    const rest=recent.filter(t=>!pinned.has(t.id))
    history.replaceChildren(...failures.map(t=>render(t,true,true)),
      ...(failures.length&&rest.length?[h('h3','','最近活动')]:[]),...rest.map(t=>render(t,true)))
  }
  service.subscribe(update)
  ctx.events.on('commands.changed',()=>update(service.snapshot()))
  open.onclick=()=>commands.execute('tasks.open')
  commands.register('tasks.open',id=>{
    if(!panel.open&&document.querySelector('dialog[open]')){
      notify('请先关闭当前对话框，再打开任务中心。')
      return
    }
    warning.textContent=''
    if(!panel.open)panel.showModal()
    update(service.snapshot())
    service.refresh()
    panel.querySelector('.task-list').scrollTop=0
    if(id){
      const target=panel.querySelector('[data-task-id="'+CSS.escape(id)+'"]')
      if(target){
        views.reveal?.(target)
        target.tabIndex=-1
        target.focus({preventScroll:true})
        target.scrollIntoView({block:'nearest'})
      }
    }
  })
  ctx.services.provide('tasks.navigation',1,{open:id=>commands.execute('tasks.open',id)})
  panel.onclose=()=>{
    if(panel.open)return
    rows.clear()
    active.replaceChildren()
    history.replaceChildren()
    lastHistory=lastToolbar=''
  }
  commands.register('tasks.warn',message=>{if(panel.open)warning.textContent=message;else notify(message)})
  commands.register('tasks.alert',name=>{if(!panel.open)notify('「'+name+'」等待确认，请打开标题栏的任务面板。')})
}
