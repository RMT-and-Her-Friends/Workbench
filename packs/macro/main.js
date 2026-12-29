import * as keymap from './shortcuts.js'
import {trustPanel} from './security.js'
import {listen} from './bridge.js'
import {security,sessionButton,role,find,detail,confirmAction,notify,tool,savePolicy,pluginsByName,scoped,side,openSide,sideContext,selectPanel,revealGroup,dismissOverlay} from '../../sdk/workspace.js'
import {h,icon} from '../../sdk/core.js'
import {windowLabel,windowChoices} from './window.js'
import {request,runtimeEvents,Failure} from './bridge.js'
import {editorState,triggerGate} from './editor-state.js'
import {editor,button,dialog,toolNode,setCatalog,validate,replacementIssue,macroTools,bindingTools,contributions,callSnapshot,findStep,stepTitle,describe,branches} from './steps.js'
import {assist} from './assist.js'
import {launcherPanel} from './launcher.js'
import {macroLabels} from './launcher-model.js'
import {openTimeline} from './timeline.js'
import {stepFinder} from './step-find.js'
import {libraryFinder} from './library-find.js'
import {replacementTools} from './replace.js'
import {prepareReplacement} from './replace-change.js'
import {variableTools} from './variable-tools.js'
import {migrationDialog} from './tool-policies.js'
import {prepareRename} from './variable-rename.js'
import {repairPanel} from './repair.js'
import {controlOptions} from './fields.js'
import {editTriggers} from './triggers.js'
import {calendarName} from './calendar.js'
import {hotkeyName} from './hotkeys.js'
import {runArgs,actionIssue,definitionIssue} from './action.js'
import {actionLibrary} from './action-library.js'
import {stepHistory} from './history.js'
import {definitionMigration} from './definition-migration.js'
import {pluginImpact} from './plugin-impact.js'
import {restoredItems,showVersions} from './versions.js'
import {hasExecutable,macroToolSteps} from './action-links.js'
import {macroExecutor} from './task-provider.js'
import {recordMacro,discardRecording,recordingActive,guardRecordingExit} from './record.js'

const tree=find('.ml-tree'),canvas=find('.mc-canvas'),steps=find('.mc-steps')
const status=role('macro-status'),prompt=find('.mc-prompt'),log=find('.mc-log')
const stackBar=role('macro-debug-stack')
const visible=()=>document.body.classList.contains('macro-mode')
let uuid,edit,library,active,picker,isClosing,tasks,journal,pickers,custom,finder,globalFind
const folded=new Set(),jobs=new Map(),records=new WeakMap(),rowsByItem=new Map()
const history=stepHistory()
let links,linkedSave,launcher,catalogVersion=0
// Keep only the last organized insertion in memory. Never undo later edits.
const originals=new WeakMap()
const repairs=new WeakMap()
function undoable(item){
  const saved=repairs.get(item)
  if(!saved||running(item))return
  if(findStep(item.steps,saved.node.id)===saved.node&&JSON.stringify(saved.node)===saved.snapshot)return saved
  repairs.delete(item)
}
function replaceStep(node,next){
  for(const key of Object.keys(node))delete node[key]
  Object.assign(node,structuredClone(next))
}
function undoRepair(item){
  const saved=undoable(item)
  if(!saved)return
  replaceStep(saved.node,saved.original)
  repairs.delete(item)
  edited(item)
  if(item===active)render()
  persist()
}
function restorable(item){
  const saved=originals.get(item)
  if(!saved)return
  if(JSON.stringify(item.steps.slice(saved.start,saved.start+saved.count))===saved.snapshot)return saved
  originals.delete(item)
}
// Independent runs can share a macro ID with each other and with the editor.
const background=new Map()
const allJobs=()=>[...jobs.values(),...background.values()]
const byId=id=>jobs.get(id)||background.get(id)
const logLimit=256
let sharedIds={}
function getBindings(){return {shared:sharedIds,revision:state.revision}}
function assignInputs(item){
  for(const input of item.action?.inputs??[])input.id=uuid()
  for(const preset of item.action?.presets??[])preset.id=uuid()
}
const authored=new WeakSet()
const state=editorState({
  created:lib=>lib.items.filter(i=>authored.has(i)).map(i=>i.id),
  request,uuid:()=>uuid(),library:()=>library,getBindings,onChange:saveState,report:notify,
  onSaved:result=>{
    if(result.accessWarning)notify(result.accessWarning)
    sharedIds=result.sharedIds??{}
    applyMonitoring(result.triggers)
  }
})
const {persist,stage}=state
const permissions=security(trustPanel(state,applyMonitoring))
const migration=migrationDialog(role('policy-review'),savePolicy)
const upgrade='当前宿主不支持自动运行，请升级工作台主程序。'
let legacyHost=false
const gate=triggerGate({request,report:error=>notify(detail(error)),unsupported(){
  legacyHost=true
  if(library.items.some(item=>enabled(item).length))notify(upgrade)
  triggerButtons()
  libraryTree()
}})
let monitoring={errors:{},pending:[]}

// Events belong to a run ID. Keep only the latest record for each macro,
// separate from the saved library and from temporary window lookups.
function running(item=active){
  if(picker&&picker.item===item)return picker
  return jobs.get(records.get(item)?.id)
}
const paused=job=>job?.debug?.state==='paused'&&!job.stopping&&!job.state&&!job.approval

// Remember explicit tab choices per run. Only undo a change made by the debugger.
let inspecting,restorePanel,restoreClosed
const selectedPanel=()=>side.querySelector('.side-tabs [aria-pressed=true]').getAttribute('aria-controls')
listen(side,'panelchange',()=>{
  if(inspecting){
    inspecting.panel=selectedPanel()
    restorePanel=null
    restoreClosed=false
  }
})
listen(side,'sideclose',()=>{restoreClosed=false})
function inspect(job){
  if(job===inspecting)return
  inspecting=null
  if(restorePanel)selectPanel(restorePanel)
  if(restoreClosed)openSide(false,true)
  restorePanel=null
  restoreClosed=false
  if(!job)return
  const panel=job.panel||'ms-vars'
  if(panel!==selectedPanel()){
    restorePanel=selectedPanel()
    selectPanel(panel)
  }
  if(!job.started&&side.hidden){
    openSide(true,true)
    restoreClosed=!side.hidden
  }
  inspecting=job
}

