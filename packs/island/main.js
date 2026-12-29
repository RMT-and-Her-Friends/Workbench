export function activate(ctx){
  const {tasks:service,commands,windows,configuration,notify,views}=ctx
  const {h}=views
  const settings={enabled:true,fullscreen:true,results:true,position:'center',muted:[]}
  const saved=configuration.get('preferences')
  if(saved&&Array.isArray(saved.muted))Object.assign(settings,saved)
  const sync=()=>windows.taskPreferences({settings,canOpen:!!ctx.services.get('tasks.navigation',1)})
  ctx.events.on('services.changed',name=>{if(name==='tasks.navigation')sync()})
  sync()
  commands.register('island.settings',()=>{
    const dialog=h('dialog','island-settings')
    const close=h('button','primary','完成')
    close.onclick=()=>dialog.close()
    dialog.onclose=()=>unmount()
    function save(){
      try{configuration.set('preferences',settings)}
      catch{notify('无法保存灵动岛偏好，本次调整仅在当前窗口有效。')}
      sync()
    }
    function toggle(text,value,change){
      const input=h('input')
      input.type='checkbox'
      input.checked=value
      input.onchange=()=>{change(input.checked);save()}
      return h('label','',input,text)
    }
    const position=h('select')
    for(const [name,text] of Object.entries({center:'顶部居中',left:'左上角',right:'右上角',bottom:'右下角'}))
      position.add(new Option(text,name))
    position.value=settings.position
    position.onchange=()=>{settings.position=position.value;save()}
    const {active,recent}=service.snapshot()
    const sources=new Map(service.sources())
    for(const t of [...active,...recent])if(!sources.has(t.source))sources.set(t.source,t.kind)
    for(const source of settings.muted)if(!sources.has(source))sources.set(source,source)
    dialog.append(h('h2','','桌面灵动岛'),
      h('p','','显示任务名称和进度，空闲时自动隐藏。'),
      toggle('启用桌面灵动岛',settings.enabled,v=>settings.enabled=v),
      h('label','position','显示位置',position),
      toggle('全屏时隐藏',settings.fullscreen,v=>settings.fullscreen=v),
      toggle('短暂显示任务结果',settings.results,v=>settings.results=v),
      h('h3','','显示哪些任务'))
    for(const [source,label] of sources)
      dialog.append(toggle(label,!settings.muted.includes(source),v=>{
        settings.muted=settings.muted.filter(s=>s!==source)
        if(!v)settings.muted.push(source)
      }))
    dialog.append(close)
    const unmount=views.mount('dialog',dialog)
    dialog.showModal()
  })
}
