// The shell owns the rendered nodes. No plugin HTML, event attributes, URLs
// or scripts are inserted into the shell. Every call uses this activation's ctx.
const tags=new Set('button input select option dialog h1 h2 h3 h4 div section header footer span pre p code label small strong b em output textarea ul li details summary br'.split(' '))
function renderer(ctx,send,style){
  // Parse a limited presentation stylesheet. Do not install plugin CSS
  // globally, import resources, position overlays or accept arbitrary rules.
  const scope='v'+crypto.randomUUID()
  if(style){
    const sheet=new CSSStyleSheet()
    sheet.replaceSync(style)
    const rules=[]
    for(const rule of sheet.cssRules){
      if(!(rule instanceof CSSStyleRule)||rule.cssRules?.length)continue
      const declarations=[]
      for(const key of rule.style){
        if(!/^(?:background(?:-color)?|color|font(?:-size|-weight)?|border(?:-[a-z]+)?|padding(?:-[a-z]+)?|margin(?:-[a-z]+)?|(?:min-|max-)?(?:width|height)|gap|flex(?:-[a-z]+)?|display|align-items|justify-content|overflow(?:-[a-z]+)?|white-space|user-select|text-align|accent-color)$/.test(key))continue
        const value=rule.style.getPropertyValue(key)
        if(!/url\s*\(|image|attr\s*\(|[{};]/i.test(value))declarations.push(key+':'+value)
      }
      if(!/[{}]/.test(rule.selectorText))rules.push(rule.selectorText+'{'+declarations.join(';')+'}')
    }
    const el=document.createElement('style')
    el.textContent='@scope ([data-view-scope="'+scope+'"]) {'+rules.join('\n')+'}'
    document.head.append(el)
    ctx.onDispose(()=>el.remove())
  }
  let elements=new Map()
  const mounts=new Map(),closing=new WeakMap()
  const inputs=()=>[...elements].filter(([,el])=>el.matches('input,textarea,select')).map(([id,el])=>[id,el.value,el.checked])
  // Render replies cross a MessagePort. A previous reply can arrive after
  // focus has already moved to another control. Preserve each live edit
  // until the frame has processed that edit, even for unfocused controls.
  let edit=0
  const edited=new WeakMap()
  function dispatch(event,target){
    if(event==='input'||event==='change'){
      const field=elements.get(target)
      if(field)edited.set(field,++edit)
    }
    send({event,target,inputs:inputs(),edit})
  }
  function listen(el,id){
    for(const name of ['click','input','change','close']){
      el.addEventListener(name,e=>{
        if(name==='click'&&!el.matches('button,summary'))return
        if(name==='close'&&closing.get(el)){
          closing.set(el,closing.get(el)-1)
          return
        }
        e.stopPropagation()
        dispatch(name,id)
      })
    }
  }
  ctx.onDispose(()=>{for(const off of mounts.values())off();mounts.clear();elements.clear()})
  return (views,focus,acknowledged=0)=>{
    const next=new Map(),wanted=new Set()
    let count=0
    function draw(n,depth){
      if(++count>24000||depth>40)throw Error('视图过大')
      if(typeof n==='string')return document.createTextNode(n)
      if(!tags.has(n.tag)||!Number.isSafeInteger(n.id)||next.has(n.id))throw Error('不支持的视图节点')
      let el=elements.get(n.id)
      if(!el){
        el=document.createElement(n.tag)
        if(n.tag==='button')el.type='button'
        listen(el,n.id)
      }
      next.set(n.id,el)
      {
        el.className=String(n.className??'')
        for(const [key,value] of Object.entries(n.dataset))if(/^(taskId|taskCenter|state|parentId|detached|[a-z]+Id)$/.test(key))el.dataset[key]=value
        for(const [key,value] of n.attrs)if(/^(aria-[a-z-]+|id|role|tabindex|autofocus)$/.test(key))el.setAttribute(key,value)
        if(n.dataset.glyph){
          if(!el.firstChild)el.append(ctx.views.icon(n.dataset.glyph))
          return el
        }
        if(n.dataset.prompt&&ctx.tasks?.prompt){
          const record=ctx.tasks.snapshot().active.find(t=>t.id===n.dataset.prompt)
          if(record)el.replaceChildren(...ctx.tasks.prompt(record))
          return el
        }
      }
      if(n.tag==='details')el.open=!!n.open
      el.hidden=!!n.hidden
      el.title=String(n.title??'')
      if('disabled' in el)el.disabled=!!n.disabled
      const current=(edited.get(el)??0)<=acknowledged
      if(n.tag==='input'&&current){
        el.type=['checkbox','number','search','text','password'].includes(n.type)?n.type:'text'
        el.checked=!!n.checked
      }
      if('placeholder' in el)el.placeholder=String(n.placeholder??'')
      for(const k of ['role','events','field']){
        if(typeof n.dataset?.[k]==='string')el.dataset[k]=n.dataset[k]
        else delete el.dataset[k]
      }
      const children=n.children.map(c=>draw(c,depth+1)),keep=new Set(children)
      for(const [i,child] of children.entries()){
        const old=el.childNodes[i]
        if(child===old)continue
        // Preserve sibling identity and keyboard focus across status changes.
        if(old?.nodeType===Node.TEXT_NODE&&child.nodeType===Node.TEXT_NODE){
          if(old.data!==child.data)old.data=child.data
        }else if(!old)el.append(child)
        else if(!keep.has(old))el.replaceChild(child,old)
        else el.insertBefore(child,old)
      }
      while(el.childNodes.length>children.length)el.lastChild.remove()
      if(current&&el.matches('input,select,textarea,option')&&document.activeElement!==el)el.value=String(n.value??'')
      return el
    }
    for(const [slot,node] of views){
      const el=draw(node,0)
      if(slot==='dialog'&&node.tag!=='dialog')throw Error('对话框视图需要 dialog 节点')
      el.dataset.viewScope=scope
      wanted.add(el)
      if(!mounts.has(el))mounts.set(el,ctx.views.mount(slot,el))
      if(node.tag==='dialog'){
        if(node.open&&!el.open)el.showModal()
        if(!node.open&&el.open){
          // The frame already closed this dialog. Do not echo a delayed
          // close event into the next opening of the same instance.
          closing.set(el,(closing.get(el)??0)+1)
          el.close()
        }
      }
    }
    for(const [el,off] of mounts)if(!wanted.has(el)){off();mounts.delete(el)}
    elements=next
    if(focus&&next.has(focus)){
      const el=next.get(focus)
      el.focus({preventScroll:true})
      el.scrollIntoView({block:'nearest'})
    }
  }
}

export function isolate(ctx,{manifest,scripts,style,layout:markup,platform}){
  const layout=manifest.layout===true
  const frame=document.createElement('iframe')
  frame.hidden=true
  frame.inert=true
  frame.setAttribute('sandbox',layout?'allow-scripts allow-forms':'allow-scripts')
  frame.title=ctx.id
  const {port1:port,port2}=new MessageChannel()
  const send=data=>{if(!ctx.signal.aborted&&(ctx.available()||data.reply||data.failure))port.postMessage(data)}
  ctx.onAvailability(suspended=>port.postMessage({suspended}))
  const draw=renderer(ctx,send,layout?null:style)
  const subs=new Map(),pending=new Map()
  let serial=0,started=false,lifecycleCallback
  const cleanupHooks=new Set(['prepareDisable','flush','saved','guardExit','stop','failure'])
  const invoke=(callback,...args)=>send({callback,args})
  const ask=(callback,...args)=>new Promise((resolve,reject)=>{
    if(!ctx.available()&&(callback!==lifecycleCallback||!cleanupHooks.has(args[0])))
      return reject(Error('工作区已失效'))
    const reply=++serial
    const timer=setTimeout(()=>{pending.delete(reply);reject(Error('插件回调超时'))},30000)
    pending.set(reply,(value,error)=>{clearTimeout(timer);if(error)reject(Error(error));else resolve(value)})
    send({callback,args,reply})
  })
  const store=kind=>{
    if(!['storage','configuration'].includes(kind))throw Error('未知存储')
    return ctx[kind]
  }
  const initial=ctx.tasks?.snapshot?.()
  const available=()=>Object.fromEntries(Object.entries(manifest.uses??{}).flatMap(([id,version])=>{
    const api=ctx.services.get(id,version)
    return api?[[id,{version,methods:Object.keys(api)}]]:[]
  }))
  const stores={}
  for(const kind of ['storage','configuration']){
    if(!manifest.permissions.includes(kind))continue
    stores[kind]=ctx[kind].entries()
  }
  const actions=new Map()
  function describe(list,key){
    return list.map(({run,...meta},i)=>{
      const id=JSON.stringify([key,i,meta.role,meta.id,meta.registration])
      actions.set(id,run)
      return {...meta,action:id}
    })
  }
  function presentation(snapshot){
    actions.clear()
    const menus=Object.fromEntries((manifest.menus??[]).map(slot=>[slot,describe(ctx.commands.menu(slot),['menu',slot])]))
    if(!ctx.tasks?.actions||!manifest.permissions.includes('tasks.render'))return {menus}
    const rows=Object.create(null)
    const pinned=new Set(snapshot.failures.map(t=>t.id))
    const recent=snapshot.recent.filter(t=>!pinned.has(t.id))
    for(const t of [...snapshot.active,...snapshot.failures,...recent]){
      const flags={finished:!snapshot.active.includes(t),pinned:pinned.has(t.id)}
      rows[t.id]={version:ctx.tasks.prompt(t).length,attrs:ctx.tasks.attributes(t),actions:describe(ctx.tasks.actions(t,flags),[t.source,t.id,t.revision])}
    }
    return {menus,rows,toolbar:describe(ctx.tasks.toolbar(),'toolbar')}
  }
  const jobs=new Map(),requests=new Map()
  let provider,surface,activate,decoration,view,index=[],guarded=false
  const localActions=(list=[])=>list.map(({action,...data})=>({...data,run:()=>{
    if(data.reveal)activate?.()
    return ask(decoration.cb,action)
  }}))
  const latestRow=t=>decoration.rows.find(r=>r.id===t.id&&r.revision===t.revision)
  const lifecycle=new Set(['resize','prepareDisable','stop','resume','flush','saved','failure','guardExit','review','checkTools','security','reveal'])
  const registered=ctx.workspace.commands(ids=>send({commands:ids}))
  const catalog=manifest.permissions.includes('tools.catalog')?ctx.workspace.catalog(value=>send({catalog:value})):undefined
  const methods={
    present(source,label,cb,interrupted){
      if(view||!ctx.tasks?.snapshot)throw Error('需要任务读取权限')
      decoration={cb,rows:[],toolbar:[]}
      view=ctx.tasks.present(source,{
        label,
        interrupted:(id,taskId)=>{if(interrupted&&ctx.available())invoke(interrupted,id,taskId)},
        attributes:t=>latestRow(t)?.attributes??{},
        actions:t=>localActions(latestRow(t)?.actions),
        toolbar:()=>localActions(decoration.toolbar),
        prompt:job=>job.nodes
      })
    },
    decorate(rows,toolbar){
      if(!view)throw Error('请先注册任务视图')
      decoration.rows=rows
      decoration.toolbar=toolbar
      view.refresh()
    },
    mark(id,data,taskId){
      if(!data){view.forget(id,taskId);view.refresh();return}
      const nodes=data.map(item=>{
        const el=document.createElement(item.buttons?'div':'pre')
        el.textContent=item.text??''
        for(const button of localActions(item.buttons)){
          const b=document.createElement('button')
          b.dataset.role=button.role
          b.textContent=button.label
          b.disabled=!!button.disabled
          b.onclick=button.run
          el.append(b)
        }
        return el
      })
      view.prompt({id,taskId,approval:true,nodes})
      view.refresh()
    },
    lookup(id,taskId){return view.lookup(id,taskId)},
    editRecord(op,id,value){
      if(!['rename','remove'].includes(op))throw Error('未知任务操作')
      return view[op](id,value)
    },
    hooks(names,cb){
      if(!activate)throw Error('请声明工作区布局')
      lifecycleCallback=cb
      const api={}
      for(const key of names){
        if(!lifecycle.has(key))continue
        api[key]=(...args)=>{
          if(['reveal','checkTools','security'].includes(key))activate()
          if(['resize','resume'].includes(key))return invoke(cb,key,args)
          return ask(cb,key,args).then(value=>{
            if(key==='guardExit'){guarded=!!value;if(guarded)activate()}
            return value
          })
        }
      }
      api.journalItems=()=>index
      api.journalLabels=manifest.workspace?.journalLabels
      ctx.workspace.hooks(api)
    },
    index(rows){
      if(!Array.isArray(rows))throw Error('日志索引必须为数组')
      index=rows.filter(row=>row&&typeof row.id==='string'&&typeof row.name==='string')
        .map(({id,name})=>({id,name}))
    },
    clipboard:text=>ctx.workspace.copy(text),
    journal:(op,arg)=>ctx.workspace.journal(op,arg),
    manager:()=>ctx.workspace.openManager(),
    retryClose(){if(guarded){guarded=false;ctx.workspace.closeAgain()}},
    tools:(method,params)=>ctx.workspace.tools(method,params),

    register(source,label,cb){
      if(provider)throw Error('重复注册任务')
      if(source!==ctx.id&&!source?.startsWith(ctx.id+'.'))throw Error('任务来源需要使用插件名称或其子命名空间')
      provider=ctx.tasks.register(source,{
        label:String(label||source),describe:job=>job.info,
        control:(job,action)=>ask(cb,job.id,action,job.execution)
      })
      ctx.onDispose(()=>jobs.clear())
    },
    report(op,id,info,outcome,execution){
      if(!provider)throw Error('未注册任务')
      if(op==='activity')return provider.activity(info)
      if(op==='rename')return provider.rename(id,info)
      if(op==='remove')return provider.remove(id)
      const current=jobs.get(id)
      if(!Number.isSafeInteger(execution)||execution<1||current&&current.execution!==execution)
        throw Error('任务运行已变更')
      if(op==='finish'){
        if(current){jobs.delete(id);current.info=info;provider.finish(current,outcome)}
      }else if(op==='update'){
        const job=current??{id,execution}
        job.info=info
        jobs.set(id,job)
        provider.update(job)
      }
    },
    navigate:(method,target)=>{
      if(!['open','reveal'].includes(method))throw Error('未知导航')
      return ctx.navigation?.[method](target)
    },
    shortcut(chord,cb){subs.set(cb,ctx.shortcuts.bind(chord,()=>invoke(cb)))},
    createWindow(cb){surface=ctx.windows.create(data=>invoke(cb,data))},
    renderWindow(data){surface.render(data)},

    provide(id,v,keys){
      ctx.services.provide(id,v,Object.fromEntries(keys.map(([key,cb])=>[key,(...args)=>ask(cb,...args)])))
    },
    action(key){return actions.get(key)?.()},
    acknowledge(record){return ctx.tasks.acknowledge(record)},
    copyTaskId(id){
      if(!manifest.permissions.includes('tasks.control')||!manifest.permissions.includes('tasks.read'))throw Error('未授权')
      const s=ctx.tasks.snapshot()
      if([...s.active,...s.recent,...s.failures].some(t=>t.id===id))return navigator.clipboard.writeText(id)
    },
    notify:message=>ctx.notify(String(message)),
    async discover(id,v){
      const service=await ctx.services.discover(id,v)
      return service&&{operations:service.operations,provider:service.binding,registration:service.registration,
        providerName:service.providerName,publisher:service.publisher,contractId:service.contractId,toolSources:service.toolSources,
        skillOperations:service.skillOperations}
    },
    skills:(id,v,op,options,provider)=>ctx.services.skills(id,v,op,options,provider),
    async call(id,v,op,data,timeout,token,provider,skills){
      const stop=new AbortController()
      requests.set(token,stop)
      try{return await ctx.services.call(id,v,op,data,{timeout,signal:stop.signal,skills},provider)}
      finally{requests.delete(token)}
    },
    cancel(token){requests.get(token)?.abort()},
    subscribe(id,v,topic,provider,cb){subs.set(cb,ctx.services.subscribe(id,v,topic,data=>invoke(cb,data),provider))},
    local(id,v,key,args){
      const api=ctx.services.get(id,v)
      if(!api||!Object.hasOwn(api,key))throw Error('服务不可用')
      return api[key](...args)
    },
    tasks(cb){subs.set(cb,ctx.tasks.subscribe(snapshot=>send({callback:cb,args:[snapshot],snapshot,presentation:presentation(snapshot)})))},
    control:(record,action)=>ctx.tasks.control(record,action),
    refresh:()=>ctx.tasks.refresh(),
    command(id,cb){ctx.commands.register(id,(...args)=>ask(cb,...args))},
    execute:(id,...args)=>ctx.commands.execute(id,...args),
    on(topic,cb){subs.set(cb,ctx.events.on(topic,data=>send({callback:cb,args:[data],available:available(),presentation:presentation(ctx.tasks?.snapshot?.())})))},
    emit:(topic,data)=>ctx.events.emit(topic,data),
    unsubscribe(cb){subs.get(cb)?.();subs.delete(cb)},
    preferences:data=>ctx.windows.taskPreferences(data),
    showMain:()=>ctx.windows.showMain(),
    set:(kind,key,v)=>store(kind).set(key,v),
    delete:(kind,key)=>store(kind).delete(key),
    projects:()=>ctx.process.projects(),run:project=>ctx.process.run(project),
    output:(...args)=>ctx.process.output(...args)
  }
  return new Promise((resolve,reject)=>{
    port.onmessage=async({data:m})=>{
      if(ctx.signal.aborted)return
      try{
        if(m.reply){pending.get(m.reply)?.(m.result,m.failure);pending.delete(m.reply);return}
        if(!ctx.available()){
          if(m.id)send({id:m.id,failure:'工作区已失效，仅可在本地恢复草稿。',code:'notDispatched'})
          return
        }
        if(m.ready){started=true;frame.inert=false;resolve();return}
        if(m.error)throw Error(String(m.error))
        if(m.views&&!layout){draw(m.views,m.focus,m.edit);return}
        if(!Object.hasOwn(methods,m.method)||!Array.isArray(m.args))throw Error('未知插件调用')
        const value=await methods[m.method](...m.args)
        if(ctx.available())send({id:m.id,value})
        else send({id:m.id,failure:'工作区失效，无法交付回执。',code:m.method==='call'?'writeUnknown':'cancelled'})
      }catch(e){
        const failure=String(e.detail||e.message)
        if(m.id)send({id:m.id,failure,code:e.code})
        else if(!started)reject(e)
        else ctx.notify(ctx.id+' · '+failure)
      }
    }
    ctx.onDispose(()=>{
      for(const finish of pending.values())finish(undefined,'插件已停用')
      pending.clear()
      port.postMessage({dispose:true})
      port.close()
      frame.remove()
      reject(Error('插件已停用'))
    })
    frame.onload=()=>{
      frame.onload=null
      if(ctx.signal.aborted)return
      frame.contentWindow.postMessage({navigation:!!ctx.navigation,name:ctx.id,manifest,scripts,style,platform,layout:markup,registered,catalog,initial,stores,presentation:presentation(initial),available:available(),sources:ctx.tasks?.sources?.()},'*',[port2])
    }
    frame.src=layout?'/sdk/workspace.html':'/sdk/isolated.html'
    if(layout)activate=ctx.workspace.mount(frame)
    else document.body.append(frame)
  })
}