function describeTrigger(t){
  if(t.kind==='hotkey')return hotkeyName(t)+(t.window?' · '+windowLabel(t.window):'')
  if(t.kind==='startup')return '工作台启动时'
  if(t.kind==='interval')return '每 '+t.seconds+' 秒'
  if(t.kind==='daily'||t.kind==='schedule')return calendarName(t)
  if(t.kind==='event')return '插件事件 · '+(t.node.title||t.node.rawName)
  return (t.node.title||t.node.rawName)+' · '+(t.edge==='rising'?'出现':'消失')
}
function enabled(item){return item?.triggers?.filter(t=>t.enabled)??[]}
function triggerState(item,el){
  const list=enabled(item)
  if(!list.length){
    delete el.dataset.triggerState
    return ''
  }
  const errors=list.map(t=>monitoring.errors[t.id]||actionIssue(item.action,t.args)).filter(Boolean)
  if(legacyHost)errors.unshift(upgrade)
  const pending=list.some(t=>monitoring.pending.includes(t.id))
  const expired=t=>monitoring.expired?.includes(t.id)
  const state=monitoring.paused?'paused':errors.length?'error':list.every(expired)?'expired':pending?'pending':'ready'
  el.dataset.triggerState=state
  const lines=list.map(t=>describeTrigger(t)+(monitoring.errors[t.id]?' · '+monitoring.errors[t.id]:expired(t)?' · 已结束':monitoring.next?.[t.id]?' · 下次 '+monitoring.next[t.id]:''))
  if(state==='error')lines.push(...errors.filter(error=>!lines.some(line=>line.includes(error))))
  if(state==='pending')lines.push('等待首次检测')
  if(state==='paused')lines.push('触发已暂停')
  return lines.join('\n')
}
function triggerButtons(){
  const b=role('macro-triggers')
  b.hidden=active?.kind!=='macro'||!!running()?.debug
  b.disabled=!!running()
  const count=enabled(active).length
  const info=triggerState(active,b)
  b.title=info||'设置启动方式'
  b.lastChild.textContent=b.dataset.triggerState==='error'?'触发异常':b.dataset.triggerState==='expired'?'定时已结束':count?'触发器 · '+count:'触发器'
  const any=library?.items.some(item=>enabled(item).some(t=>!monitoring.expired?.includes(t.id)))
  role('macro-resume').hidden=!monitoring.paused
  role('macro-pause').hidden=!any||monitoring.paused
  role('macro-pause').title=monitoring.emergency?'暂停全部触发器，已启动的宏继续运行。Ctrl+Alt+End 可紧急停止。':'暂停全部触发器。全局急停键不可用，请返回工作台停止。'
}
function applyMonitoring(next,refreshTree=true){
  const prev=monitoring
  monitoring=next
  triggerButtons()
  if(refreshTree&&JSON.stringify(prev)!==JSON.stringify(next))libraryTree()
  if(!find('#macro-record[open]')){
    if(!prev.paused&&next.paused)notify('已暂停全部触发器，可从标题栏恢复。')
    if(prev.paused&&!next.paused)notify('已恢复触发。')
  }
  for(const [id,error] of Object.entries(next.errors)){
    if(prev.errors[id]===error)continue
    const item=library.items.find(m=>enabled(m).some(t=>t.id===id))
    if(item){notify(item.name+' · '+error);break}
  }
}
async function setPaused(paused){
  try{
    if(!paused){
      if(!library||!catalogReady||triggerBlock().blocked)return notify('请先保存宏库并结束当前编辑操作，再恢复触发。')
      // A reconnected service has no record of the previous editor gate.
      // Check the saved revision again before lifting its pause.
      const revision=state.revision
      await request('macro.triggerGate',{revision,blocked:false})
      if(state.revision!==revision||triggerBlock().blocked)return notify('宏库已变化，请核对后再恢复触发。')
    }
    applyMonitoring(await request('macro.pauseTriggers',{paused}))
  }catch(error){notify(detail(error))}
}
const blockingDialogs='#macro-pop[open],#macro-record[open],#macro-timeline[open],#macro-action[open],#macro-run-args[open],#action[open] [data-role^="macro-"]'
function triggerBlock(){
  if(isClosing()||linkedSave||!state.saved||picker||find(blockingDialogs))return {blocked:true}
  // The trigger draft belongs to the dialog, even if the sidebar selection changes.
  const dialog=find('#macro-triggers[open]')
  return dialog?{blocked:true,macroId:dialog.dataset.triggerOwner}:{blocked:false}
}
function syncTriggerGate(){
  if(!library||!catalogReady)return
  const {blocked,macroId}=triggerBlock()
  gate(state.revision,blocked,macroId)
}
let confirming=false
function saveState(){
  // Rechecking a staged restore or import can replace live editor objects.
  // Hold the same lock as the original submission until the query finishes.
  if(confirming!==state.confirming){
    confirming=state.confirming
    if(!linkedSave&&!isClosing())document.body.inert=confirming
  }
  const b=role('macro-save')
  b.lastChild.textContent=state.writing?'保存中':state.conflict?'处理冲突':state.unknown?'核对保存':state.saved?'已保存':state.error?'重试保存':'保存'
  b.title=state.saved?'保存宏库 (Ctrl+S)':state.error||'保存宏库 (Ctrl+S)'
  b.classList.toggle('mc-failed',!!state.error&&!state.saved)
  b.disabled=(!library&&!state.unknown)||state.writing||state.saved
  syncTriggerGate()
}
async function saveDraft(){
  if(!state.conflict){
    const checking=state.unknown
    const saved=await persist()
    // A new service instance may no longer have the original receipt.
    // Only an explicit check can offer a backup and reload. Never resubmit.
    if(!checking||!state.unknown||isClosing())return saved
  }
  const text=h('textarea')
  text.readOnly=true
  text.rows=6
  text.value=JSON.stringify(library)
  text.ariaLabel='当前宏库草稿'
  const message=h('p','ma-warning')
  message.role='alert'
  const retry=state.external?button('macro-retry-original','核对原版并保存',async()=>{
    if(await persist())d.close()
    else message.textContent=state.external?'磁盘文件仍与原版不同或无法核对。请先备份草稿并重载。':state.error
  }):null
  const reload=button('macro-reload','备份草稿并重载',async()=>{
    if(jobs.size||background.size||picker){
      message.textContent='请等宏和异步任务结束后再重载。'
      return
    }
    d.close()
    try{
      await state.recover(next=>{
        history.clear()
        library=next
        globalFind.invalidate()
        edit.batch.clear()
        edit.sidebar.dismiss()
        select(parent(active?.id)||library.items[0],true)
      })
      notify('已重载磁盘版本。本地草稿可从「历史版本与回收站」的「冲突草稿」找回。')
    }catch(error){
      if((state.conflict||state.unknown)&&!isClosing()){
        message.textContent=detail(error)
        d.showModal()
      }else notify(detail(error))
    }
  },'refresh')
  reload.className='primary'
  const d=dialog('处理宏库保存冲突',h('div','ma-preview',
    h('p','',state.external?'磁盘上的宏库已变更，自动保存已暂停。':state.error),
    h('p','','重载前会将当前整库备份到 macros/versions，可从「历史版本与回收站」的「冲突草稿」找回。重载不会写入磁盘上的宏库，已启用的触发器将按磁盘版本生效。'),
    retry?h('p','','如果磁盘已恢复到编辑前的原版，可核对后继续保存本地修改。'):null,
    h('details','',h('summary','','手动复制整库 JSON（可能含私人信息）'),text),
    message,h('div','ma-buttons',retry,reload)))
}
function changed(item=active,keepRecord=false,stepsOnly=false){
  if(!library)return
  state.changed(stepsOnly?item:null)
  globalFind.invalidate()
  if(!keepRecord&&!running(item)&&records.delete(item)&&item===active)showRecord()
}
// Only input events from the same field and focus session coalesce. A
// toolbar command or selection change remains a separate edit.
let typing,inputGroup
steps.addEventListener('focusout',()=>{typing=undefined})
steps.addEventListener('input',e=>{
  if(!e.target.matches('textarea,input:not([type]),input[type=text],input[type=number]'))return
  if(typing?.field!==e.target){
    const root=e.target.closest('.mc-steps > .mc-list > .mc-group')?.firstElementChild.dataset.nodeId
    typing={field:e.target,group:{root}}
  }
  inputGroup=typing.group
},true)
steps.addEventListener('input',()=>{inputGroup=undefined})
function historyButtons(){
  const hidden=active?.kind!=='macro'||!!running()
  for(const direction of ['undo','redo']){
    const b=role('macro-'+direction)
    b.hidden=hidden
    b.disabled=hidden||!history.can(active,direction)
  }
}
function edited(item=active,keepRecord=false,group){
  history.record(item,{group})
  changed(item,keepRecord,true)
  if(item===active)finder.refresh()
  historyButtons()
}
async function exclusively(save){
  if(linkedSave||isClosing())throw new Error('正在保存，请稍后再操作。')
  document.body.inert=true
  try{
    linkedSave=(async()=>{
      const stamp=state.version
      if(!await persist())throw new Failure('unsaved',state.error)
      if(stamp!==state.version)throw new Failure('changed','宏库已变化，请重新打开并核对。')
      await save()
    })()
    syncTriggerGate()
    await linkedSave
  }finally{
    linkedSave=null
    if(!isClosing())document.body.inert=false
    syncTriggerGate()
  }
}
function saveLinked(change,direction){
  const actor=change.actor??active
  return exclusively(async()=>{
    const plan=change.type==='replace'?prepareReplacement(library,change,direction,replacementIssue):
      prepareRename(library,actor,change,direction)
    if(change.owners.some(m=>running(m)||[...background.values()].some(job=>job.macroId?.split(':')[0]===m.id)))
      throw new Error('请等相关宏停止后再操作。')
    for(const item of change.owners)history.watch(item)
    await stage('macro.put',{library:plan.draft,renameShared:plan.renameShared,checkpoint:'bulk'},result=>{
      plan.apply()
      history.commitLinked(change,direction,library.items)
      if(plan.renameShared){
        links.moved(change,direction,result.sharedVersion)
        edit.sidebar.sharedVariables(result.shared)
      }
      for(const item of change.owners)records.delete(item)
      globalFind.invalidate()
      render()
    })
  })
}
export function reviewPlugin(plugin){
  if(!library||!catalogReady)return null
  const labels=libraryLabels()
  const {rows,affected,issues,changes}=pluginImpact(library.items,plugin,bindingTools())
  const macros=rows.map(({item,refs,via,triggers})=>({
    name:labels.get(item.id),
    refs:refs.map(r=>'步骤 '+r.order+' · '+r.tool+(r.inactive?'（已禁用）':'')),
    via:via.map(id=>labels.get(id)),
    triggers:triggers.map(t=>describeTrigger(t)+' · '+(!t.enabled?'未启用':monitoring.paused?'全部暂停':
      monitoring.expired?.includes(t.id)?'已过期':monitoring.errors[t.id]?'有错误':'已启用'))
  }))
  const running=[]
  for(const job of allJobs()){
    const id=job.item?.id||job.macroId?.split(':')[0]
    if(job.pick||!(job.plugins?.has(plugin)??affected.has(id)))continue
    running.push((job.parentId?'子任务':'宏')+' · '+(labels.get(id)||job.name)+' · '+job.id)
  }
  const format=({item,where,node,reason})=>[labels.get(item.id),where,node.rawName,reason].filter(Boolean).join(' · ')
  const triggers=macros.reduce((n,m)=>n+m.triggers.length,0)
  const review=issues.length||changes.length
  return {
    running,
    summary:`${macros.length} 个宏 · ${triggers} 个触发器`,
    items:macros.map(m=>({
      name:m.name,
      notices:m.triggers.map(t=>'触发器 · '+t),
      detail:m.via.length?'调用 · '+m.via.join('、'):'',
      references:m.refs.join('，')
    })),
    report:macros.length?{
      title:`宏工具复检 · ${macros.length} 个关联宏 · ${issues.length} 处需核对 · ${changes.length} 处可迁移`,
      warnings:issues.map(format),
      details:changes.map(change=>'兼容旧定义 · '+format(change)),
      note:review?'未改写宏、触发器或授权。':'',
      action:review&&!find('#macro-pop[open]')?'核对宏工具':''
    }:null
  }
}
export function checkTools(plugin){
  if(!library||!catalogReady||linkedSave)return
  find('#tool-menu:popover-open')?.hidePopover()
  const stamp=state.version,catalog=catalogVersion,tools=bindingTools()
  const plan=definitionMigration(library.items,tools,plugin)
  const {changes,issues}=plan
  const owners=new Set(changes.map(c=>c.item))
  const stale=()=>stamp!==state.version||catalog!==catalogVersion
  const obsolete='宏库或工具列表已变化，请重新核对。'
  const content=h('div','ma-preview',h('p','',changes.length?
    '可迁移 '+owners.size+' 个宏中的 '+changes.length+' 处旧定义。只更新兼容引用，不改参数、触发器开关或授权。迁移前会保存历史版本，相关步骤的撤销记录将重置。':
    '没有可自动迁移的旧定义。'))
  const d=dialog(plugin?'核对宏工具 · '+plugin:'核对宏工具',content)
  const labels=libraryLabels()
  function section(rows,label,open){
    if(!rows.length)return
    const list=h('div','ma-selection')
    for(const {item,node,step,where,reason} of rows){
      const line=h('div','',h('bdi','',labels.get(item.id)+' · '+where+' · '+node.plugin+' / '+node.rawName))
      if(reason){
        const jump=button('macro-tool-review',reason+' ›',()=>{
          d.close()
          if(stale())return notify(obsolete)
          select(item,true)
          if(step)edit.reveal(step)
          else if(running(item))notify('请先停止该宏再检查触发器。')
          else role('macro-triggers').click()
        })
        line.append(jump)
      }
      list.append(line)
    }
    const part=h('details','mp-section',h('summary','',label+' · '+rows.length),list)
    part.open=open
    content.append(part)
  }
  section(issues,'需手动检查，保留原样',true)
  section(changes,'兼容的旧定义',!issues.length)
  const apply=button('macro-migrate-tools','迁移兼容引用',()=>{
    d.close()
    exclusively(async()=>{
      if(stale())throw new Error(obsolete)
      if(jobs.size||background.size||picker)throw new Error('请等宏和异步任务停止后再迁移。')
      const draft=structuredClone(library)
      definitionMigration(draft.items,tools,plugin).apply()
      await stage('macro.put',{library:draft,checkpoint:'bulk'},()=>{
        plan.apply()
        for(const item of owners){
          history.synchronize(item)
          records.delete(item)
        }
        globalFind.invalidate()
        render()
        notify('已迁移 '+changes.length+' 处引用。可从「历史版本与回收站」恢复。')
      })
    }).catch(error=>notify(error.detail||error.message))
  })
  content.append(h('div','ma-buttons',button('','关闭',()=>d.close()),changes.length?apply:null))
}
function removeItem(item){
  return exclusively(async()=>{
    if(running(item)||!library.items.includes(item)||siblings(item.id).length)throw new Error('宏库状态已变化，请重新选择。')
    const draft={...library,items:library.items.filter(i=>i!==item)}
    await stage('macro.put',{library:draft,checkpoint:'delete'},()=>{
      library=draft
      history.remove(item)
      globalFind.invalidate()
      select(active===item?parent(item.parent)||library.items[0]:active)
    })
  }).catch(error=>notify(error.detail||error.message))
}
function restoreVersion(params){
  return exclusively(async()=>{
    if(jobs.size||background.size||picker)throw new Error('请等宏和异步任务结束后再恢复。')
    await stage('macro.restore',params,result=>{
      if(result.item){
        const current=new Map(library.items.map((m,index)=>[m.id,index]))
        history.applyRestore(library.items,restoredItems(result,current))
        for(const item of [result.item,...result.also]){
          const i=current.get(item.id)
          if(i===undefined)library.items.push(item)
          else if(item===result.item&&!result.unchanged){
            records.delete(library.items[i])
            library.items[i]=item
          }else if(item!==result.item)library.items[i].triggers=item.triggers
        }
      }else{
        history.clear()
        library=result.library
      }
      globalFind.invalidate()
      edit.batch.clear()
      edit.sidebar.dismiss()
      select(parent(result.item?.id??active?.id)||library.items[0],true)
      notify(result.preserved?'已恢复。原文件保留在 macros/'+result.preserved:'已恢复，找回的触发器已停用。')
    })
  }).catch(error=>notify(error.detail||error.message))
}
async function travel(direction){
  if(!visible()||active?.kind!=='macro'||running()||find('dialog[open]'))return
  try{
    const change=history.linkedAt(active,direction,library.items)
    if(change)return await saveLinked(change,direction)
  }catch(error){historyButtons();return notify(error.detail||error.message)}
  const result=history.move(active,direction,library.items,item=>
    running(item)||[...background.values()].some(job=>job.macroId?.split(':')[0]===item.id))
  if(!result)return
  edit.batch.clear()
  edit.sidebar.dismiss()
  changed()
  render()
  if(result.recovered)notify('已恢复调用，沿用从历史版本找回的「'+result.recovered.name+'」。')
  if(result.kept)notify('已恢复原步骤。「'+result.kept.name+'」有改动、正在运行或仍被引用，已保留。')
}
export function macrosSaved(){return !linkedSave&&state.saved}
// A restart must not run the quit path, which cancels tasks and recordings.
export async function saveForUpdate(){
  if(jobs.size||background.size||picker||linkedSave)throw new Error('有宏任务、选择操作或保存正在进行，请结束后重试。')
  return persist()
}
export async function flushMacros(){
  syncTriggerGate()
  let failed=false
  if(linkedSave){
    try{await linkedSave}
    catch{failed=true}
  }
  await discardRecording()
  if(jobs.size||background.size){
    const done=Promise.all(allJobs().map(job=>job.done))
    stopAll()
    await Promise.race([done,new Promise(resolve=>setTimeout(resolve,3500))])
  }
  const saved=await persist()
  return saved&&!failed&&macrosSaved()
}
export function suspendMacros(){
  if(!visible())return
  leaveMacros()
  return ()=>select(active,true)
}
export function leaveMacros(){
  finder.close()
  discardRecording()
  inspect(null)
  document.body.classList.remove('macro-mode')
  liveButton()
  edit.sidebar.dismiss()
  sideContext('home')
  tree.querySelector('[aria-current]')?.removeAttribute('aria-current')
}
export function macroCommandState(){
  return {running:!!running(),finding:finder.visible(),selecting:edit.batch.canRun('clear')}
}

