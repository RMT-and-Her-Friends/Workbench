// Only the public activation context is used. No shell or editor imports.
export async function activate(ctx){
  const macro=await ctx.services.discover('macro',1)
  const {h,mount}=ctx.views
  const uid=()=>crypto.randomUUID()
  const open=h('button','','独立服务')
  open.dataset.role='alternative'
  const dialog=h('dialog','')
  const status=h('pre','')
  const model=h('input'),base=h('input'),question=h('input')
  for(const [input,key] of [[model,'model'],[base,'base'],[question,'question']]){
    input.placeholder=key
    input.dataset.field=key
  }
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
  const tasks=h('section'),chat=h('section')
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
  }),tasks,chat,status,run('alternative-close','关闭',()=>dialog.close()))
  const send=ai=>run('ask','发送',async()=>{
    const profile={base:base.value,model:model.value}
    if(!/^http:\/\/127\.0\.0\.1:\d+\/v1$/.test(profile.base))throw Error('仅用于本机测试')
    await ai.call('configure',{...profile,key:'',checkRunning:true})
    const turn={...profile,kind:'ask',content:question.value,chatId:uid(),id:uid(),forkId:uid(),tools:[],updated:Date.now()}
    const {ticket,preview}=await ai.call('prepare',turn)
    if(preview)throw Error('需要先核对历史记录')
    await ai.call('generate',{...turn,ticket,decision:'send'})
  })
  // Discover the optional service on each opening. Its absence or a slow
  // handshake must not withhold the editor or bind a later click to a new provider.
  let generation=0
  const listeners=[]
  dialog.onclose=()=>{
    generation++
    for(const off of listeners.splice(0))off()
    chat.replaceChildren()
  }
  mount('titlebar',open)
  mount('dialog',dialog)
  open.onclick=async()=>{
    dialog.showModal()
    const current=++generation
    const ai=await ctx.services.discover('ai',1).catch(()=>undefined)
    if(current!==generation||ctx.signal.aborted||!dialog.open)return
    if(!ai||!['configure','prepare','generate'].every(ai.supports)){
      const unavailable=h('p','','本机模型服务不可用，仍可编辑和调试宏。')
      unavailable.dataset.role='ai-unavailable'
      chat.replaceChildren(unavailable)
      return
    }
    listeners.push(ai.on('delta',({text})=>{status.textContent+=text}),
      ai.on('done',({error})=>{if(error)status.textContent=error}))
    chat.replaceChildren(h('h3','','本机模拟模型'),base,model,question,send(ai))
  }
}
