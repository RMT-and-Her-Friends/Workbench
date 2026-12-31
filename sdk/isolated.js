// Opaque-origin frame. There is no host transport or access to the shell DOM.
// Only the private port created for this activation carries SDK calls.
addEventListener('message',async function init(event){
  if(event.source!==parent||!event.ports[0])return
  removeEventListener('message',init)
  const port=event.ports[0],post=message=>port.postMessage(message)
  const {name,manifest,scripts,style,platform,initial,stores,available,layout:markup}=event.data
  const layout=manifest.layout===true
  const assets=JSON.parse(document.getElementById('assets').textContent)
  let catalog=event.data.catalog,commands=event.data.registered,workspace
  const registrations=[]
  let activating=true
  function register(promise){
    if(activating)registrations.push(promise)
    promise.catch(fail)
    return promise
  }
  const abort=new AbortController(),cleanups=[],requests=new Map(),callbacks=new Map()
  let serial=0,edit=0,scheduled=false,snapshot=initial,focus,presentation=event.data.presentation
  const own=fn=>(cleanups.push(fn),fn)
  const callback=fn=>{const id=++serial;callbacks.set(id,fn);return id}
  function call(method,...args){
    const id=++serial
    return new Promise((resolve,reject)=>{
      requests.set(id,{resolve,reject})
      post({id,method,args})
    })
  }
  function listen(method,args,fn){
    const id=callback(fn)
    register(call(method,...args,id))
    return ()=>{callbacks.delete(id);call('unsubscribe',id).catch(fail)}
  }
  function fail(e){post({error:e?.detail||e?.message||String(e)})}
  const ids=new WeakMap(),nodes=new Map(),mounts=new Map()
  function serialize(node){
    if(node.nodeType===Node.TEXT_NODE)return node.data
    if(!ids.has(node))ids.set(node,++serial)
    const id=ids.get(node)
    nodes.set(id,node)
    const {localName:tag,className,title,disabled,hidden,placeholder,type,open,value,checked}=node
    return {id,tag,className,title,disabled,hidden,placeholder,type,open,value,checked,
      dataset:{...node.dataset},attrs:[...node.attributes].map(a=>[a.name,a.value]),children:[...node.childNodes].filter(n=>n.nodeType===1||n.nodeType===3).map(serialize)}
  }
  function flush(){
    scheduled=false
    nodes.clear()
    const views=[...mounts].map(([node,slot])=>[slot,serialize(node)])
    post({views,focus:ids.get(focus),edit})
    focus=null
  }
  function render(){if(!layout&&!scheduled){scheduled=true;queueMicrotask(flush)}}
  // Hidden frames do not reliably get animation-frame events. Supply close
  // from the open attribute transition and suppress the deferred native copy.
  if(!layout)document.addEventListener('close',e=>{
    if(e.isTrusted&&e.target.localName==='dialog')e.stopImmediatePropagation()
  },true)
  if(!layout)new MutationObserver(records=>{
    for(const mutation of records){
      const el=mutation.target
      if(mutation.attributeName==='open'&&mutation.oldValue!==null&&el.localName==='dialog'&&!el.open)
        el.dispatchEvent(new Event('close'))
    }
    render()
  }).observe(document.body,{attributes:true,attributeOldValue:true,childList:true,subtree:true,characterData:true})
  const views={
    h(tag,cls,...children){
      const el=document.createElement(tag)
      if(cls)el.className=cls
      el.append(...children.filter(c=>c!=null&&c!==false))
      return el
    },
    icon(name){const el=document.createElement('span');el.dataset.glyph=name;return el},
    reveal(node,options){
      if(layout)return workspace.focus.reveal(node,options)
      focus=node
      render()
    },
    copyTaskId:id=>call('copyTaskId',id),
    mount(slot,node){
      if(!manifest.views?.includes(slot))throw Error('未声明视图')
      if(layout){
        const anchor=document.querySelector('template[data-slot="'+CSS.escape(slot)+'"]')
        if(anchor)anchor.before(node)
        else if(!manifest.workspace?.theme||slot==='dialog'&&node.localName==='dialog')document.body.append(node)
        else throw Error('未知布局插槽 '+slot)
        return ()=>node.remove()
      }
      mounts.set(node,slot)
      document.body.append(node)
      return ()=>{mounts.delete(node);node.remove();render()}
    }
  }
  let recovery
  function recover(suspended){
    recovery?.remove()
    if(!suspended){
      // The host only resumes this frame for the exact original stamp.
      // Retry local mutations it explicitly refused before dispatch. Never
      // replay service calls or writes whose outcome was uncertain.
      for(const retry of [...deferred.values()])retry()
      return
    }
    if(!layout)return
    workspace?.focus.cancel()
    // Keep the draft inside its original opaque frame. Do not forward it to a
    // replacement package, the catalog, persistent storage or diagnostics.
    recovery=document.createElement('section')
    recovery.style.cssText='position:fixed;inset:0;z-index:2147483647;padding:24px;background:Canvas;color:CanvasText;overflow:auto'
    const note=document.createElement('p')
    note.textContent='工作区已失效，已暂停外部调用。请恢复原插件后刷新，或先复制需要保留的内容。'
    recovery.append(note)
    let draft
    try{draft=JSON.stringify(ctx.workspace?.hooks?.recovery?.(),null,2)}catch{}
    if(draft&&draft!=='null'){
      const text=document.createElement('textarea')
      text.readOnly=true
      text.setAttribute('aria-label','本地草稿备份')
      text.style.cssText='width:100%;height:65vh'
      text.value=draft
      recovery.append(text)
    }else{
      recovery.style.inset='auto 0 0'
    }
    document.body.append(recovery)
  }
  port.onmessage=async({data:m})=>{
    try{
      if(typeof m.suspended==='boolean'){recover(m.suspended);return}
      if(m.commands){commands=m.commands;return}
      if(m.catalog){catalog=m.catalog;workspace?.receiveCatalog(catalog);return}
      if(m.dispose){
        abort.abort()
        for(const fn of cleanups.reverse())await fn()
        return
      }
      if(m.event){
        edit=m.edit??0
        for(const [id,value,checked] of m.inputs){
          const el=nodes.get(id)
          if(el){el.value=value;el.checked=checked}
        }
        const target=nodes.get(m.target)
        if(m.event==='click')target?.click()
        else if(m.event==='close')target?.close()
        else target?.dispatchEvent(new Event(m.event,{bubbles:true}))
      }else if(m.callback){
        if(m.snapshot)snapshot=m.snapshot
        if(m.presentation)presentation=m.presentation
        if(m.available){for(const key of Object.keys(available))delete available[key];Object.assign(available,m.available)}
        const result=await callbacks.get(m.callback)?.(...m.args)
        if(m.reply)post({reply:m.reply,result})
      }else{
        const pending=requests.get(m.id)
        requests.delete(m.id)
        if(m.failure)pending?.reject(Object.assign(Error(m.failure),{detail:m.failure,code:m.code}))
        else pending?.resolve(m.value)
        return
      }
      render()
    }catch(e){if(m.reply)post({reply:m.reply,failure:String(e.message)});else fail(e)}
  }
  // Local reads stay synchronous. A lifecycle callback must not acknowledge
  // shutdown until every local storage mutation has actually reached the host.
  const writes=new Map(),deferred=new Map()
  function persist(kind,key,operation){
    const id=JSON.stringify([kind,key])
    deferred.delete(id)
    const receipt=operation().then(()=>{if(writes.get(id)===receipt)writes.delete(id)},error=>{
      if(writes.get(id)===receipt&&error.code==='notDispatched')
        deferred.set(id,()=>persist(kind,key,operation))
      throw error
    })
    writes.set(id,receipt)
    receipt.catch(fail)
    return receipt
  }
  function store(kind){
    const data=new Map(stores[kind])
    return {keys:()=>[...data.keys()],get:key=>structuredClone(data.get(key)??null),
      set(key,value){
        const saved=structuredClone(value)
        data.set(key,saved)
        return persist(kind,key,()=>call('set',kind,key,saved))
      },
      delete(key){data.delete(key);return persist(kind,key,()=>call('delete',kind,key))}}
  }
  const action=key=>{
    // Commit dialog dismissal before transferring focus to another plugin.
    if(!layout)flush()
    return call('action',key)
  }
  const runnable=items=>(items??[]).map(({action:key,...meta})=>({...meta,run:()=>action(key)}))
  const services={
    provide(id,v,api){return register(call('provide',id,v,Object.entries(api).map(([key,fn])=>[key,callback(fn)])))},
    async discover(id,v){
      const info=await call('discover',id,v)
      if(!info)return undefined
      const operations=Object.freeze(info.operations)
      const skillOperations=Object.freeze(info.skillOperations??[])
      return Object.freeze({version:v,registration:info.registration,contractId:info.contractId,
        skillOperations,skills:(op,options)=>call('skills',id,v,op,options,{...info.provider,skillOperations}),
        providerName:info.providerName,provider:info.provider.stamp,publisher:info.publisher,toolSources:Object.freeze({...info.toolSources}),operations,supports:op=>operations.includes(op),
        call:(op,data,opts)=>services.call(id,v,op,data,opts,info.provider),
        on:(topic,fn)=>services.subscribe(id,v,topic,fn,info.provider)})
    },
    async call(id,v,op,data,{timeout,signal,skills}={},provider){
      signal?.throwIfAborted()
      const token=++serial
      const cancel=()=>call('cancel',token).catch(fail)
      signal?.addEventListener('abort',cancel,{once:true})
      try{return await call('call',id,v,op,data,timeout,token,provider,skills)}
      finally{signal?.removeEventListener('abort',cancel)}
    },
    subscribe:(id,v,topic,fn,provider)=>listen('subscribe',[id,v,topic,provider],fn),
    get(id,v){
      if(manifest.uses?.[id]!==v)throw Error('服务依赖未声明 '+id)
      const api=available[id]
      if(api?.version!==v)return undefined
      return Object.freeze(Object.fromEntries(api.methods.map(key=>[key,(...args)=>call('local',id,v,key,args)])))
    }
  }
  const ctx={id:name,signal:abort.signal,views,services,onDispose:own,subscriptions:{add:own},
    platform:Object.freeze({os:platform?.os,arch:platform?.arch,desktop:Object.freeze([...(platform?.desktop??[])])}),
    notify:message=>call('notify',String(message)),
    storage:store('storage'),configuration:store('configuration'),
    commands:{
      has:id=>commands.includes(id),
      menu:slot=>runnable(presentation.menus[slot]),
      register:(id,fn)=>register(call('command',id,callback(fn))),
      execute:(id,...args)=>call('execute',id,...args)
    },
    events:{on:(topic,fn)=>listen('on',[topic],fn),emit:(topic,value)=>call('emit',topic,value)},
    navigation:event.data.navigation?{
      open:target=>call('navigate','open',target),reveal:target=>call('navigate','reveal',target)
    }:undefined,
    shortcuts:{bind:(chord,fn)=>listen('shortcut',[chord],fn)},
    windows:{
      create(fn){
        call('createWindow',callback(fn)).catch(fail)
        return {render:data=>call('renderWindow',data)}
      },
      taskPreferences:data=>call('preferences',data),showMain:()=>call('showMain')},
    process:{projects:()=>call('projects'),run:name=>call('run',name),output:(...args)=>call('output',...args)}
  }
  if(initial)ctx.tasks={
    snapshot:()=>structuredClone(snapshot),sources:()=>event.data.sources,
    subscribe:fn=>listen('tasks',[],fn),control:(record,action)=>call('control',record,action),
    refresh:()=>call('refresh'),
    version:t=>presentation.rows?.[t.id]?.version,
    attributes:t=>presentation.rows?.[t.id]?.attrs??{},
    actions:t=>runnable(presentation.rows?.[t.id]?.actions),
    toolbar:()=>runnable(presentation.toolbar),
    acknowledge:t=>call('acknowledge',t),
    prompt(t){const el=views.h('div');el.dataset.prompt=t.id;return [el]}
  }
  if(manifest.permissions.includes('tasks.service')||manifest.permissions.includes('tasks.provide')&&manifest.permissions.includes('tasks.read')){
    ctx.tasks??={}
    ctx.tasks.present=(source,adapter)=>{
      const actions=new Map(),prompts=new Map()
      let previous
      const describe=(buttons,key,map)=>buttons.map(({run,...meta},i)=>{
        const action=JSON.stringify([key,i,meta.role])
        map.set(action,run)
        return {...meta,action}
      })
      const cb=callback(key=>(actions.get(key)??prompts.get(key))?.())
      const interrupted=adapter.interrupted&&callback((id,taskId)=>{
        if(ids.has(promptKey(id,taskId)))clear(id,taskId)
        else clear(id)
        adapter.interrupted(id,taskId)
      })
      register(call('present',source,adapter.label,cb,interrupted))
      ctx.tasks.subscribe(s=>{
        const actual=s.taskSource??source
        const active=s.active.filter(t=>t.source===actual)
        const pinned=new Set(s.failures.map(t=>t.id))
        const records=[...active,...s.failures,...s.recent.filter(t=>!pinned.has(t.id))]
        actions.clear()
        const rows=records.filter(t=>t.source===actual).map(t=>{
          const flags={finished:!active.includes(t),pinned:pinned.has(t.id)}
          return {id:t.id,revision:t.revision,attributes:adapter.attributes?.(t),
            actions:describe(adapter.actions?.(t,flags)??[],[t.id,t.revision],actions)}
        })
        const toolbar=describe(adapter.toolbar?.(active)??[],'toolbar',actions)
        const state=JSON.stringify([rows,toolbar])
        if(previous===state)return
        previous=state
        call('decorate',rows,toolbar).catch(fail)
      })
      const ids=new Map()
      const promptKey=(id,taskId)=>JSON.stringify([id,taskId])
      function clear(id,taskId){
        const name=promptKey(id,taskId)
        for(const key of ids.get(name)??[])prompts.delete(key)
        ids.delete(name)
      }
      return {
        prompt(job){
          clear(job.id,job.taskId)
          const local=new Map()
          const nodes=(adapter.prompt?.(job)??[]).map(node=>{
            const items=[...node.querySelectorAll('button')]
            return items.length?{buttons:describe(items.map(b=>({role:b.dataset.role,label:b.textContent,disabled:b.disabled||node.inert,run:()=>b.click()})),[job.id,++serial],local)}:{text:node.textContent}
          })
          ids.set(promptKey(job.id,job.taskId),[...local.keys()])
          for(const [key,fn] of local)prompts.set(key,fn)
          call('mark',job.id,nodes.length?nodes:null,job.taskId).catch(fail)
        },
        lookup:(id,taskId)=>call('lookup',id,taskId),
        forget(id,taskId){clear(id,taskId);call('mark',id,null,taskId).catch(fail)},
        rename:(id,name)=>call('editRecord','rename',id,name),
        remove:id=>call('editRecord','remove',id)
      }
    }
  }
  if(manifest.permissions.includes('tasks.provide')){
    ctx.tasks??={}
    ctx.tasks.register=(source,adapter)=>{
      const jobs=new Map()
      const control=callback((id,action,execution)=>{
        const current=jobs.get(id)
        return !!current&&current.execution===execution&&adapter.control(current.job,action)
      })
      register(call('register',source,adapter.label,control))
      return {
        update(job){
          const current=jobs.get(job.id)
          if(current&&current.job!==job)return
          const entry=current??{job,execution:++serial}
          jobs.set(job.id,entry)
          call('report','update',job.id,adapter.describe(job),null,entry.execution).catch(fail)
        },
        finish(job,outcome){
          const current=jobs.get(job.id)
          if(current?.job!==job)return
          jobs.delete(job.id)
          call('report','finish',job.id,adapter.describe(job),outcome,current.execution).catch(fail)
        },
        activity:info=>call('report','activity',null,info),
        rename:(id,name)=>call('report','rename',id,name),
        remove:id=>call('report','remove',id)
      }
    }
  }
  function mountLayout(theme){
    // Plain workspaces can supply arbitrary markup, including inline slots.
    // A theme instead provides its own anchors for the declared view fragments.
    if(theme&&(typeof theme.html!=='string'||theme.css!==undefined&&typeof theme.css!=='string'))
      throw Error('工作区主题需要导出 html 和可选的 css 字符串')
    document.body.innerHTML=theme?theme.html:markup
    let fragments=document.body
    if(theme){
      const template=views.h('template')
      template.innerHTML=markup
      fragments=template.content
      if(theme.css)document.head.append(views.h('style','',theme.css))
    }
    for(const part of fragments.querySelectorAll('template[data-view]')){
      const slot=part.dataset.view
      if(!manifest.views?.includes(slot))throw Error('未声明布局插槽 '+slot)
      const anchor=document.querySelector('template[data-slot="'+CSS.escape(slot)+'"]')
      if(theme&&!anchor)throw Error('未知布局插槽 '+slot)
      for(const el of part.content.children)el.dataset.contribution=name
      if(anchor)anchor.before(part.content)
      else{
        part.dataset.slot=slot
        part.before(part.content)
      }
    }
  }
  try{
    const imports={}
    const base='https://modules.invalid/'
    const load=file=>{
      if(!Object.hasOwn(scripts,file))throw Error('未声明插件模块 '+file)
      return import(base+'packs/plugin/'+file)
    }
    const files={...assets?.scripts,...Object.fromEntries(Object.entries(scripts).map(([file,source])=>['packs/plugin/'+file,source]))}
    for(const [file,source] of Object.entries(files)){
      const code=source.replace(/((?:from|import)\s*["'])(\.\.?\/[-.\w/]+\.js)(["'])/g,(_,prefix,ref,end)=>{
        const path=new URL(ref,base+file).pathname.slice(1)
        if(!Object.hasOwn(files,path))throw Error(file+' 缺少模块 '+path)
        return prefix+base+path+end
      })
      imports[base+file]=URL.createObjectURL(new Blob([code],{type:'text/javascript'}))
    }
    const map=document.createElement('script')
    map.type='importmap'
    map.textContent=JSON.stringify({imports})
    document.head.append(map)
    if(layout){
      const entry=await import(base+'sdk/entry.js')
      workspace=entry.start(ctx,manifest,call,register,callback,()=>Promise.all(writes.values()))
      const {theme,setup}=manifest.workspace??{}
      mountLayout(theme?await load(theme):null)
      if(style)document.head.append(views.h('style','',style))
      if(setup){
        const mod=await load(setup)
        if(typeof mod.setup!=='function')throw Error('工作区初始化模块需要导出 setup 函数')
        await mod.setup(ctx,manifest.workspace)
      }
      if(catalog)workspace.receiveCatalog(catalog)
    }else if(style)document.head.append(views.h('style','',style))
    const plugin=await load('main.js')
    const off=await plugin.activate(ctx)
    if(typeof off==='function')own(off)
    await Promise.all(registrations)
    activating=false
    if(!layout)flush()
    post({ready:true})
    workspace?.activate()
  }catch(e){fail(e)}
})