function registerEditorCommands(commands){
  const editing=()=>visible()&&active?.kind==='macro'
  const search=replace=>{
    finder.open(replace)
    globalFind.unmark()
  }
  commands.register('library.find',()=>globalFind.open())
  commands.register('library.replace',()=>globalFind.open(true))
  commands.register('library.close',globalFind.close)
  commands.register('library.jump',globalFind.jumpFirst)
  commands.register('library.replaceOne',()=>role('library-replace-one').click())
  commands.register('steps.find',()=>search(false),editing)
  commands.register('steps.replace',()=>search(true),editing)
  commands.register('steps.close',()=>finder.close(true))
  commands.register('steps.replaceOne',()=>role('step-replace-one').click())
  for(const direction of ['prev','next'])commands.register('steps.'+direction,()=>{
    role('step-find-'+direction).click()
    globalFind.unmark()
  })
  commands.register('actions.insert',edit.sidebar.insertFirst,editing)
  commands.register('actions.leave',edit.sidebar.leaveSearch)
  commands.register('actions.cancel',edit.sidebar.dismiss)
  for(const name of ['all','copy','cut','paste','group','ungroup','clear','delete'])
    commands.register('batch.'+name,()=>edit.batch.run(name),()=>editing()&&edit.batch.canRun(name))
}
function actions(){
  const run=running()
  const busy=!!run
  const current=active?.kind==='macro'
  edit.sidebar.state(current,busy)
  edit.batch.state(busy)
  historyButtons()
  const repairing=!!run?.repair&&!run.stopping
  steps.inert=busy&&!repairing
  if(repairing!==steps.hasAttribute('data-repairing')||repairing){
    steps.toggleAttribute('data-repairing',repairing)
    for(const el of steps.querySelectorAll('.mc-head,.mc-body,[data-role=step-note-view],[data-role=inline-undo],[data-role=macro-add],[data-role=macro-branch-add]'))el.inert=repairing
  }
  for(const b of steps.querySelectorAll('[data-role=macro-breakpoint]'))b.disabled=busy
  find('.mc-title').inert=busy
  for(const name of ['macro-new','macro-folder','macro-import','macro-launcher','home-macro-new'])role(name).disabled=!library
  role('home-launcher').hidden=!library?.items.some(item=>item.kind==='macro')
  role('home-example').hidden=!role('home-launcher').hidden
  role('home-example').disabled=!library||!catalogReady
  role('macro-export-all').disabled=!library?.items.length
  role('macro-run').hidden=role('macro-debug').hidden=busy||!current
  role('macro-record').hidden=busy||!current||!navigator.platform.startsWith('Win')
  role('macro-assist').hidden=role('macro-timeline').hidden=busy||!current
  role('macro-timeline').disabled=!current||!active.steps.length
  role('macro-run').disabled=role('macro-debug').disabled=busy||!current||!hasExecutable(active.steps)
  role('macro-save').hidden=!!run?.debug
  const ordinary=run&&!run.pick&&!run.debug&&!run.repair
  role('macro-run-pause').hidden=!ordinary||!!run.pauseState
  role('macro-run-resume').hidden=!ordinary||!run.pauseState
  role('macro-run-pause').disabled=role('macro-run-resume').disabled=!ordinary||!run.started||!!run.stopping||!!run.pausePending
  const blocked=!run?.debug||run.stopping||run.approval||run.pending||run.repair
  role('macro-debug-pause').hidden=!run?.debug||paused(run)
  role('macro-debug-pause').disabled=!!blocked||run.debug.state!=='running'
  const currentStep=paused(run)&&(run.debug.stack?.length?childStep(run,run.debug):
    steps.querySelector('[data-debug-paused]')?.dataset)
  const calling=['call','inline'].includes(currentStep?.kind)&&currentStep.mode!=='async'
  role('macro-debug-step').lastChild.textContent=calling?'单步进入':'单步'
  for(const name of ['macro-debug-continue','macro-debug-step','macro-debug-over']){
    role(name).hidden=!paused(run)||name==='macro-debug-over'&&!calling
    role(name).disabled=!!blocked
  }
  role('macro-stop').hidden=!busy
  role('macro-stop').disabled=!!run?.stopping
  liveButton()
  triggerButtons()
  saveState()
}
let catalogReady=false,pendingMigration=false
function readyForStartup(){
  role('macro-check-tools').disabled=!library||!catalogReady
  role('home-example').disabled=!library||!catalogReady
  syncTriggerGate()
}
async function loadLibrary(){
  tree.replaceChildren()
  actions()
  try{
    const loaded=await request('macro.open')
    if(loaded.referenceVersion!==2)throw new Error('请升级工作台主程序后再编辑宏库。')
    pendingMigration=!!loaded.pendingMigration
    if(loaded.accessWarning)notify(loaded.accessWarning)
    sharedIds=loaded.sharedIds??{}
    library=loaded.library
    if(loaded.recoverable)notify('未找到当前宏库，可从「历史版本与回收站」找回。')
    state.open(loaded.revision)
    for(const {start,approval,debug,pause} of await request('macro.instances')){
      if(byId(start.id))continue
      const item=parent(start.macroId)
      if(start.parentId||!item||start.revision!==loaded.revision){
        startedTask(start)
      }else{
        const job=registerRun({id:start.id,item,debug:start.mode==='debug'})
        job.started=true
        job.plugins=runPlugins(item)
        job.children=callSnapshot(item,parent,callTargets(item))
        refreshJobs(job)
      }
      if(pause)pauseState(pause)
      if(debug)debugUpdate(debug)
      if(approval)update(approval)
    }
    applyMonitoring(loaded.triggers,false)
    render()
    globalFind.invalidate()
    readyForStartup()
  }catch(error){
    tree.replaceChildren(h('p','',detail(error)),button('','重新读取',loadLibrary,'reload'))
  }finally{
    migration.library(()=>library?.items)
    role('macro-versions').disabled=false
  }
}

