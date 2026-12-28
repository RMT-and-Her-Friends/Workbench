import {h,icon} from '../dom.js'
import {role,find,tool} from '../ai/controls.js'
import {request,runtimeEvents} from '../protocol.js'
import {side,openSide,selectPanel,sideContext,dismissOverlay} from './sidebars.js'
import {workbenchViews,renderView} from './widgets.js'
import {viewActions} from './view-actions.js'

const PAGE='workbench.page',SIDE='workbench.sidebar',PANEL='workbench.panel'
const kinds=new Map([[PAGE,['页面','screen']],[SIDE,['侧栏','sidebar']],[PANEL,['面板','layers']]])
const keyOf=(plugin,id)=>JSON.stringify([plugin,id])

export function initExtensions({suspendMacros,resize}){
  const page=find('#extension-page'),panel=find('#extension-panel'),sidebar=find('#side-extension')
  const picker=find('#extension-picker'),search=role('extension-search'),list=role('extension-list')
  const tab=role('extensions-tab'),select=role('extension-select')
  const hosts=new Map([[PAGE,page],[SIDE,sidebar.querySelector('section')],[PANEL,panel]])
  const mounted=new Map()
  let views=new Map(),resume

  function browse(){
    const term=search.value.trim().toLowerCase()
    const rows=[]
    for(const view of views.values()){
      const [kind,glyph]=kinds.get(view.target)
      const {title,displayName,plugin,id}=view
      if(term&&![kind,title,displayName,plugin].some(s=>s.toLowerCase().includes(term)))continue
      const entry=h('button','ext-link',icon(glyph),
        h('span','',h('bdi','',title),h('small','',displayName+' · '+plugin)),h('small','',kind))
      entry.dataset.role='extension-open'
      entry.dataset.plugin=plugin
      entry.dataset.view=id
      entry.title=title+' · '+plugin
      entry.onclick=()=>{
        if(!entry.isConnected)return
        picker.close()
        open(view.key)
      }
      rows.push(entry)
    }
    list.replaceChildren(...(rows.length?rows:[h('p','','没有匹配的视图')]))
  }
  function showPicker(){
    if(!views.size||picker.open)return
    search.value=''
    browse()
    picker.showModal()
    search.focus()
  }
  role('extensions').onclick=role('extensions-compact').onclick=showPicker
  search.oninput=browse
  search.onkeydown=e=>{
    if(!e.isComposing&&e.key==='Enter')list.querySelector('button')?.click()
  }

  function unmount(target){
    const item=mounted.get(target)
    if(!item)return
    mounted.delete(target)
    item.abort()
    hosts.get(target).replaceChildren()
  }
  function close(target,restore=true){
    if(!mounted.has(target))return
    unmount(target)
    if(target===PANEL)panel.close()
    else if(target===SIDE){
      if(!sidebar.hidden)selectPanel('side-plugins')
    }else{
      page.hidden=true
      document.body.classList.remove('extension-mode')
      const back=resume
      resume=null
      if(!restore)return
      if(back)back()
      else{
        sideContext('chat')
        find('.chat-item.active')?.setAttribute('aria-current','true')
        resize()
      }
    }
  }
  function mount(view){
    const {target,plugin}=view
    const host=hosts.get(target)
    const stop=h('button','ext-stop','停止')
    stop.hidden=true
    stop.dataset.role='extension-stop'
    const actions=viewActions(view,stop,request)
    const current=()=>mounted.get(target)?.view===view
    const widgets=renderView(view,{
      open:id=>{if(current())open(keyOf(plugin,id))},
      execute:params=>current()?actions.execute(params):Promise.reject(new Error('视图已过期。'))
    })
    const title=h('h2','',h('bdi','',view.title))
    title.tabIndex=-1
    const exit=tool('close','关闭'+kinds.get(target)[0],()=>close(target))
    exit.dataset.role='extension-close'
    const heading=h('div','ext-heading',h('div','',title,
      h('small','',h('bdi','',view.displayName),' · ',h('bdi','',plugin))),stop,exit)
    const content=h('div','ext-content',widgets)
    unmount(target)
    mounted.set(target,{view,abort:actions.abort})
    host.replaceChildren(heading,content)
  }
  function open(key){
    const view=views.get(key)
    if(!view)return
    const {target}=view
    if(target!==PANEL&&panel.open)close(PANEL)
    if(target===PAGE)runtimeEvents.dispatchEvent(new Event('open-plugin-page'))
    if(target===PAGE&&page.hidden){
      resume=suspendMacros()
      document.body.classList.add('extension-mode')
      find('.chat-item[aria-current]')?.removeAttribute('aria-current')
      sideContext('extension')
      page.hidden=false
    }
    if(mounted.get(target)?.view.key!==key)mount(view)
    if(target===SIDE){
      select.value=key
      if(sidebar.hidden)selectPanel(sidebar.id)
      openSide()
    }else{
      dismissOverlay()
      if(target===PANEL&&!panel.open)panel.showModal()
    }
    hosts.get(target).querySelector('h2').focus({preventScroll:true})
  }
  panel.onclose=()=>{if(!panel.open)unmount(PANEL)}
  select.onchange=()=>open(select.value)
  function sideChanged(){
    if(side.hidden||sidebar.hidden)mounted.get(SIDE)?.abort()
    else if(!mounted.has(SIDE)&&select.value)mount(views.get(select.value))
  }
  side.addEventListener('panelchange',sideChanged)
  side.addEventListener('layoutchange',sideChanged)

  function refresh({detail:{plugins,tools,servers}}){
    const online=new Set(servers.filter(s=>s.external&&s.online).map(s=>s.id))
    const external=tools.filter(t=>t.group==='external').map(t=>({...t,online:online.has(t.server)}))
    const all=workbenchViews(plugins,external)
    views=new Map(all.map(v=>[v.key,v]))
    for(const name of ['extensions','extensions-compact'])role(name).hidden=!views.size
    if(picker.open){
      if(views.size)browse()
      else picker.close()
    }
    const options=all.filter(v=>v.target===SIDE)
    tab.hidden=!options.length
    tab.toggleAttribute('data-unavailable',tab.hidden)
    select.replaceChildren(...options.map(v=>new Option(v.title+' · '+v.plugin,v.key)))
    select.hidden=options.length<2

    // Keep live forms on unrelated catalog updates. Retire an old plugin
    // revision altogether, even if its replacement reuses exactly the same IDs.
    for(const [target,{view}] of [...mounted]){
      const next=views.get(view.key)
      if(!next||next.target!==target||view.stamp!==next.stamp){
        close(target)
        continue
      }
      if(target===SIDE)select.value=view.key
      // The stamp already covers all declared content. Only live tool
      // availability, definitions and permission settings can change here.
      if(view.blocks.some((b,i)=>{
        const spec=next.blocks[i]?.spec
        return b.spec?.definition!==spec?.definition||b.spec?.policy!==spec?.policy||
          b.spec?.approval!==spec?.approval
      }))mount(next)
    }
    if(tab.hidden&&!sidebar.hidden)selectPanel('side-plugins')
  }
  runtimeEvents.addEventListener('catalog',refresh)
  runtimeEvents.addEventListener('workspace',()=>close(PAGE,false))
  function stop(){
    for(const {abort} of mounted.values())abort()
  }
  window.addEventListener('pagehide',stop)
  function key(event){
    if(find('dialog[open]'))return false
    const inSide=sidebar.contains(event.target)
    if(event.key==='Escape'&&(inSide||!page.hidden)){
      if(!dismissOverlay()){
        if(inSide)close(SIDE)
        else close(PAGE)
      }
      event.preventDefault()
      return true
    }
    return inSide
  }
  return {key,stop}
}
