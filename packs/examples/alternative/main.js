// Only the public activation context is used. No shell or editor imports.
export async function activate(ctx){
  const macro=await ctx.services.discover('macro',1)
  const {h,mount}=ctx.views
  const uid=()=>crypto.randomUUID()
  const open=h('button','','独立服务')
  open.dataset.role='alternative'
  const dialog=h('dialog','')
  const status=h('pre','')
  const run=(id,label,fn)=>{
    const b=h('button','',label)
    b.dataset.role=id
    b.onclick=async()=>{
      b.disabled=true
      try{await fn()}catch(e){status.textContent=e.detail||e.message}
      finally{b.disabled=false}
    }
    return b
  }
  const tasks=h('section')
  // A click can be in transit from the shell while another task finishes.
  // Keep a button only for the lifetime of this task's stop permission.
  let controls=new Map()
  ctx.tasks.subscribe(snapshot=>{
    const next=new Map()
    for(const task of snapshot.active){
      if(!task.canStop)continue
      const {id,source}=task
      let entry=controls.get(id)
      if(entry?.task.source!==source){
        const button=run('stop-'+id,'',()=>{
          if(dialog.open&&controls.get(id)===entry)return ctx.tasks.control(entry.task,'stop')
        })
        entry={button,task}
      }
      entry.task=task
      entry.button.textContent='停止 '+task.name
      next.set(id,entry)
    }
    controls=next
    tasks.replaceChildren(...[...next.values()].map(entry=>entry.button))
  })
  dialog.append(h('h2','','独立服务示例'),run('save-run','新建并调试两个同名宏',async()=>{
    const {library,revision}=await macro.call('open',{})
    const ids=[uid(),uid()]
    for(const id of ids)library.items.push({id,kind:'macro',name:'同名任务',parent:null,steps:[{kind:'return',id:'end',value:1}]})
    const saved=await macro.call('put',{library,revision,created:ids,operationId:uid(),referenceVersion:2})
    for(const macroId of ids){
      const run={id:uid(),macroId,revision:saved.revision,debug:true}
      await macro.call('run',run)
    }
  }),tasks,status,run('alternative-close','关闭',()=>dialog.close()))
  mount('titlebar',open)
  mount('dialog',dialog)
  open.onclick=()=>dialog.showModal()
}