function parent(id){return library.items.find(i=>i.id===id)}
function path(item,lookup=parent){
  const names=[]
  for(let cur=item;cur;cur=lookup(cur.parent))names.unshift(cur.name)
  return names
}
function libraryLabels(){
  const index=new Map(library.items.map(m=>[m.id,m]))
  return macroLabels(library.items,m=>path(m,id=>index.get(id)).join(' / '))
}
function callTargets(item){
  const targets=libraryLabels()
  targets.delete(item.id)
  return targets
}
const siblings=id=>library.items.filter(i=>(i.parent??null)===id)
function select(item,open=false){
  if(item!==active)inspect(null)
  if(open){
    runtimeEvents.dispatchEvent(new Event('workspace'))
    document.body.classList.add('macro-mode')
    revealGroup('macro-library-toggle')
  }
  if(visible())sideContext(item?.kind==='macro'?'macro':'folder')
  for(let p=parent(item?.parent);p;p=parent(p.parent))folded.delete(p.id)
  if(open&&item===active){
    libraryTree()
    tree.querySelector('[aria-current=true]')?.scrollIntoView({block:'nearest'})
    liveButton()
    if(running()?.debug){
      inspect(running())
      highlight(running())
    }
    return
  }
  // Changing editors detaches the input that requested the window list.
  if(picker&&picker.item===active)stop(picker)
  active=item
  if(visible()&&item?.kind==='macro')selectPanel('ms-actions')
  edit.reset()
  render()
  if(!paused(running()))canvas.scrollTop=0
  tree.querySelector('[aria-current=true]')?.scrollIntoView({block:'nearest'})
}
function create(kind,dest=visible()?(active?.kind==='folder'?active.id:active?.parent??null):null,example=null){
  const item={id:uuid(),name:'',kind,parent:dest}
  const base=example?'示例 · 计算 23 × 37':kind==='folder'?'新建文件夹':'新建宏'
  if(kind==='macro')item.steps=example?[example]:[]
  const names=new Set(siblings(dest).map(i=>i.name))
  item.name=base
  for(let i=2;names.has(item.name);i++)item.name=base+' '+i
  authored.add(item)
  library.items.push(item)
  changed(item)
  select(item,true)
  if(kind==='folder')rename(item)
}
function rename(item){
  confirmAction({title:'重命名'+(item.kind==='macro'?'宏':'文件夹'),value:item.name,label:'保存',action:'macro-rename-ok',accept:name=>{
    item.name=name;changed(item);render()
  }})
  find('#action input').ariaLabel='名称'
}
function options(item){
  const folder=item.kind==='folder'
  const name=folder?'文件夹':'宏'
  const menu=h('div','mc-choices')
  const d=dialog(item.name,menu)
  const add=(key,label,symbol,fn)=>menu.append(button(key,label,()=>{d.close();fn()},symbol))
  const refs=folder?null:custom.references(item)
  if(!folder){
    add('macro-security','安全与权限','settings',()=>permissions(item.id))
    add('macro-find','查找步骤 (Ctrl+F)','search',()=>{select(item,true);finder.open()})
    add('macro-journal','查看日志','journal',()=>{select(item,true);journal.forItem(item.id)})
    if(item.action||refs.count)add('macro-references','查看引用 · '+refs.count,'search',refs.show)
    if(running(item))return
    add('macro-action','自定义动作…','layers',()=>{select(item,true);custom.configure(item)})
    if(item.steps.length)add('macro-extract','封装步骤…','macro',()=>{select(item,true);custom.extract(item)})
    if(item.action)add('macro-export','导出自定义动作…','download',()=>custom.exportBundle(item))
  }
  add('macro-export-package','导出'+name+'包…','upload',()=>custom.exportPackage(item))
  if(folder){
    add('macro-inside','在此新建宏','plus',()=>create('macro',item.id))
    add('macro-subfolder','新建子文件夹','folder',()=>create('folder',item.id))
  }
  add('macro-rename','重命名','pen',()=>rename(item))
  if(undoable(item))add('macro-undo-repair','撤销上次定位修复','refresh',()=>undoRepair(item))
  if(restorable(item)&&!running(item))add('macro-restore','还原上次整理的录制步骤','refresh',()=>{
    const saved=restorable(item)
    if(!saved||running(item))return
    item.steps.splice(saved.start,saved.count,...saved.original)
    originals.delete(item)
    edited(item)
    if(item===active)edit.reveal(saved.original[0])
    persist()
  })
  add('macro-move','移动到…','folder',()=>{
    const choices=h('div','mc-choices')
    const dest=dialog('移动'+name,choices)
    for(const f of [null,...library.items.filter(i=>i.kind==='folder')]){
      if((f?.id??null)===(item.parent??null))continue
      let p=f
      while(p&&p!==item)p=parent(p.parent)
      if(p)continue
      choices.append(button('',f?path(f).join(' / '):'宏库根目录',()=>{
        dest.close();item.parent=f?.id??null;changed(item);select(active)
      },'folder'))
    }
    if(!choices.children.length)choices.append(h('p','','没有其他可用文件夹。'))
  })
  add('macro-delete','删除'+name,'trash',()=>{
    if(siblings(item.id).length)return notify('请先移出或删除文件夹中的内容。')
    const count=refs?.count
    const warning=count?'另有 '+count+' 个宏引用它，删除后这些调用将失效。':''
    const linked=history.hasLinked(item)?'与其他宏共同编辑的撤销或重做记录及其依赖也会清除。':''
    confirmAction({title:'删除'+name+'？',description:'删除「'+item.name+'」前会备份宏库，可从历史版本找回。'+warning+linked,
      label:'删除',action:'macro-delete-ok',accept:()=>removeItem(item)})
  })
}
function markRun(item){
  const entry=rowsByItem.get(item)
  if(!entry)return
  const {button,badge,more}=entry
  const job=running(item)
  more.title=job?'查看日志和引用':'管理 '+item.name
  badge.hidden=!job
  if(!job){
    delete button.dataset.runState
    badge.textContent=''
    return
  }
  button.dataset.runState=job.stopping?'stopping':job.approval?'approval':job.repair||paused(job)?'paused':job.pauseState||'running'
  badge.textContent=job.stopping?'停止中':job.approval?'待确认':job.repair?'待处理':paused(job)||job.pauseState==='paused'?'已暂停':job.pauseState?'暂停中':'运行中'
}
function libraryTree(){
  launcher?.update()
  rowsByItem.clear()
  const rows=document.createDocumentFragment()
  // Build ordered child lists once. Looking up every parent by scanning
  // the entire library made even a flat library quadratic.
  const children=new Map()
  for(const item of library.items){
    const id=item.parent??null
    if(!children.has(id))children.set(id,[])
    children.get(id).push(item)
  }
  function visit(id,depth,prefix){
    for(const i of children.get(id)??[]){
      const folder=i.kind==='folder'
      const row=h('div','ml-row')
      row.style.paddingLeft=Math.min(depth*13,85)+'px'
      const b=button('',h('span','',i.name),()=>{
        if(folder){
          if(folded.has(i.id))folded.delete(i.id)
          else if(!visible()||active===i)folded.add(i.id)
          if(!visible())return libraryTree()
        }
        select(i,true)
      },folder?'folder':i.action?.enabled?'layers':'macro')
      const more=tool('more','管理 '+i.name,()=>options(i))
      b.title=prefix+i.name
      if(folder){
        b.ariaExpanded=String(!folded.has(i.id))
        b.prepend(icon('down'))
        b.dataset.folderId=i.id
      }else{
        b.dataset.macroId=i.id
        const badge=h('small','ml-running')
        b.append(badge)
        rowsByItem.set(i,{button:b,badge,more})
        markRun(i)
        const info=triggerState(i,b)
        if(info){
          b.title+='\n'+info
          const list=enabled(i)
          const hint=list.length===1&&list[0].kind==='hotkey'?list[0].key:list.length
          b.append(h('small','ml-trigger',icon('clock'),String(hint)))
        }
      }
      if(i===active&&visible()){row.classList.add('selected');b.ariaCurrent='true'}
      more.dataset.role='macro-menu'
      row.append(b,more)
      rows.append(row)
      if(folder&&!folded.has(i.id))visit(i.id,depth+1,b.title+' / ')
    }
  }
  visit(null,0,'')
  tree.replaceChildren(rows)
  if(!library.items.length)tree.append(h('p','','还没有宏'))
}
function render(){
  if(!library)return
  typing=undefined
  history.watch(active)
  libraryTree()
  edit.custom(library.items,active)
  edit.batch.bind(active)
  const title=find('.mc-title')
  title.replaceChildren()
  if(active){
    const crumbs=path(active)
    crumbs.pop()
    const renameBtn=button('macro-title',h('span','',active.name),()=>rename(active))
    renameBtn.title='重命名 · '+active.name
    renameBtn.append(icon('pen'))
    title.append(h('small','',['宏库',...crumbs].join(' / ')),renameBtn)
  }else title.append(h('strong','','宏库'))
  const targets=active?.kind==='macro'?callTargets(active):null
  if(targets)steps.replaceChildren(edit.section(active.steps,targets))
  else steps.replaceChildren(h('div','mc-empty',icon('macro'),
    h('h3','',active?'在此文件夹中创建宏':'创建第一个宏'),
    h('p','','把常用动作按顺序组合，随时在本机运行。'),
    button('macro-first','新建宏',()=>create('macro'),'plus')))
  finder.bind(active,targets)
  showRecord()
  actions()
}

