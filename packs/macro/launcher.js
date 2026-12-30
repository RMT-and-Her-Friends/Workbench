import {h,icon} from '../../sdk/core.js'
import {role,notify} from '../../sdk/workspace.js'
import {hasExecutable} from './action-links.js'
import {boundPreset,layouts,launcherConfig,launcherKey,launcherState,macroLabels,resolveLauncher,wheelPosition,wheelSize} from './launcher-model.js'

const key='sidebar.macroLauncher'
const states={running:'运行中',checking:'确认状态中',stopping:'停止中',pausing:'暂停中',paused:'已暂停',
  repair:'待纠错',approval:'待确认',success:'已完成',error:'运行失败',stopped:'已停止',unresolved:'效果待核对',ignored:'已忽略失败'}

function control(name,title,click,glyph){
  const el=h('button','',glyph?icon(glyph):title)
  el.type='button'
  el.dataset.role='launcher-'+name
  el.title=el.ariaLabel=title
  el.onclick=click
  return el
}
function selector(name,title){
  const el=h('select')
  el.dataset.role='launcher-'+name
  el.ariaLabel=title
  return el
}

export function launcherPanel({items,active,path,record,pause,stop,open,run}){
  let saved
  try{saved=JSON.parse(globalThis.workspaceStorage.getItem(key))}catch{}
  const config=launcherConfig(saved),{entries}=config
  let selected=entries[0],managing=false,previous,byId,options
  const trigger=role('macro-launcher')
  const modes=h('div','launch-modes')
  for(const [id,label] of Object.entries(layouts)){
    const mode=control(id,label,()=>{
      config.layout=id
      managing=false
      save()
    })
    mode.dataset.layout=id
    modes.append(mode)
  }
  const manage=control('manage','管理',()=>configure(!managing))
  const header=h('div','launch-head',h('strong','','快捷启动'),modes,manage,control('close','收起',close,'close'))
  const macro=selector('macro','选择宏'),preset=selector('preset','参数预设')
  const add=control('add','添加',()=>{
    const entry=selection()
    if(resolveLauncher(entry,index()).error||duplicate())return
    entries.push(entry)
    selected=entry
    save()
    macro.focus()
  })
  const form=h('div','launch-form',macro,preset,add,h('small','','完整预设可直接运行，缺少必填参数时会提示补全。'))
  const body=h('div','launch-body'),footer=h('div','launch-foot')
  const panel=h('section','',header,form,body,footer)
  panel.id='macro-launcher'
  panel.hidden=true
  panel.ariaLabel='宏快捷启动'
  trigger.setAttribute('aria-controls',panel.id)
  trigger.ariaExpanded='false'
  document.body.append(panel)

  const index=()=>new Map(items().map(item=>[item.id,item]))
  const location=item=>path(item,id=>byId.get(id)).join(' / ')
  function store(){
    try{globalThis.workspaceStorage.setItem(key,JSON.stringify(launcherConfig(config)))}
    catch{notify('无法保存快捷启动配置，本次打开期间仍可使用。')}
  }
  function save(){
    store()
    update()
  }
  function configure(value){
    managing=value
    options=null
    update()
    if(value&&!macro.disabled)macro.focus()
    else focusEntry()
  }
  function selection(){
    const entry={id:macro.value}
    if(preset.value){
      entry.preset=preset.selectedOptions[0].textContent
      entry.presetId=preset.value
    }
    return entry
  }
  function duplicate(){
    const key=launcherKey(selection())
    return entries.some(e=>launcherKey(e)===key)
  }
  function checkAdd(){
    const exists=!macro.disabled&&duplicate()
    add.disabled=macro.disabled||exists
    add.textContent=exists?'已添加':'添加'
  }
  function presets(){
    const item=byId.get(macro.value)
    preset.replaceChildren(new Option(item?.action?.inputs?.length?'每次填写参数':'无需参数',''))
    for(const p of item?.action?.presets??[]){
      if(p.id)preset.add(new Option(p.name,p.id))
    }
    preset.disabled=preset.length===1
    checkAdd()
  }
  macro.onchange=presets
  preset.onchange=checkAdd
  function refreshOptions(){
    const list=[...byId.values()].filter(m=>m.kind==='macro')
    const labels=macroLabels(list,location)
    const signature=JSON.stringify(list.map(m=>[m.id,labels.get(m.id),m.action?.inputs?.length,m.action?.presets?.map(p=>[p.id,p.name])]))
    if(signature!==options){
      const current=options?macro.value:active()?.id,choice=options?preset.value:''
      options=signature
      macro.replaceChildren()
      for(const [id,label] of labels)macro.add(new Option(label,id))
      macro.disabled=!list.length
      if(!list.length)macro.add(new Option('请先在宏库中新建宏',''))
      if(byId.get(current)?.kind==='macro')macro.value=current
      presets()
      if(macro.value===current&&choice&&[...preset.options].some(o=>o.value===choice))preset.value=choice
    }
    checkAdd()
  }
  function editRow(entry,i){
    const {item,error,preset}=resolveLauncher(entry,byId)
    const label=[item?location(item):entry.id,preset,error].filter(Boolean).join(' · ')
    const name=h('span','',label)
    name.title=label
    function move(delta){
      entries.splice(i,1)
      entries.splice(i+delta,0,entry)
      save()
      body.children[i+delta].querySelector('button:enabled').focus()
    }
    const up=control('up','上移',()=>move(-1),'up'),down=control('down','下移',()=>move(1),'down')
    up.disabled=i===0
    down.disabled=i===entries.length-1
    const remove=control('remove','从面板移除',()=>{
      entries.splice(i,1)
      if(selected===entry)selected=entries[i]||entries.at(-1)
      save()
      ;(body.children[i]?.lastChild||body.lastChild?.lastChild||manage).focus()
    },'trash')
    const row=h('div','launch-edit',name,up,down,remove)
    row.dataset.entry=entry.id
    if(entry.presetId)row.dataset.presetId=entry.presetId
    return row
  }

  function reveal(item){
    close()
    open(item)
  }
  function launch(entry){
    // Always resolve again on activation. Removed presets must never fall
    // back to running the macro with different arguments.
    const {item,args,error}=resolveLauncher(entry,index())
    if(error)return notify(error+'，请在管理中重新添加。')
    const job=record(item)
    if(job&&!job.state){
      if(job.approval||job.repair||job.debug)reveal(item)
      return
    }
    if(!hasExecutable(item.steps))return notify('「'+item.name+'」还没有可执行步骤，请先打开宏添加步骤。')
    run(item,structuredClone(args),entry.presetId)
  }
  function details(){
    const {item,error,prompt,preset}=resolveLauncher(selected,byId)
    const job=item&&record(item),state=launcherState(job)
    const label=job&&!job.state?states[state]:error||(prompt?'填写参数后运行':'点击直接运行')
    const title=h('span','',[item?location(item):selected.id,preset].filter(Boolean).join(' · '))
    title.title=item?title.textContent+' · '+item.id:title.textContent
    const status=h('small','',label)
    status.role='status'
    footer.replaceChildren(h('div','',title,status))
    if(!item)return
    if(job&&!job.state&&!job.pick){
      if(!job.debug&&!job.repair){
        const resume=!!job.pauseState
        const toggle=control(resume?'resume':'pause',resume?'继续':'暂停',()=>pause(job,!resume))
        toggle.disabled=!job.started||!!job.stopping||!!job.pausePending
        footer.append(toggle)
      }
      const cancel=control('stop','停止',()=>stop(job))
      cancel.disabled=!!job.stopping
      footer.append(cancel)
    }
    footer.append(control('open',job?.approval?'查看确认':job?.repair?'查看纠错':'打开宏',()=>reveal(item)))
  }
  function tile(entry){
    const {item,prompt,error,preset}=resolveLauncher(entry,byId)
    const job=item&&record(item),state=launcherState(job)
    const name=item?.name||entry.id
    const text=error||states[state]||(prompt?'填写参数':'运行')
    const button=control('run',name,()=>{
      select()
      launch(entry)
    })
    function select(){
      if(selected===entry)return
      selected=entry
      body.querySelector('[aria-current]')?.removeAttribute('aria-current')
      button.ariaCurrent='true'
      details()
    }
    button.onfocus=select
    button.className='launch-tile'
    button.dataset.entry=entry.id
    if(preset)button.dataset.preset=preset
    if(entry.presetId)button.dataset.presetId=entry.presetId
    button.dataset.state=error?'missing':state
    if(entry===selected)button.ariaCurrent='true'
    button.ariaLabel=[item?location(item):entry.id,preset,text].filter(Boolean).join(' · ')
    button.title=button.ariaLabel+(item?' · '+item.id:'')
    button.replaceChildren(h('span','',name))
    if(preset)button.append(h('span','launch-preset',preset))
    button.append(h('small','',text))
    return button
  }
  function wheel(){
    const page=Math.floor(entries.indexOf(selected)/wheelSize),pages=Math.ceil(entries.length/wheelSize)
    const list=entries.slice(page*wheelSize,(page+1)*wheelSize)
    const ring=h('div','launch-ring')
    list.forEach((entry,i)=>{
      const button=tile(entry)
      Object.assign(button.style,wheelPosition(i,list.length))
      ring.append(button)
    })
    function turn(delta){
      selected=entries[(page+delta+pages)%pages*wheelSize]
      update()
      focusEntry()
    }
    const center=h('div','launch-center')
    if(pages===1)center.append(icon('macro'))
    else center.append(control('prev','上一页',()=>turn(-1),'up'),(page+1)+'/'+pages,control('next','下一页',()=>turn(1),'down'))
    ring.append(center)
    body.append(ring)
  }
  function update(){
    if(panel.hidden)return
    const focus=panel.contains(document.activeElement)?document.activeElement.dataset.role:null
    byId=index()
    let renamed=false
    for(const entry of entries){
      const current=boundPreset(byId.get(entry.id),entry.presetId)
      if(current&&current.name!==entry.preset){
        entry.preset=current.name
        renamed=true
      }
    }
    if(renamed)store()
    form.hidden=!managing
    footer.hidden=managing||!entries.length
    manage.textContent=manage.ariaLabel=manage.title=managing?'完成':'管理'
    for(const b of modes.children)b.ariaPressed=String(config.layout===b.dataset.layout)
    body.dataset.layout=managing?'manage':config.layout
    body.replaceChildren()
    if(managing){
      refreshOptions()
      body.append(...entries.map(editRow))
    }else if(entries.length){
      if(config.layout==='wheel')wheel()
      else body.append(...entries.map(tile))
      details()
    }else body.append(control('empty','添加常用宏',()=>configure(true)))
    if(focus&&!panel.contains(document.activeElement)){
      if(focus==='launcher-run')focusEntry()
      else if(focus==='launcher-pause'||focus==='launcher-resume')focusEntry()
      else panel.querySelector('[data-role="'+focus+'"]:enabled')?.focus({preventScroll:true})
    }
  }
  function focusEntry(){
    ;(body.querySelector('[aria-current]')||body.firstChild||manage).focus()
  }
  function close(){
    panel.hidden=true
    trigger.ariaExpanded='false'
    byId=null
    body.replaceChildren()
    footer.replaceChildren()
    ;(previous?.isConnected?previous:trigger).focus({preventScroll:true})
    previous=null
  }
  function toggle(){
    if(!panel.hidden)return close()
    previous=document.activeElement
    panel.hidden=false
    trigger.ariaExpanded='true'
    configure(!entries.length)
  }
  panel.onkeydown=e=>{
    if((e.ctrlKey||e.metaKey)&&e.shiftKey&&!e.altKey&&e.key.toLowerCase()==='l')return
    e.stopPropagation()
    if(e.isComposing)return
    if(e.repeat&&e.key==='Enter')return e.preventDefault()
    if(e.key==='Escape'){
      e.preventDefault()
      close()
    }else if(e.target.matches('.launch-tile')&&['ArrowLeft','ArrowUp','ArrowRight','ArrowDown'].includes(e.key)){
      e.preventDefault()
      const delta=e.key==='ArrowLeft'||e.key==='ArrowUp'?-1:1
      selected=entries[(entries.indexOf(selected)+delta+entries.length)%entries.length]
      update()
      focusEntry()
    }
  }
  return {toggle,update}
}
