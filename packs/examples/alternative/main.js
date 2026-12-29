// Only the public activation context is used. No shell or editor imports.
export async function activate(ctx){
  const macro=await ctx.services.discover('macro',1)
  const ai=await ctx.services.discover('ai',1)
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
  const tasks=h('section')
  ctx.tasks.subscribe(snapshot=>{
    tasks.replaceChildren(...snapshot.active.map(t=>run('stop-'+t.id,'停止 '+t.name,()=>ctx.tasks.control(t,'stop'))))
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
  }),tasks,h('h3','','本机模拟模型'),base,model,question,run('ask','发送',async()=>{
    const profile={base:base.value,model:model.value}
    if(!/^http:\/\/127\.0\.0\.1:\d+\/v1$/.test(profile.base))throw Error('仅用于本机测试')
    await ai.call('configure',{...profile,key:'',checkRunning:true})
    const turn={...profile,kind:'ask',content:question.value,chatId:uid(),id:uid(),forkId:uid(),tools:[],updated:Date.now()}
    const {ticket,preview}=await ai.call('prepare',turn)
    if(preview)throw Error('需要先核对历史记录')
    await ai.call('generate',{...turn,ticket,decision:'send'})
  }),status,run('alternative-close','关闭',()=>dialog.close()))
  ai.on('delta',({text})=>{status.textContent+=text})
  ai.on('done',({error})=>{if(error)status.textContent=error})
  mount('titlebar',open)
  mount('dialog',dialog)
  open.onclick=()=>dialog.showModal()
}