function liveButton(){
  const live=role('macro-live')
  const list=[...jobs.values()]
  live.hidden=!list.length
  if(!list.length)return
  // Cycle through running macros, starting with any pending decisions.
  list.sort((a,b)=>Number(!!b.approval)-Number(!!a.approval))
  const current=visible()?running():null
  const index=list.indexOf(current)
  const next=list[0].approval&&!current?.approval?list[0]:list[(index+1)%list.length]
  live.classList.toggle('mc-other',list.length>1||next.item!==active)
  const label=next.stopping?'正在停止':next.approval?'宏等待确认':next.repair?'宏等待纠错':paused(next)?'调试已暂停':
    next.pauseState==='paused'?'宏已暂停':next.pauseState?'宏暂停中':next.pick?.label||'宏运行中'
  const text=(list.length>1?list.length+' 项 · ':'')+label+' · '+next.item.name
  live.lastChild.textContent=text
  live.title='切换到「'+path(next.item).join(' / ')+'」'
  live.onclick=()=>select(next.item,true)
}
function refreshJobs(...changed){
  launcher?.update()
  tasks.update(...changed)
  const all=role('macro-stop-all')
  all.hidden=!jobs.size&&!background.size
  all.disabled=allJobs().every(job=>job.stopping)
  const roots=changed.filter(job=>job.item)
  for(const job of roots)markRun(job.item)
  if(roots.length)actions()
}
function setState(state,text){
  status.dataset.state=state
  status.replaceChildren(icon(({success:'check',error:'close',running:'clock',stopped:'stop',paused:'pause'})[state]||'layers'),h('span','',text))
  status.title=text
  if(log.childElementCount)status.append(h('small','',log.hidden?'展开记录':'收起记录'),icon(log.hidden?'up':'down'))
  status.ariaExpanded=String(!log.hidden)
}
function permission(job){
  prompt.replaceChildren()
  if(!job?.approval||job.stopping)return
  prompt.append(...consent(job,'macro'))
}
function consent(job,prefix){
  const data=job.approval
  const {id,ticket,preview,step}=data
  const buttons=h('div','mc-consent')
  buttons.inert=!!job.deciding
  const decide=async decision=>{
    if(job.approval!==data||job.stopping||job.deciding)return
    job.deciding=true
    buttons.inert=true
    if(job.item&&job.item===active)permission(job)
    tasks.update(job)
    try{await request('macro.decide',{id,ticket,decision})}
    catch(error){
      if(job.approval!==data)return
      job.deciding=false
      if(job.item&&job.item===active)permission(job)
      tasks.update(job)
      tasks.warn(detail(error))
    }
  }
  buttons.append(button(prefix+'-deny','拒绝',()=>decide('deny')))
  if(data.rememberable&&(!job.pick||job.pick.key==='locate'))buttons.append(button(prefix+'-allow',job.pick?'本次测试允许此工具':'本次运行允许此工具',()=>decide('chat')))
  const once=button(prefix+'-once','允许一次',()=>decide('once'))
  once.className='primary'
  buttons.append(once)
  return [h('strong','',stackPath(job,data.stack)+' · 请确认操作 · '+step.name),
    h('pre','',[step.input,preview].filter(Boolean).join('\n')),buttons]
}
function stackPath(job,stack=[]){
  return [job.item?.name??job.name,...stack.map(frame=>frame.name)].join(' › ')
}
function childStep(job,{stack,nodeId}){
  return job.children?.get(stack?.at(-1)?.macroId)?.get(nodeId)
}
function showStack(job){
  const current=paused(job)?job.debug:job?.current
  if(!current?.stack?.length||job.state){
    if(!stackBar.hidden){
      stackBar.hidden=true
      stackBar.replaceChildren()
      stackBar.title=''
    }
    return
  }
  stackBar.hidden=false
  const path=stackPath(job,current.stack)
  const child=childStep(job,current)
  const label=child?[child.order,child.title,child.summary].filter(Boolean).join(' · '):current.step?.name
  stackBar.title=[path,label].filter(Boolean).join('\n')
  stackBar.replaceChildren(h('div','',path),h('div','',label))
}
// Inline frames have their own scope but their cards live in this editor.
// Only a call to a different library macro crosses the visible boundary.
function visibleNode(stack,nodeId){
  return stack?.find(frame=>!frame.macroId.includes(':'))?.callId||nodeId
}
function showStep({nodeId,step,result,stack,child},scroll,debug){
  const nested=stack?.length
  const id=visibleNode(stack,nodeId)
  const target=steps.querySelector('[data-node-id="'+id+'"]')
  const info=nested?child:target?.dataset
  const implicit=step.name==='list_windows'&&info&&info.action!=='list_windows'
  if(target){
    if(!nested||stack.every(f=>f.macroId.includes(':')))target.dataset.state=step.state
    if(scroll&&!['success','error','denied'].includes(step.state))target.scrollIntoView({block:'nearest'})
  }
  let row=log.querySelector('[data-seq="'+step.seq+'"]')
  if(!row){
    row=h('div','mc-event')
    row.dataset.seq=step.seq
    log.append(row)
  }
  row.dataset.state=step.state
  const name=info?.action==='variable'&&step.output&&['running','success'].includes(step.state)?step.output:step.name==='list_windows'?'列出窗口':
    info&&step.name===info.probeName?info.probeTitle:(nested?child?.title:target?.querySelector('strong')?.textContent)||step.name
  const call=['call','spawn'].includes(step.name)&&['running','success'].includes(step.state)
  const phase=({try:'尝试',catch:'捕获异常',finally:'最终执行',retry:'重试',ignore:'忽略失败'})[step.name]
  const label=nodeId==='$output'?'返回动作结果':call&&name!==step.output?name+' · '+step.output:phase?name+' · '+phase:name
  const title=nested?[...stack.map(frame=>frame.name),label].join(' › '):label
  const text=({approval:'等待授权',running:'执行中',success:'已完成',denied:'已拒绝',error:'失败',stopped:'已停止'})[step.state]||'准备执行'
  const elapsed=debug&&step.state!=='running'&&step.elapsedMs!=null?' · '+step.elapsedMs+' ms':''
  row.replaceChildren(h('div','',h('span','',step.seq+'  '+title),h('small','',text+elapsed)))
  if(debug){
    if(step.arguments!=null)row.append(h('pre','',h('span','','参数　'),step.arguments))
    if(['if','while'].includes(step.name)&&step.state==='success'){
      const matched=String(result)==='true'
      const branch=step.name==='while'?(matched?'循环体':'退出循环'):(matched?'满足条件':'否则')
      row.append(h('pre','',h('span','','分支　'),step.output+' → '+branch))
    }
  }
  const output=call?result:implicit?step.output:result??step.output
  if(output!=null && output!==''){
    const value=h('span','',String(output))
    value.dataset.role='macro-result'
    const returned=(call||step.name==='return')&&step.state==='success'
    const prefix=returned?(step.name==='spawn'?'任务 ID':'返回值'):debug?'结果':''
    row.append(h('pre','',prefix?h('span','',prefix+'　'):null,value))
  }
  return title+' · '+text
}
function highlight(job){
  showStack(job)
  const old=steps.querySelector('[data-debug-paused]')
  if(old)delete old.dataset.debugPaused
  if(!paused(job))return
  const target=steps.querySelector('[data-node-id="'+visibleNode(job.debug.stack,job.debug.nodeId)+'"]')
  if(!target)return
  edit.expose(target)
  target.dataset.debugPaused='true'
  if(visible())target.querySelector('.mc-head').scrollIntoView({block:'nearest'})
}
let previewJob=null,viewButton
function showStatus(job,summary){
  const preview=job?.sessionPreview&&!job.stopping&&!job.state?job:null
  if(previewJob!==preview){
    viewButton?.remove()
    previewJob=preview
    viewButton=preview&&sessionButton(preview)
    if(viewButton)status.after(viewButton)
  }
  if(!job)return setState('idle','就绪')
  if(job.stopping)return setState('running','正在停止…')
  if(job.state)return setState(job.state,job.prefix+job.message)
  if(job.checking&&!job.approval)return setState('running','正在确认运行状态，可随时停止')
  if(job.pick)return setState('running',job.pick.label)
  if(job.repair)return setState('paused','步骤失败，等待处理　'+job.shortcut)
  if(job.pauseState==='paused')return setState('paused',job.prefix+'已暂停　'+job.shortcut)
  if(job.pauseState==='pausing')return setState('running',job.prefix+(job.approval?'待确认后暂停':'将在当前操作结束后暂停')+'　'+job.shortcut)
  if(paused(job)){
    const reason=({entry:'调试开始',step:'单步完成',pause:'调试暂停',breakpoint:'命中断点'})[job.debug.reason]||'调试暂停'
    const card=steps.querySelector('[data-debug-paused]')
    const child=childStep(job,job.debug)
    const next=child?child.order+' · '+child.title:card?card.querySelector('.mc-seq').textContent+' · '+card.querySelector('strong').textContent:'下一步'
    return setState('paused',reason+' · 待执行 '+next+'　'+job.shortcut)
  }
  if(!job.approval&&job.pending==='pause')return setState('running','将在下一步前暂停　'+job.shortcut)
  setState('running',job.prefix+(summary?summary+'　'+job.shortcut:'正在启动…'))
}
function debugUpdate(data){
  const job=jobs.get(data.id)
  if(!job?.debug)return
  const changed=job.debug.state!==data.state||data.state==='paused'
  job.debug=data
  if(job.pending!=='pause'||data.state!=='running')job.pending=null
  if(job.item===active){
    edit.sidebar.debugVariables(data)
    if(changed){
      highlight(job)
      showStatus(job,job.summary)
    }
  }
  if(changed)refreshJobs(job)
}
async function debugControl(action){
  const job=running()
  if(!job?.debug||job.stopping||job.pending||job.approval)return
  const pause=action==='pause'
  if(pause?job.debug.state!=='running':!paused(job))return
  const pauseId=pause?undefined:job.debug.pauseId
  job.pending=action
  actions()
  showStatus(job,job.summary)
  try{await request('macro.debug',{id:job.id,action,pauseId})}
  catch(error){
    if(!jobs.has(job.id)||job.pending!==action||(!pause&&job.debug.pauseId!==pauseId))return
    job.pending=null
    if(job.item===active){
      actions()
      showStatus(job,job.summary)
    }
    if(!job.stopping)notify(detail(error))
  }
}
function repairStep(data,pickers){
  const {id,ticket,nodeId,stack}=data
  const job=jobs.get(id)
  if(!job||job.stopping||job.pick)return
  // A fast miss can reach the UI before the preceding replacement receipt.
  // Build the next draft only after the accepted locator is in the editor.
  if(job.repair?.applying){
    job.repair.next=data
    return
  }
  job.repair?.dispose()
  job.expanded=false
  const child=childStep(job,data)
  const owner=stack?.length?parent(stack.at(-1).macroId.split(':')[0]):job.item
  const node=owner?.steps&&findStep(owner.steps,nodeId)
  const original=JSON.stringify(node)
  const available=()=>node&&parent(owner.id)===owner&&findStep(owner.steps,nodeId)===node&&
    JSON.stringify(node)===original&&(owner===job.item||(!running(owner)&&child?.snapshot===original))
  const repair=repairPanel({
    data,uuid,pickers,tools:macroTools(),node:available()?node:null,
    path:stack?.length?[stackPath(job,stack),child?.title].filter(Boolean).join(' · '):'',
    controls:title=>loadOptions({key:'controls',title,label:'读取可用控件'}),
    async decide(action,target){
      if(job.repair!==repair||job.stopping)return
      if(target&&!available())throw new Error('原步骤已更改或正在其他任务中运行，无法覆盖。')
      repair.applying=!!target
      try{await request('macro.repair',{id,ticket,action,target:withoutNote(target)})}
      finally{
        repair.applying=false
        if(repair.next)queueMicrotask(()=>repairStep(repair.next,pickers))
      }
      if(job.repair===repair){
        repair.dispose()
        delete job.repair
      }
      // The worker may already have sent its next approval or completion.
      // Only persist the exact step the user reviewed and the host accepted.
      if(target&&available()){
        history.watch(owner)
        if(node.note)target.note=node.note
        const saved=repairs.get(owner)
        const baseline=saved?.id===id&&saved.node===node&&saved.snapshot===original?saved.original:JSON.parse(original)
        repairs.set(owner,{id,node,original:baseline,snapshot:JSON.stringify(target)})
        replaceStep(node,target)
        if(child)child.snapshot=JSON.stringify(target)
        edited(owner,true)
        if(active===owner)render()
        if(await persist())notify('已更新「'+owner.name+'」的定位。本次打开期间可从宏的「…」菜单撤销。')
      }else if(target)notify('原步骤已变更，修复仅用于本次运行。')
      if(job.item===active)showRecord()
      if(jobs.has(id))refreshJobs(job)
    }
  })
  repair.card=visibleNode(stack,nodeId)
  job.repair=repair
  if(job.item===active)showRecord()
  refreshJobs(job)
}
function showRecord(){
  const record=records.get(active)
  const job=running()||record
  permission(job)
  for(const c of steps.querySelectorAll('[data-state]'))delete c.dataset.state
  log.replaceChildren()
  log.hidden=!record?.expanded
  let summary
  if(record)for(const event of record.events.values())summary=showStep(event,false,record.debug)
  if(visible())inspect(job?.debug&&!job.state?job:null)
  edit.sidebar.debugVariables(record?.debug,!!record?.state)
  highlight(job)
  const repair=record?.repair
  if(repair&&!repair.panel.isConnected){
    const card=steps.querySelector('[data-node-id="'+repair.card+'"]')
    edit.expose(card)
    ;(card||steps).append(repair.panel)
    if(visible())repair.panel.scrollIntoView({block:'nearest'})
  }
  showStatus(job,summary)
  log.scrollTop=log.scrollHeight
}
function update(data){
  const job=byId(data.id)
  if(!job)return
  const {nodeId,step,result,ticket}=data
  if(!job.pick&&Number.isSafeInteger(step?.seq)&&step.seq>(job.taskStep||0)){
    job.taskStep=step.seq
    // Tight loops must not cause one task snapshot per macro instruction.
    const now=performance.now()
    if(!ticket&&!job.approval&&(!job.lastReport||now-job.lastReport>=250)){
      job.lastReport=now
      tasks.update(job)
    }
  }
  if(data.sessionPreview)job.sessionPreview=data.sessionPreview
  if(job.pick?.key==='locate'&&data.located)job.options='已定位 · '+data.located+'，未点击'
  if(job.pick&&Array.isArray(data[job.pick.key])){
    if(data.truncated)job.pick.warn(job.pick.key==='controls'
      ?'控件过多，无法确认唯一性。请缩小目标范围后再试。'
      :'窗口过多，无法确认目标唯一。请减少打开的窗口后再试。')
    else job.options=data[job.pick.key]
  }
  if(ticket||job.approval){
    job.approval=ticket?data:null
    job.deciding=false
    if(job.item&&job.item===active)permission(job)
    if(ticket&&job.parentId&&!job.stopping)tasks.alert(job.name)
    refreshJobs(job)
  }
  if(job.pick||job.parentId)return
  const event={nodeId,step,result,stack:data.stack,child:childStep(job,data)}
  job.current=event
  job.events.set(step.seq,event)
  // Each iteration has its own sequence number, even for the same card.
  if(job.events.size>logLimit){
    job.events.delete(job.events.keys().next().value)
    if(job.item===active)log.firstElementChild?.remove()
    job.truncated=true
  }
  if(job.item===active){
    showStack(job)
    job.summary=showStep(event,true,job.debug)
    showStatus(job,job.summary)
    log.scrollTop=log.scrollHeight
  }
}
function complete(job,error,stopped=false,{ms,returned,returnValue,timedOut}={}){
  const runs=job.parentId?background:jobs
  if(!runs.delete(job.id))return
  if(job.repair){
    if(picker?.item===job.item)stop(picker)
    job.repair.dispose()
    delete job.repair
  }
  job.approval=null
  job.stopping=false
  if(job.pick){
    picker=null
    job.resolve(error||stopped?null:job.options)
    if(error&&!stopped)job.pick.warn(error)
  }else{
    delete job.sessionPreview
    job.state=stopped?'stopped':error?'error':'success'
    tasks.finish(job)
    job.resolve()
    if(job.parentId)return refreshJobs(job)
    if(stopped||error){
      for(const event of job.events.values()){
        if(['running','approval','queued'].includes(event.step.state))event.step={...event.step,state:stopped?'stopped':'error'}
      }
    }
    job.expanded=!!job.events.size
    delete job.children
    delete job.current
    const result=returned?'已返回 '+returnValue+' · ':''
    job.message=(stopped?'已停止':error||'运行完成 · '+result+ms+' ms')+(job.truncated?' · 仅保留最近 '+logLimit+' 条记录':'')
    if(job.trigger&&error&&!stopped&&(!visible()||job.item!==active))notify(job.item.name+' · '+error)
  }
  if(job.item===active)showRecord()
  refreshJobs(job)
}
function pauseState({id,state,revision}){
  const job=byId(id)
  if(!job||job.debug||job.pick||revision<=(job.pauseRevision||0))return
  job.pauseRevision=revision
  job.pauseState=state==='running'?null:state
  // A pause can be acknowledged just after consent, before the next tool
  // event clears its one-use ticket. Never keep that stale prompt on screen.
  if(state==='paused'&&job.approval){
    job.approval=null
    job.deciding=false
    if(job.item&&job.item===active)permission(job)
  }
  if(job.item&&job.item===active)showStatus(job,job.summary)
  refreshJobs(job)
}
async function pause(job,paused){
  if(!job?.started||job.debug||job.pick||job.stopping||job.pausePending||!byId(job.id))return
  job.pausePending=true
  refreshJobs(job)
  try{await request('macro.pause',{id:job.id,paused})}
  catch(error){if(byId(job.id)&&!job.stopping)tasks.warn(detail(error))}
  finally{
    job.pausePending=false
    if(byId(job.id))refreshJobs(job)
  }
}
function stop(job){
  if(!job||job.stopping||!byId(job.id))return
  cancel([job],'macro.stop',{id:job.id})
}
function stopAll(){
  cancel(allJobs().filter(job=>!job.stopping),'macro.stopAll',{})
}
function cancel(targets,method,params){
  if(!targets.length)return
  for(const job of targets)job.stopping=true
  if(targets.includes(running()))showRecord()
  refreshJobs(...targets)
  if(!targets.some(job=>job.started))return
  request(method,params).catch(error=>{
    const remaining=targets.filter(job=>byId(job.id))
    if(!remaining.length)return
    for(const job of remaining)job.stopping=false
    if(remaining.includes(running()))showRecord()
    refreshJobs(...remaining)
    tasks.warn(detail(error))
  })
}
function startedTask(data){
  if(byId(data.id))return
  let resolve
  const done=new Promise(r=>resolve=r)
  const job={...data,traceId:byId(data.parentId)?.traceId||data.parentId,started:true,done,resolve}
  const owner=library&&parent(data.macroId?.split(':')[0])
  if(owner?.kind==='macro')job.plugins=runPlugins(owner)
  background.set(job.id,job)
  refreshJobs(job)
  if(isClosing())stop(job)
}
// The host processes requests in order. A delayed start reply is not a
// terminal event. Keep controls and approval routing until the host confirms.
async function checkStart(job){
  job.checking=true
  if(job.item===active)showRecord()
  refreshJobs(job)
  while(jobs.has(job.id)){
    try{
      const live=await request('macro.running',{id:job.id})
      if(!jobs.has(job.id))return
      job.checking=false
      if(!live)return complete(job,'未收到启动回执，已确认本次运行不在执行中。',job.stopping)
      if(job.item===active)showRecord()
      refreshJobs(job)
      return
    }catch{
      await new Promise(resolve=>setTimeout(resolve,1000))
    }
  }
}
function runPlugins(item){
  return new Set(macroToolSteps(item.steps,library.items).map(node=>node.plugin))
}
function registerRun({id,item,pick,trigger,debug}){
  let resolve
  const done=new Promise(r=>resolve=r)
  const prefix=trigger?item.name+' · '+trigger.label+' · ':debug?'调试 · ':''
  const job={id,shortcut:'Esc 停止',pick,resolve,done,item,trigger,prefix,events:new Map()}
  if(debug){
    job.debug={state:'starting'}
    job.expanded=true
  }
  if(trigger){
    job.started=true
    job.plugins=runPlugins(item)
    job.children=callSnapshot(item,parent,callTargets(item))
  }
  jobs.set(id,job)
  if(pick)picker=job
  else records.set(item,job)
  if(!trigger)dismissOverlay()
  if(item===active)showRecord()
  refreshJobs(job)
  return job
}
function startedRun({id,macroId,triggerId,revision}){
  if(byId(id))return
  const item=library&&parent(macroId)
  const trigger=enabled(item).find(t=>t.id===triggerId)
  // A start can cross a gate change in transit. Do not bind its prompts or
  // execution markers to a newer draft, or replace an active manual run.
  const block=triggerBlock()
  const blocked=block.blocked&&(!block.macroId||block.macroId===macroId)
  if(!trigger||running(item)||revision!==state.revision||blocked){
    request('macro.stop',{id}).catch(error=>notify(detail(error)))
    return
  }
  registerRun({id,item,trigger:{id:triggerId,label:describeTrigger(trigger)}})
}
function start(pick=false,item=active,debug=false,args,bindings){
  const current=running(item)
  if(isClosing()||(current&&!(pick&&current.repair&&!current.stopping))||(pick&&picker))return
  const job=registerRun({id:uuid(),item,pick,debug})
  ;(async()=>{
    if(pick?.target?.scope==='foreground'){
      await new Promise(resolve=>setTimeout(resolve,2500))
      if(job.stopping||isClosing()||active!==item)return complete(job,null,true)
    }
    if(!pick){
      if(!await persist())return complete(job,state.error)
      if(job.stopping)return complete(job,null,true)
      job.plugins=runPlugins(item)
      job.children=callSnapshot(item,parent,callTargets(item))
    }
    job.started=true
    refreshJobs(job)
    if(pick)await request('macro.'+pick.key,{id:job.id,title:pick.title,target:pick.target,runId:current?.id})
    else{
      const params={id:job.id,revision:state.revision,macroId:item?.id,args,...bindings,debug:debug||undefined,repair:true}
      await request('macro.run',params)
    }
  })().catch(error=>{
    if(!jobs.has(job.id))return
    if(job.started&&['hostTimeout','disconnected'].includes(error.code))return checkStart(job)
    complete(job,detail(error))
  })
  return job.done
}
async function loadOptions(pick){
  if(picker)return notify('请先完成当前选择。')
  const item=active
  const slot=find(':is(#macro-triggers,#macro-record,#macro-action,#macro-run-args)[open] .mt-approval')
  const message=find(':is(#macro-triggers,#macro-record,#macro-action,#macro-run-args)[open] > .mt-error')
  if(message)message.textContent=''
  if(slot)slot.append(prompt)
  try{
    const warn=message?text=>{message.textContent=text}:notify
    const result=await start({...pick,warn})
    if(item===active&&!isClosing())return result
  }finally{if(slot)status.before(prompt)}
}
async function pickWindow({precise,scope=false}={}){
  const windows=await loadOptions({key:'windows',label:'选择窗口'})
  if(!windows)return
  const options=h('div','mc-choices')
  const hint=precise===undefined?'按完整标题选择窗口。':precise?'同时带入进程名和窗口类，可继续调整匹配条件。':'同名窗口会自动带入进程名和窗口类。'
  const d=dialog('选择目标窗口',h('p','',hint),options)
  return new Promise(resolve=>{
    let selected
    d.onclose=()=>{d.onclose=null;options.replaceChildren();resolve(selected)}
    for(const {row,selector,ambiguous} of windowChoices(windows,precise)){
      const blocked=ambiguous&&precise!==undefined&&!scope
      const label=windowLabel(selector)+(blocked?'（条件重复）':'')
      const b=button('',h('span','',label),()=>{
        // A generic plugin's title picker must still return a plain string.
        selected=precise===undefined?row.title:selector
        d.close()
      },'screen')
      b.disabled=blocked
      b.title=blocked?'进程名、窗口类和标题无法区分这些窗口。请先更改标题或关闭多余窗口。':label
      options.append(b)
    }
    if(!options.children.length)options.append(h('p','','没有可用窗口'))
  })
}

