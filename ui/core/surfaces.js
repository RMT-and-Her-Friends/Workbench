import {newId} from '../model/groups.js'
import {config,platform} from '../resources.js'
import {request,Failure,runtimeEvents} from '../protocol.js'
import {button,h,selectBox} from '../dom.js'

function renderControls(app,item,view,root,signal) {
  const {prefs,commands,events,notices} = app
  root.classList.add('declared-surface')
  const text = key => item.manifest.texts[key]?.[prefs.values.lang] || key
  const render = () => {
    root.replaceChildren()
    for (const part of view.content) {
      const caption = text(part.titleKey)
      switch (part.kind) {
        case 'button':
          root.append(button(null,caption,()=>commands.execute(part.command),'',true))
          break
        case 'list':
          root.append(h('strong','',caption),h('ul','',...part.items.map(k=>h('li','',text(k)))))
          break
        case 'field': {
          const key = part.setting
          const def = prefs.contributed.get(key)
          if (!def) break
          const set = notices.guard(v=>prefs.set(key,v))
          const input = def.kind==='enum'
            ? selectBox(def.values.map(k=>[k,def.labels[k][prefs.values.lang]]),prefs.get(key),set)
            : h('input')
          if (def.kind==='integer') {
            Object.assign(input,{type:'number',min:def.min,max:def.max,value:prefs.get(key)})
            input.onchange = ()=>set(input.valueAsNumber)
          } else if (def.kind==='boolean') {
            input.type = 'checkbox'
            input.checked = prefs.get(key)
            input.onchange = ()=>set(input.checked)
          }
          root.append(h('label','line',h('span','',caption),input))
          break
        }
        default: root.append(h('p',part.kind==='empty'?'muted':'',caption))
      }
    }
  }
  const off = events.on('preference',id=>{
    if (id==='lang' || view.content.some(c=>c.setting===id)) render()
  })
  signal.addEventListener('abort',off,{once:true})
  render()
}

function validateData(value,limit) {
  const bytes = new TextEncoder().encode(JSON.stringify(value))
  if (bytes.length>limit*1024) throw new Failure('stateTooLarge')
  return JSON.parse(new TextDecoder().decode(bytes))
}

export async function mountSurface(app,item,view,root,{signal,state,failed}) {
  const {notices,prefs,events,packages} = app
  const id = item.manifest.id
  const mount=newId('mount')
  const freeze=()=>{root.inert=packages.frozen.has(id)}
  freeze()
  signal.addEventListener('abort',events.on('freeze',freeze),{once:true})
  let surface,port,assets,resize,off,timer,model,latest,updated=false,ready=false
  const invoke = (method,data)=>packages.invoke(item,method,{surface,mount,view:view.id,data})
  const send = (event,data)=>port?.postMessage({event,data})
  const save = async(data,revision)=>{
    if (view.backend) await packages.invoke(item,'surface.save',{surface,view:view.id,data,snapshotRevision:revision})
  }
  const cleanup = () => {
    if (timer) clearTimeout(timer)
    send('close')
    port?.close()
    resize?.disconnect()
    off?.()
    if (packages.saves.get(state)===save) packages.saves.delete(state)
    if (surface) request('surface.close',{surface}).catch(notices.report)
    if (assets) request('surface.release',{token:assets.token}).catch(notices.report)
    surface = assets = port = undefined
  }
  signal.addEventListener('abort',cleanup,{once:true})
  if (view.backend) {
    runtimeEvents.addEventListener('surface.update',({detail})=>{
      if (detail.mount!==mount || (surface && detail.surface!==surface)) return
      if (ready) send('update',detail.data)
      else {updated=true;latest=detail.data}
    },{signal})
    const response = await invoke('surface.open',state.data)
    surface = response.surface
    if (signal.aborted) {cleanup();return}
    model = response.data

  }
  packages.saves.set(state,save)
  if (!view.ui) {renderControls(app,item,view,root,signal);return}
  assets = await invoke('surface.assets')
  if (signal.aborted) {cleanup();return}
  const frame = h('iframe','extension-frame')
  frame.title = view.title[prefs.values.lang]
  frame.setAttribute('sandbox','allow-scripts')
  frame.referrerPolicy = 'no-referrer'
  const environment = () => ({
    theme:app.frame.root.dataset.theme,
    variables:Object.fromEntries(config.runtime.themeTokens.map(key=>[key,getComputedStyle(app.frame.root).getPropertyValue(key).trim()])),
    palette:app.commands.key('palette'),primary:config.platforms[platform] || 'Ctrl',density:prefs.values.density,lang:prefs.values.lang,
    texts:Object.fromEntries(Object.entries(item.manifest.texts).map(([k,v])=>[k,v[prefs.values.lang]])),
    visible:!document.hidden,width:root.clientWidth,height:root.clientHeight
  })
  const update = ()=>send('environment',environment())
  const listeners=['environment','bindings','preference'].map(name=>events.on(name,update))
  off=()=>listeners.forEach(remove=>remove())
  frame.addEventListener('focus',()=>send('focus',true),{signal})
  frame.addEventListener('blur',()=>send('focus',false),{signal})
  document.addEventListener('visibilitychange',update,{signal})
  resize = new ResizeObserver(update)
  resize.observe(root)
  let inflight=0
  frame.onload = () => {
    if (signal.aborted) return
    port?.close()
    ready=false
    const channel = new MessageChannel()
    const current = port = channel.port1
    current.onmessage = async({data:msg})=>{
      if (signal.aborted || port!==current || !Number.isSafeInteger(msg?.id)) return
      const reply = result => current.postMessage({id:msg.id,...result})
      if (inflight>=config.runtime.queue) return reply({error:'stateBusy'})
      inflight++
      try {
        let value
        switch(msg.method) {
          case 'ready':
            clearTimeout(timer)
            ready=true
            value={updated,latest,environment:environment()}
            updated=false
            latest=undefined
            break
          case 'shortcut':
            if (document.activeElement!==frame || app.dialogs.open || root.inert) throw new Failure('permissionDenied')
            if (msg.data==='palette') app.commands.execute('palette')
            else if (msg.data==='escape') {
              if (app.layout.zen) app.layout.focusMode(false)
              root.parentElement.focus()
            } else throw new Failure('permissionDenied')
            break
          case 'state':
            app.snapshots.write(state,validateData(msg.data,config.runtime.snapshotKiB),msg.dirty===true)
            break
          case 'event':
            if (!view.backend) throw new Failure('permissionDenied')
            value = await invoke('surface.event',validateData(msg.data,config.runtime.messageKiB))
            break
          case 'command':
            if (!item.manifest.commands?.some(d=>d.id===msg.command)) throw new Failure('permissionDenied')
            value = await packages.invoke(item,'command.execute',{command:msg.command,args:validateData(msg.data,config.runtime.messageKiB)})
            break
          default: throw new Failure('permissionDenied')
        }
        reply({value})
      } catch(error) {reply({error:error.code || 'invalid'})}
      finally {inflight--}
    }
    frame.contentWindow.postMessage({event:'workbench.connect',view:view.id,environment:environment(),
      timeout:config.runtime.timeout*3,queue:config.runtime.queue,state:state.data,dirty:!!state.dirty,model},'*',[channel.port2])
  }
  if (!app.capabilities.surfaceBase) throw new Failure('packagePlatform')
  frame.src = app.capabilities.surfaceBase+assets.token+'/'+assets.path
  timer = setTimeout(()=>failed(new Failure('renderFailed',view.id)),config.timing.startup)
  root.append(frame)
}
