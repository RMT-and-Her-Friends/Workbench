// Load as a classic script before the extension UI starts.
globalThis.workbench = new Promise((resolve,reject)=>{
  const connect = event=>{
    if (event.source!==parent || event.data?.event!=='workbench.connect' || !event.ports[0]) return
    removeEventListener('message',connect)
    const port=event.ports[0], pending=new Map(), events=new EventTarget()
    let id=0, closed=false, environment=event.data.environment
    const apply=env=>{
      environment=env
      const root=document.documentElement
      root.dataset.theme=env.theme
      root.dataset.density=env.density
      root.lang=env.lang
      root.style.colorScheme=env.theme
      for (const [key,value] of Object.entries(env.variables)) root.style.setProperty(key,value)
    }
    const close=()=>{
      if (closed) return
      closed=true
      removeEventListener('keydown',shortcut)
      for (const task of pending.values()) {
        clearTimeout(task.timer)
        task.reject(new Error('disconnected'))
      }
      pending.clear()
      events.dispatchEvent(new Event('close'))
      port.close()
    }
    port.onmessage = ({data})=>{
      if (data.event==='close') return close()
      if (data.event==='environment') apply(data.data)
      if (data.event) return events.dispatchEvent(new CustomEvent(data.event,{detail:data.data}))
      const task=pending.get(data.id)
      if (!task) return
      pending.delete(data.id)
      clearTimeout(task.timer)
      if (data.error) task.reject(new Error(data.error))
      else task.resolve(data.value)
    }
    const send=(method,data=null,extra={})=>new Promise((resolve,reject)=>{
      if (closed || pending.size>=event.data.queue) return reject(new Error(closed?'disconnected':'stateBusy'))
      const key=++id
      const timer=setTimeout(()=>{pending.delete(key);reject(new Error('hostTimeout'))},event.data.timeout)
      pending.set(key,{resolve,reject,timer})
      try {port.postMessage({method,id:key,data,...extra})}
      catch(error){clearTimeout(timer);pending.delete(key);reject(error)}
    })
    function shortcut(e) {
      if (e.defaultPrevented || e.repeat || e.isComposing || e.getModifierState('AltGraph') ||
          e.target?.isContentEditable || e.target?.closest?.('input,textarea,select')) return
      const meta=environment.primary==='Meta'
      const chord=[(meta?e.metaKey:e.ctrlKey)&&'Ctrl',(meta?e.ctrlKey:e.metaKey)&&'Meta',
        e.altKey&&'Alt',e.shiftKey&&'Shift',e.key.length===1?e.key.toUpperCase():e.key].filter(Boolean).join('+')
      const action=chord==='Escape'?'escape':chord===environment.palette?'palette':null
      if (action) {e.preventDefault();send('shortcut',action).catch(()=>{})}
    }
    port.onmessageerror=close
    addEventListener('pagehide',close,{once:true})
    addEventListener('keydown',shortcut)
    send('ready').then(initial=>{
      apply(initial.environment)
      resolve(Object.freeze({
        ...event.data,events,get environment(){return environment},
        model:initial.updated?initial.latest:event.data.model,
        snapshot:(data,dirty=false)=>send('state',data,{dirty}),
        dispatch:data=>send('event',data),
        command:(command,data)=>send('command',data,{command})
      }))
    }).catch(error=>{close();reject(error)})
  }
  addEventListener('message',connect)
})