async function pickControl(title,action){
  const controls=await loadOptions({key:'controls',title,label:'选择控件'})
  if(!controls)return
  const search=h('input')
  search.type='search'
  search.dataset.role='macro-control-search'
  search.placeholder='搜索名称、ID、类型或父级'
  search.ariaLabel=search.placeholder
  const options=h('div','mc-choices mc-controls')
  const titleText=action==='invoke_control'?'选择可调用的控件':action==='set_control_value'?'选择可填写的控件':'选择控件'
  const target=h('div','mc-control-target',windowLabel(title))
  target.title=windowLabel(title)
  const empty=h('p','','此窗口没有支持该操作的控件')
  const full=h('input')
  full.type='checkbox'
  full.dataset.role='macro-control-full'
  const d=dialog(titleText,target,h('label','mc-control-path',full,'使用完整控件层级'),search,options,empty)
  search.focus()
  return new Promise(resolve=>{
    let selected
    d.onclose=()=>{d.onclose=null;options.replaceChildren();resolve(selected)}
    function populate(){
      options.replaceChildren()
      for(const {selector,disabled,note,depth,path} of controlOptions(controls,action,full.checked)){
        const {name,automation_id:id,control_type:type,parent_id,parent_name}=selector
        const parent=[parent_name,parent_id].filter(Boolean).join(' · ')
        const heading=[name||id||'未命名',type].filter(Boolean).join(' · ')
        const info=[name&&id,path||parent&&'父级 '+parent].filter(Boolean).join(' · ')
        const label=h('span','',heading,info?h('small','',info):null)
        const b=button('macro-control-option',label,()=>{selected=selector;d.close()})
        b.dataset.automationId=id||''
        b.dataset.controlName=name||''
        b.title=[heading,info,note].filter(Boolean).join('\n')
        if(action==='find_control')b.style.paddingLeft=9+Math.min(depth,5)*8+'px'
        b.disabled=disabled
        if(note)b.append(h('small','',note))
        options.append(b)
      }
      empty.hidden=!!options.childElementCount
    }
    populate()
    full.onchange=()=>{populate();search.oninput()}
    search.oninput=()=>{
      const query=search.value.trim().toLowerCase()
      let count=0
      for(const b of options.children){
        b.hidden=!b.title.toLowerCase().includes(query)
        if(!b.hidden)count++
      }
      options.scrollTop=0
      empty.hidden=!!count
      empty.textContent=query?'没有匹配的控件':'没有可用控件'
    }
  })
}

function withoutNote(target){
  if(!target||!Object.hasOwn(target,'note'))return target
  const {note,...location}=target
  return location
}
export function initMacros(config){
  const {commands}=config
  uuid=config.uuid
  isClosing=config.isClosing
  const observer=new MutationObserver(syncTriggerGate)
  config.onDispose(()=>observer.disconnect())
  observer.observe(document.body,{subtree:true,attributes:true,attributeFilter:['open','inert']})
  pickers={pickWindow,stopPicker:()=>stop(picker)}
  if(navigator.platform.startsWith('Win')){
    pickers.testTarget=async target=>{
      let error
      const label=target.scope==='foreground'?'请切到目标窗口，2.5 秒后开始定位':'正在测试定位，不会点击'
      const message=await start({key:'locate',label,target:withoutNote(target),warn:text=>{error=text}})
      return error||message||'已取消定位测试'
    }
    pickers.pickControl=pickControl
    pickers.pickImage=()=>request('macro.image').catch(error=>{notify(detail(error))})
    pickers.pickFile=()=>request('macro.file').catch(error=>{notify(detail(error))})
    role('macro-record').onclick=async()=>{
      const item=active
      if(item?.kind!=='macro'||running()||!await persist())return
      if(isClosing()||active!==item||running()||find('dialog[open]'))return
      recordMacro({name:item.name,steps:item.steps,uuid,stopPicker:pickers.stopPicker,
        windows:()=>loadOptions({key:'windows',label:'选择窗口'}),
        insert(nodes,original){
          if(original){
            originals.set(item,{original,start:item.steps.length,count:nodes.length,snapshot:JSON.stringify(nodes)})
            notify('已插入整理后的步骤。本次打开期间，可从宏的「…」菜单还原。')
          }
          item.steps.push(...nodes)
          edited(item)
          edit.reveal(nodes[0])
          persist()
        }})
    }
  }
  role('macro-assist').onclick=()=>{
    const item=active
    if(item?.kind!=='macro'||running(item)||linkedSave||find('dialog[open]'))return
    const stamp=state.version,catalog=catalogVersion,record=records.get(item)
    assist({item,items:library.items,selected:edit.batch.selected(),targets:callTargets(item),uuid,
      failure:record?.state==='error'?record.message:undefined,
      current:()=>active===item&&parent(item.id)===item&&!running(item)&&!isClosing()&&!linkedSave&&
        state.version===stamp&&catalogVersion===catalog,
      commit(plan){
        plan.apply(item)
        edit.batch.clear()
        edited(item)
        const first=plan.rows[0]
        edit.reveal(first.before||first.after)
        persist()
      }})
  }
  role('macro-timeline').onclick=()=>{
    const item=active
    if(item?.kind!=='macro'||running(item)||find('dialog[open]'))return
    const initial=item.steps
    openTimeline({steps:initial,name:item.name,branches,stepTitle,apply:(_,update)=>{
      if(active!==item||item.steps!==initial||running(item)||isClosing())return false
      update()
      edited(item)
      render()
    }})
  }
  commands.bind('macro.undo',role('macro-undo'),()=>travel('undo'))
  commands.bind('macro.redo',role('macro-redo'),()=>travel('redo'))
  links=variableTools({items:()=>library.items,active:()=>active,path,save:saveLinked,
    showReferences:(name,lookup)=>globalFind.showReferences(name,lookup)})
  edit=editor({uuid,getBindings,change:()=>edited(active,false,inputGroup),render,pickers,links,expansions:history.expansions,
    extract:selection=>custom.extract(active,selection),lookupMacro:parent,openMacro:id=>{
    const target=parent(id)
    if(target?.kind==='macro')select(target,true)
  }})
  const label=(n,targets)=>n.kind==='group'?n.title:[stepTitle(n),describe(n,targets)]
  const replace=replacementTools({items:()=>library?.items??[],active:()=>visible()?active:null,
    selected:()=>edit.batch.selected(),save:saveLinked,rename:links.rename})
  finder=stepFinder({role,host:steps,expose:edit.expose,dismissOverlay,label,replace})
  globalFind=libraryFinder({role,items:()=>library?.items??[],label,replace,
    clear:()=>steps.querySelector('[data-library-current]')?.removeAttribute('data-library-current'),
    reveal(id,nodeId){
      const item=parent(id)
      if(!item)return false
      if(nodeId===undefined){
        finder.close()
        folded.delete(item.id)
        select(item,true)
        return true
      }
      if(nodeId==='$output'&&item?.action?.output){
        if(running(item)){notify('请先停止该宏再查看返回值设置。');return false}
        select(item,true)
        custom.configure(item)
        role('action-output')?.focus()
        return true
      }
      if(item?.kind!=='macro'||!findStep(item.steps,nodeId))return false
      finder.close()
      select(item,true)
      const card=steps.querySelector('[data-node-id="'+CSS.escape(nodeId)+'"]')
      if(!card)return false
      edit.expose(card)
      card.dataset.libraryCurrent='true'
      card.querySelector('.mc-head').scrollIntoView({block:'center'})
      return true
    }
  })
  custom=actionLibrary({items:()=>library.items,uuid,pickers,select,reveal:edit.reveal,
    path:item=>path(item).join(' / '),triggerName:describeTrigger,
    async snapshot(){
      if(linkedSave||!await persist())throw new Error('请先保存当前修改。')
      return state.revision
    },
    appendPackage(plan,expected,prepare=()=>plan){
      return exclusively(async()=>{
        if(expected!==state.revision)throw new Error('宏库已变化，请重新打开文件核对导入预览。')
        const {items,ticket}=await prepare()
        items.forEach(assignInputs)
        const sharedReuse=(plan.conflicts??[]).filter(c=>c.shared).map(c=>c.name)
        await stage('macro.importPackage',{items,ticket,sharedNames:plan.sharedNames,sharedReuse},()=>{
          library.items.push(...items)
          globalFind.invalidate()
          select(parent(plan.root.id),true)
        })
      })
    },
    async commit(item,apply,{affected=[],created,staleInput}={}){
      await exclusively(async()=>{
        if(running(item))throw new Error('请等当前宏停止后再操作。')
        // These reversible plans keep references to the live nodes. Snapshot
        // the draft and undo it synchronously, before yielding to the host.
        if(created)assignInputs(created)
        const undo=apply()
        let draft
        try{draft=structuredClone(library)}finally{undo()}
        await stage('macro.put',{library:draft,checkpoint:'bulk'},()=>{
          apply()
          if(created)history.record(item,{created})
          else history.synchronize(item)
          records.delete(item)
          for(const owner of affected){
            history.synchronize(owner)
            if(!running(owner))records.delete(owner)
          }
          if(staleInput)history.invalidateInputs(item,library.items,staleInput)
          globalFind.invalidate()
          render()
        })
      })
      return true
    }
  })
  registerEditorCommands(commands)
  journal=config.journal
  config.register({
    leave:leaveMacros,suspend:suspendMacros,commandState:area=>area==='editor'?macroCommandState():{},
    guardExit:guardRecordingExit,flush:flushMacros,saved:macrosSaved,
    recovery:()=>library&&({library,revision:state.revision,sharedIds}),
    async prepareDisable(){
      if(recordingActive())throw new Error('请先结束录制。')
      if(!await saveForUpdate()||!macrosSaved())throw new Error('请先保存宏库。')
    },
    security:permissions,review:reviewPlugin,checkTools,
    journalItems:()=>library?.items.filter(item=>item.kind==='macro').map(item=>({id:item.id,name:path(item).join(' / ')}))||[],
    reveal(id,nodeId){
      const item=library&&parent(id)
      if(item?.kind!=='macro'){notify('该宏已不存在。');return false}
      if(nodeId==='$output')nodeId=null
      const step=nodeId&&findStep(item.steps,nodeId)
      if(nodeId&&!step){notify('该步骤已被移除。');return false}
      select(item,true)
      if(step){
        edit.reveal(step)
        const card=steps.querySelector('[data-node-id="'+CSS.escape(nodeId)+'"]')
        card?.animate([{borderColor:'#8bdbbf',backgroundColor:'#8bdbbf20'},{borderColor:'transparent'}],{duration:1400})
      }
      return true
    }
  })
  tasks={...config.taskMessages,...macroExecutor(config.taskService,{
    consent,stopAll,permissions,journal:journal.related
  })}
  launcher=launcherPanel({items:()=>library?.items??[],active:()=>active,path,
    record:item=>running(item)||records.get(item),pause,stop,open:item=>select(item,true),
    run:(item,args,presetId)=>run(false,item,args,presetId)})
  commands.bind('launcher.toggle',role('macro-launcher'),()=>launcher.toggle())
  role('home-launcher').onclick=()=>commands.execute('launcher.toggle')
  role('macro-stop-all').onclick=stopAll
  role('macro-pause').onclick=()=>setPaused(true)
  role('macro-resume').onclick=()=>setPaused(false)
  role('macro-triggers').onclick=()=>{
    if(running()||active?.kind!=='macro')return
    const item=active
    const issue=definitionIssue(item.action)
    if(issue)return notify(issue)
    editTriggers({item,library,uuid,tools:contributions(),pickers,errors:monitoring.errors,save:async (triggers,maxRunSeconds)=>{
      if(!await persist())throw new Error(state.error)
      await exclusively(async()=>{
        await state.saveTriggers(item,triggers,maxRunSeconds,()=>{
          if(!running(item)&&records.delete(item)&&item===active)showRecord()
          globalFind.invalidate()
          libraryTree()
          triggerButtons()
          if(legacyHost&&enabled(item).length)notify(upgrade)
        })
      })
      return true
    }})
  }
  role('home-macro-new').onclick=role('macro-new').onclick=()=>create('macro')
  role('home-example').onclick=()=>{
    const calculator=macroTools().find(s=>s.plugin==='rmt-basic'&&s.server==='basic'&&s.rawName==='calculate')
    if(!calculator)return notify('未找到预装的计算工具，请在插件中检查基础工具是否启用。')
    const step=toolNode(calculator,uuid())
    step.args.expression='23 * 37'
    create('macro',null,step)
    notify('点击「运行」，在运行记录中查看结果 851。也可以修改表达式再试。')
  }
  role('macro-check-tools').onclick=()=>checkTools()
  role('macro-versions').onclick=async()=>{
    if(state.conflict)return saveDraft()
    if(!linkedSave&&await persist())showVersions(library,state.revision,restoreVersion,history.restoreImpact)
  }
  role('macro-folder').onclick=()=>create('folder')
  async function run(debug,item=active,initialArgs,presetId){
    if(linkedSave||running(item)||item?.kind!=='macro')return
    const definition=item.action
    if(state.external&&!await persist())return
    if(state.unknown||state.conflict)return notify(state.error)
    if(!hasExecutable(item.steps))return notify('请先在「'+item.name+'」中添加并启用可执行的步骤。')
    const error=validate(item.steps,callTargets(item))
    if(error){
      if(item===active)edit.reveal(error.node)
      notify(error.msg)
      return
    }
    const issue=definitionIssue(item.action)
    if(issue)return notify(issue)
    // Capture the identities seen by the argument editor before any await
    // can advance the saved revision. The host verifies them after flush.
    const inputIds=Object.fromEntries((definition?.inputs??[]).map(p=>[p.name,p.id]))
    let args=initialArgs
    if(item.action?.inputs.length&&(args===undefined||actionIssue(item.action,args))){
      if(item!==active||!visible())select(item,true)
      args=await runArgs({item,pickers,debug,initialArgs})
      if(args===null||active!==item)return
      // After filling in a partial preset the arguments belong to the user.
      presetId=undefined
    }
    if(item.action!==definition)return notify('动作定义已变化，请重新核对运行参数。')
    if(!linkedSave&&parent(item.id)===item&&!running(item))start(false,item,debug,args,{inputIds,presetId})
  }
  commands.bind('macro.run',role('macro-run'),()=>run(false))
  role('macro-run-pause').onclick=()=>pause(running(),true)
  role('macro-run-resume').onclick=()=>pause(running(),false)
  role('macro-debug').onclick=()=>run(true)
  for(const action of ['pause','continue','step','over'])role('macro-debug-'+action).onclick=()=>debugControl(action)
  commands.bind('macro.save',role('macro-save'),saveDraft)
  commands.bind('macro.stop',role('macro-stop'),()=>stop(running()))
  status.onclick=()=>{
    if(!log.childElementCount)return
    log.hidden=!log.hidden
    records.get(active).expanded=!log.hidden
    setState(status.dataset.state,status.title)
  }
  runtimeEvents.addEventListener('catalog',({detail})=>{
    catalogVersion++
    migration.catalog({rules:detail.policyMigration??[],tools:[...detail.tools,...(detail.flows??[])],plugins:pluginsByName})
    const macroSpec=spec=>scoped(spec,'macro')
    setCatalog({...detail,tools:detail.tools.map(macroSpec),flows:detail.flows.map(macroSpec)})
    globalFind.invalidate()
    edit.sidebar.catalog()
    if(library&&!running())render()
    catalogReady=true
    if(library&&state.saved&&(pendingMigration||library.items.some(i=>enabled(i).length))){
      const revision=state.revision
      request('macro.refreshPermissions',{revision}).then(data=>{
        if(state.revision===revision){
          pendingMigration=!!data.pendingMigration
          applyMonitoring(data.triggers)
        }
      }).catch(e=>{if(state.revision===revision&&state.saved)notify(detail(e))})
    }
    readyForStartup()
  })
  runtimeEvents.addEventListener('macro.shared',({detail})=>edit.sidebar.sharedVariables(detail))
  runtimeEvents.addEventListener('macro.triggers',({detail})=>{if(library)applyMonitoring(detail)})
  runtimeEvents.addEventListener('macro.started',({detail})=>startedRun(detail))
  runtimeEvents.addEventListener('macro.triggerError',({detail:{macroId,error}})=>{
    const item=library&&parent(macroId)
    notify(item?item.name+' · '+error:error)
  })
  runtimeEvents.addEventListener('macro.hotkey',({detail})=>{
    const job=jobs.get(detail.id)
    if(job)job.shortcut=detail.enabled?'Esc 停止当前 · Ctrl + Alt + End 全部急停':'全局快捷键不可用 · 返回工作台按 Esc'
  })
  runtimeEvents.addEventListener('macro.task',({detail})=>startedTask(detail))
  runtimeEvents.addEventListener('macro.pauseState',({detail})=>pauseState(detail))
  runtimeEvents.addEventListener('macro.step',({detail})=>update(detail))
  runtimeEvents.addEventListener('macro.repair',({detail})=>repairStep(detail,pickers))
  runtimeEvents.addEventListener('macro.debug',({detail})=>debugUpdate(detail))
  runtimeEvents.addEventListener('macro.done',({detail})=>{
    const job=byId(detail.id)
    if(job)complete(job,detail.error,detail.cancelled,detail)
  })
  return ()=>{
    const ready=loadLibrary()
    request('macro.shared',{op:'list'}).then(edit.sidebar.sharedVariables).catch(error=>notify(detail(error)))
    return ready
  }
}

export function activate(ctx){
  ctx.workspace.bindKeys(keymap)
  const taskMessages={
    warn:message=>ctx.commands.has('tasks.warn')?ctx.commands.execute('tasks.warn',message):ctx.notify(message),
    alert:name=>ctx.commands.has('tasks.alert')?ctx.commands.execute('tasks.alert',name):ctx.notify('「'+name+'」等待确认。')
  }
  ctx.onDispose(()=>{
    if(visible()&&edit)leaveMacros()
    migration.library(undefined)
    document.getElementById('macro-launcher')?.remove()
  })
  const load=initMacros({...ctx.workspace,onDispose:ctx.onDispose,taskService:ctx.tasks,taskMessages})
  return load()
}
