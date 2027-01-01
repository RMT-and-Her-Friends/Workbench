import {actionCatalog} from './action-catalog.js'
import * as keymap from './shortcuts.js'
import {trustPanel} from './security.js'
import {listen,features,discoverFeatures,openMacroAgent} from './bridge.js'
import {draftArchive} from './agent-draft.js'
import {archiveBinding,archiveMacro} from './agent-archive.js'
import {publishCatalog,security,sessionButton,role,find,detail,confirmAction,notify,tool,savePolicy,pluginsByName,scoped,side,openSide,sideContext,selectPanel,revealGroup,dismissOverlay} from '../../sdk/workspace.js'
import {h,icon} from '../../sdk/core.js'
import {windowLabel,windowChoices} from './window.js'
import {request,runtimeEvents,Failure} from './bridge.js'
import {macroRuns,runControls,resolveLaunch} from './runs.js'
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
import {controlOptions,validateArgs} from './fields.js'
import {previewMove} from './action-defaults.js'
import {editTriggers,triggerSettings} from './triggers.js'
import {calendarName} from './calendar.js'
import {hotkeyName} from './hotkeys.js'
import {runArgs,actionIssue,definitionIssue} from './action.js'
import {actionLibrary} from './action-library.js'
import {automationRows,runDependencies,trustIssues} from './dependencies.js'
import {showAutomations,showDependencies} from './dependency-ui.js'
import {stepHistory} from './history.js'
import {imageReplacement} from './package-resources.js'
import {imageVersions} from './image-versions.js'
import {definitionMigration,undoMigration} from './definition-migration.js'
import {pluginImpact} from './plugin-impact.js'
import {restoredItems,showVersions} from './versions.js'
import {hasExecutable,macroToolSteps} from './action-links.js'
import {macroExecutor,showOperationEvidence} from './task-provider.js'
import {recordMacro,discardRecording,recordingActive,guardRecordingExit} from './record.js'

const tree=find('.ml-tree'),canvas=find('.mc-canvas'),steps=find('.mc-steps')
const status=role('macro-status'),prompt=find('.mc-prompt'),log=find('.mc-log')
const stackBar=role('macro-debug-stack')
const visible=()=>document.body.classList.contains('macro-mode')
let uuid,edit,library,active,isClosing,tasks,journal,pickers,custom,finder,globalFind
const folded=new Set(),rowsByItem=new Map()
const history=stepHistory()
let links,linkedSave,launcher,preflight,catalogVersion=0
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
const runs=macroRuns()
const {all:allJobs,byId}=runs
const {pause,stop,stopAll}=runControls(runs,{request,changed:controlChanged,warn:error=>tasks.warn(detail(error))})
function controlChanged(...targets){
  if(targets.includes(running()))showRecord()
  refreshJobs(...targets)
}
const logLimit=256
let sharedIds={}
function getBindings(){return {shared:sharedIds,revision:state.revision}}
function assignInputs(item){
  for(const input of item.action?.inputs??[])input.id=uuid()
  // 预设身份属于目标宏。导入已换宏编号，改写预设编号会使包内调用和触发器失联。
  for(const preset of item.action?.presets??[])preset.id??=uuid()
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
  return runs.active(item)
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
  const errors=list.map(t=>monitoring.errors[t.id]||actionIssue(item.action,t.args,false,t.linkedPresetId)).filter(Boolean)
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
  role('macro-pause').title=monitoring.emergency?'暂停全部触发器，已启动的宏继续运行。急停键 '+(monitoring.stopKeys??['Ctrl+Alt+End']).join('、'):'暂停全部触发器。全局急停键不可用，请返回工作台停止。'
}
function applyMonitoring(next,refreshTree=true){
  if(!next)return
  next={errors:{},pending:[],...next}
  const prev=monitoring
  monitoring=next
  const notices=role('automation-notices')
  const rows=Object.values(next.automations??{})
  const blocked=rows.filter(row=>row.blocked&&!row.revoked).length
  notices.hidden=!rows.length
  notices.dataset.state=blocked?'blocked':'ready'
  const label=blocked?'归档受阻 · '+blocked:'自动归档 · '+rows.length
  if(notices.lastChild.textContent!==label)notices.lastChild.textContent=label
  for(const [key,problem] of Object.entries(next.controlErrors??{})){
    if(prev.controlErrors?.[key]!==problem)notify(key+' · '+problem)
  }
  if(next.pauseWriteFailed&&!prev.pauseWriteFailed)notify('暂停状态读写失败，当前保持暂停。请检查存储并重新确认。')
  triggerButtons()
  if(refreshTree&&JSON.stringify(prev)!==JSON.stringify(next))libraryTree()
  if(!find('#macro-record[open]')){
    if(!prev.paused&&next.paused)notify('已暂停全部触发器，可从标题栏恢复。')
    if(prev.paused&&!next.paused)notify('已恢复触发。')
  }
  for(const [id,error] of Object.entries(next.errors)){
    if(prev.errors[id]===error)continue
    const item=library.items.find(m=>enabled(m).some(t=>t.id===id))
    if(item&&!next.automations?.[item.id]?.blocked){notify(item.name+' · '+error);break}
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
const blockingDialogs='#macro-pop[open]:not(:has([data-role=automation-list],[data-role=operation-evidence])),#macro-record[open],#macro-timeline[open],#macro-action[open],#macro-run-args[open],#action[open] [data-role^="macro-"]'
function triggerBlock(){
  if(isClosing()||linkedSave||!state.saved||runs.picker||find(blockingDialogs))return {blocked:true}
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
    if(runs.busy){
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
  if(!keepRecord&&!running(item)&&runs.forget(item)&&item===active)showRecord()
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
    if(change.owners.some(m=>running(m)||runs.hasUnbound(m)))
      throw new Error('请等相关宏停止后再操作。')
    for(const item of change.owners)history.watch(item)
    await stage('macro.put',{library:plan.draft,renameShared:plan.renameShared,checkpoint:'bulk'},result=>{
      plan.apply()
      history.commitLinked(change,direction,library.items)
      if(plan.renameShared){
        links.moved(change,direction,result.sharedVersion)
        edit.sidebar.sharedVariables(result.shared)
      }
      for(const item of change.owners)runs.forget(item)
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
let lastMigration=null
export function checkTools(plugin){
  if(!library||!catalogReady||linkedSave)return
  find('#tool-menu:popover-open')?.hidePopover()
  const stamp=state.version,catalog=catalogVersion,tools=bindingTools()
  const plan=definitionMigration(library.items,tools,plugin)
  const {changes,issues}=plan
  const owners=new Set(changes.map(c=>c.item))
  const selected=new Set(changes.map(c=>c.index))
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
    for(const {item,node,step,where,reason,index} of rows){
      const line=h('div','',h('bdi','',labels.get(item.id)+' · '+where+' · '+node.plugin+' / '+node.rawName))
      if(rows===changes){
        const check=h('input')
        check.type='checkbox'
        check.dataset.role='macro-migrate-select'
        check.checked=true
        check.ariaLabel='迁移 '+line.textContent
        check.onchange=()=>{
          if(check.checked)selected.add(index)
          else selected.delete(index)
          apply.disabled=!selected.size
          apply.textContent='迁移已选引用（'+selected.size+'）'
        }
        line.prepend(check)
      }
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
  if(features.imageVersion&&!plugin){
    const panel=imageVersions({library,tools,labels,button,
      inventory:()=>request('macro.imageInventory',{revision:state.revision}),
      prepare:async (png,shared)=>{
        if(stale()||!state.saved)throw Error('请先保存宏库，再重新核对图片。')
        const revision=state.revision
        const prepared=await request('macro.prepareImageVersion',{revision,png,shared})
        return {...prepared,revision}
      },
      apply:(source,selected,version,linked)=>exclusively(async()=>{
        if(stale()||state.revision!==version.revision)throw Error(obsolete)
        if(runs.busy)throw Error('请等宏和异步任务停止后再更新图片。')
        const {draft,owners}=imageReplacement(library,tools,source,selected,version.path,linked)
        const changed=draft.items.filter(m=>owners.has(m.id))
        await stage('macro.put',{library:draft,checkpoint:'bulk',imageTicket:version.ticket},()=>{
          history.applyRestore(library.items,changed)
          for(const m of changed){
            const owner=parent(m.id)
            owner.steps=m.steps
            if(m.triggers)owner.triggers=m.triggers
            runs.forget(owner)
          }
          globalFind.invalidate()
          d.close()
          render()
          notify('已更新 '+selected.size+' 处图片引用。')
        })
      }).catch(error=>notify(error.detail||error.message))
    })
    if(panel)content.append(panel)
  }
  section(issues,'需手动检查，保留原样',true)
  if(evidenceAware&&plan.failures.length){
    content.append(h('p','','以下步骤可能受失败处理规则变化影响。次数和间隔保持原值。请核对原操作记录与实际目标，再决定是否继续。此预览不会改变设置或授权。'))
    section(plan.failures,'核对写入重试和结果未知时的处理',true)
  }
  section(changes,'兼容的旧定义 · 可逐项勾选',true)
  function submit(affected,build,commit,message){
    d.close()
    exclusively(async()=>{
      if(stale())throw new Error(obsolete)
      if(runs.busy)throw new Error('请等宏和异步任务停止后再迁移。')
      const draft=structuredClone(library)
      build(draft.items)
      await stage('macro.put',{library:draft,checkpoint:'bulk'},()=>{
        commit()
        for(const item of affected){
          history.synchronize(item)
          runs.forget(item)
        }
        globalFind.invalidate()
        render()
        notify(message)
      })
    }).catch(error=>notify(error.detail||error.message))
  }
  const apply=button('macro-migrate-tools','迁移已选引用（'+selected.size+'）',()=>{
    const picked=new Set(selected)
    if(!picked.size)return
    const affected=new Set(changes.filter(c=>picked.has(c.index)).map(c=>c.item))
    submit(affected,items=>definitionMigration(items,tools,plugin).apply(picked),()=>{
      lastMigration=plan.apply(picked)
    },'已迁移 '+picked.size+' 处引用。在本窗口重新打开「核对宏工具」可撤销最近一次迁移。')
  })
  const actions=h('div','ma-buttons',button('','关闭',()=>d.close()),changes.length?apply:null)
  if(lastMigration&&!plugin){
    const saved=lastMigration
    const undo=undoMigration(library.items,saved)
    const count=undo.changes.length
    const details=h('details','mp-section',h('summary','','撤销本窗口上次迁移 · 可恢复 '+count+' 处，冲突 '+undo.conflicts.length+' 处'))
    for(const {item,record} of undo.changes)
      details.append(h('p','',labels.get(item.id)+' · '+record.where+' · '+record.tool))
    if(undo.conflicts.length){
      details.open=true
      details.append(h('p','','以下引用已变动或移除。可保留这些修改并仅撤销其余引用，或关闭此窗口后先自行处理冲突。'))
      for(const record of undo.conflicts)
        details.append(h('p','',(labels.get(record.owner)??record.owner)+' · '+record.where+' · '+record.tool))
    }
    if(count)details.append(button('macro-migrate-undo','仅撤销未冲突的 '+count+' 处',()=>{
      const affected=new Set(undo.changes.map(c=>c.item))
      submit(affected,items=>undoMigration(items,saved).apply(),()=>{
        undo.apply()
        lastMigration=undo.conflicts.length?undo.conflicts:null
      },'已撤销 '+count+' 处定义迁移，其他修改已保留。')
    }))
    content.append(details)
  }
  content.append(actions)
}
function moveItem(item,target,choices,dest){
  const source=library,version=state.version
  function plan(){
    if(library!==source||state.version!==version)throw Error('宏库已变化，请重新选择移动目标。')
    const {draft,changes}=previewMove(source,item,target,contributions().filter(s=>!s.blocked),validateArgs)
    const rewritten=draft.items.filter((m,i)=>m.steps!==source.items[i].steps)
    const lost=history.restoreImpact(source.items,rewritten)
    if(lost.length)changes.push('以下宏的部分编辑撤销记录将失效：'+lost.map(m=>m.name).join('、'))
    return {draft,changes,rewritten,stamp:JSON.stringify([changes,rewritten])}
  }
  const before=plan()
  const apply=()=>exclusively(async()=>{
    const next=plan()
    if(next.stamp!==before.stamp)throw Error('继承值或调用关系已变化，请重新预览。')
    if(next.rewritten.some(m=>running(parent(m.id))||runs.hasUnbound(parent(m.id))))
      throw Error('请先结束需要改写参数的宏。')
    await stage('macro.put',{library:next.draft,checkpoint:'bulk'},()=>{
      history.applyRestore(source.items,next.rewritten)
      for(const m of next.rewritten){
        const owner=parent(m.id)
        owner.steps=m.steps
        runs.forget(owner)
      }
      item.parent=target
      globalFind.invalidate()
      dest.close()
      select(active)
    })
  }).catch(error=>notify(error.detail||error.message))
  if(!before.changes.length)return apply()
  choices.replaceChildren(h('strong','','移动至 '+(target?path(parent(target)).join(' / '):'宏库根目录')),
    ...before.changes.map(line=>h('p','',line)),
    button('macro-move-confirm','确认移动并保存',apply))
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
    if(runs.busy)throw new Error('请等宏和异步任务结束后再恢复。')
    await stage('macro.restore',params,result=>{
      if(result.item){
        const current=new Map(library.items.map((m,index)=>[m.id,index]))
        history.applyRestore(library.items,restoredItems(result,current))
        for(const item of [result.item,...result.also]){
          const i=current.get(item.id)
          if(i===undefined)library.items.push(item)
          else if(item===result.item&&!result.unchanged){
            runs.forget(library.items[i])
            library.items[i]=item
          }else if(item!==result.item)library.items[i].triggers=item.triggers
        }
      }else{
        history.clear()
        lastMigration=null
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
    running(item)||runs.hasUnbound(item))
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
  if(runs.busy||linkedSave)throw new Error('有宏任务、选择操作或保存正在进行，请结束后重试。')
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
  if(runs.busy){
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
  for(const b of steps.querySelectorAll('[data-role=macro-breakpoint]')){
    b.hidden=!features.debug
    b.disabled=busy||!features.debug
  }
  find('.mc-title').inert=busy
  for(const name of ['macro-new','macro-agent','macro-settings','macro-folder','macro-import','macro-launcher','home-macro-new'])role(name).disabled=!library
  role('home-launcher').hidden=!library?.items.some(item=>item.kind==='macro')
  role('home-example').hidden=!role('home-launcher').hidden
  role('home-example').disabled=!library||!catalogReady
  role('macro-export-all').disabled=!library?.items.length
  role('macro-run').hidden=busy||!current
  role('macro-debug').hidden=busy||!current||!features.debug
  role('macro-record').hidden=busy||!current||!features.recording
  role('macro-assist').hidden=role('macro-timeline').hidden=busy||!current
  role('macro-timeline').disabled=!current||!active.steps.length
  role('macro-run').disabled=role('macro-debug').disabled=busy||!current||!hasExecutable(active.steps)
  role('macro-save').hidden=!!run?.debug
  const ordinary=features.pause&&run&&!run.pick&&!run.debug&&!run.repair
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
let catalogReady=false,workspaceSignal,evidenceAware=false
function readyForStartup(){
  role('macro-check-tools').disabled=!library||!catalogReady
  role('home-example').disabled=!library||!catalogReady
  syncTriggerGate()
}
async function loadLibrary(){
  tree.replaceChildren(h('p','','正在读取宏库…'))
  role('macro-versions').disabled=true
  actions()
  try{
    const loaded=await request('macro.open')
    if(loaded.referenceVersion!==2)throw new Error('请升级工作台主程序后再编辑宏库。')
    evidenceAware=loaded.failurePolicyVersion===2
    const instances=await request('macro.instances')
    if(workspaceSignal.aborted)return
    if(loaded.accessWarning)notify(loaded.accessWarning)
    sharedIds=loaded.sharedIds??{}
    lastMigration=null
    library=loaded.library
    if(loaded.recoverable)notify('未找到当前宏库，可从「历史版本与回收站」找回。')
    state.open(loaded.revision)
    for(const {start,approval,debug,pause} of instances){
      if(byId(start.id))continue
      const item=parent(start.macroId)
      if(!runs.canAttach(start,item,loaded.revision)){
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
    if(!workspaceSignal.aborted)tree.replaceChildren(h('p','',detail(error)),button('','重新读取',loadLibrary,'reload'))
  }finally{
    if(!workspaceSignal.aborted){
      migration.library(()=>library?.items)
      role('macro-versions').disabled=false
    }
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
  if(runs.picker&&runs.picker.item===active)stop(runs.picker)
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
    if(!running(item))add('macro-dependencies','检查依赖','check',()=>preflight(item,true))
    add('macro-find','查找步骤 (Ctrl+F)','search',()=>{select(item,true);finder.open()})
    add('macro-journal','查看日志','journal',()=>{select(item,true);journal.forItem(item.id)})
    if(item.action||refs.count)add('macro-references','查看引用 · '+refs.count,'search',refs.show)
    if(running(item))return
    add('macro-action','自定义动作…','layers',()=>{select(item,true);custom.configure(item)})
    if(item.steps.length)add('macro-extract','封装步骤…','macro',()=>{select(item,true);custom.extract(item)})
    if(features.exportAction&&item.action)add('macro-export','导出自定义动作…','download',()=>custom.exportBundle(item))
  }
  if(features.exportPackage)add('macro-export-package','导出'+name+'包…','upload',()=>custom.exportPackage(item))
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
        try{moveItem(item,f?.id??null,choices,dest)}
        catch(error){notify(error.message)}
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
  const list=runs.attached()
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
  all.hidden=!runs.busy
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
  const phase=({try:'尝试',catch:'捕获异常',finally:'最终执行',retry:'重试',ignore:'忽略失败',continueOnUnknown:'结果未知时继续'})[step.name]
  const label=nodeId==='$output'?'返回动作结果':call&&name!==step.output?name+' · '+step.output:phase?name+' · '+phase:name
  const title=nested?[...stack.map(frame=>frame.name),label].join(' › '):label
  const text=({approval:'等待授权',running:'执行中',success:'已完成',denied:'已拒绝',error:'失败',stopped:'已停止',ignored:'已忽略',unresolved:'待核对'})[step.state]||'准备执行'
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
  const job=runs.editor(data.id)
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
    if(!runs.current(job)||job.pending!==action||(!pause&&job.debug.pauseId!==pauseId))return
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
  const job=runs.editor(id)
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
      if(runs.current(job))refreshJobs(job)
    }
  })
  repair.card=visibleNode(stack,nodeId)
  job.repair=repair
  if(job.item===active)showRecord()
  refreshJobs(job)
}
function showRecord(){
  const record=runs.record(active)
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
    if(ticket&&job.unbound&&!job.stopping)tasks.alert(job.name)
    refreshJobs(job)
  }
  if(job.pick||job.unbound)return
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
function complete(job,error,stopped=false,{ms,returned,returnValue,outcome}={}){
  if(!runs.settle(job,error,stopped,outcome))return
  if(job.repair){
    if(runs.picker?.item===job.item)stop(runs.picker)
    job.repair.dispose()
    delete job.repair
  }
  if(job.pick){
    if(error&&!stopped)job.pick.warn(error)
  }else{
    tasks.finish(job)
    if(job.unbound)return refreshJobs(job)
    job.expanded=!!job.events.size
    const result=[stopped?'已停止':error||(job.state==='success'?'运行完成':'流程结束')]
    if(outcome?.unresolvedEffects>0)result.push(outcome.unresolvedEffects+' 项操作效果待核对')
    if(outcome?.ignoredFailures>0)result.push('已忽略 '+outcome.ignoredFailures+' 项普通失败')
    if(returned)result.push('已返回 '+returnValue)
    if(Number.isFinite(ms))result.push(ms+' ms')
    job.message=result.join(' · ')+(job.truncated?' · 仅保留最近 '+logLimit+' 条记录':'')
    if(job.trigger&&(error||outcome?.unresolvedEffects>0)&&!stopped&&(!visible()||job.item!==active))notify(job.item.name+' · '+job.message)
  }
  if(job.item===active)showRecord()
  refreshJobs(job)
}
function pauseState(data){
  const job=runs.updatePause(data)
  if(!job)return
  if(job.item&&job.item===active){
    if(data.state==='paused')permission(job)
    showStatus(job,job.summary)
  }
  refreshJobs(job)
}
function startedTask(data){
  const job=runs.background(data)
  if(!job)return
  const owner=library&&parent(data.macroId?.split(':')[0])
  if(owner?.kind==='macro')job.plugins=runPlugins(owner)
  refreshJobs(job)
  if(isClosing())stop(job)
}
function checkStart(job){
  return resolveLaunch(job,{current:runs.current,signal:workspaceSignal,changed:controlChanged,complete,
    lookup:id=>tasks.resolveStart(id,key=>request('macro.running',{id:key}))})
}
function runPlugins(item){
  return new Set(macroToolSteps(item.steps,library.items).map(node=>node.plugin))
}
function registerRun({id,item,pick,trigger,debug}){
  const job=runs.register({id,item,pick,trigger,debug})
  if(trigger){
    job.started=true
    job.plugins=runPlugins(item)
    job.children=callSnapshot(item,parent,callTargets(item))
  }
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
  if(isClosing()||(current&&!(pick&&current.repair&&!current.stopping))||(pick&&runs.picker))return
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
      const params={id:job.id,revision:state.revision,macroId:item?.id,args,...bindings,debug:debug||undefined,repair:features.repair||undefined}
      await request('macro.run',params)
    }
  })().catch(error=>{
    if(!runs.current(job))return
    if(job.started&&['writeUnknown','hostTimeout','disconnected'].includes(error.code))return checkStart(job)
    complete(job,detail(error))
  })
  return job.done
}
async function loadOptions(pick){
  if(runs.picker)return notify('请先完成当前选择。')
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
  workspaceSignal=config.signal
  const observer=new MutationObserver(syncTriggerGate)
  config.onDispose(()=>observer.disconnect())
  observer.observe(document.body,{subtree:true,attributes:true,attributeFilter:['open','inert']})
  role('macro-versions').hidden=!features.versions
  role('macro-import').hidden=!features.importPackage
  role('macro-export-all').hidden=!features.exportPackage
  pickers={stopPicker:()=>stop(runs.picker)}
  if(features.windowPicker)pickers.pickWindow=pickWindow
  if(features.locate)pickers.testTarget=async target=>{
    let error
    const label=target.scope==='foreground'?'请切到目标窗口，2.5 秒后开始定位':'正在测试定位，不会点击'
    const message=await start({key:'locate',label,target:withoutNote(target),warn:text=>{error=text}})
    return error||message||'已取消定位测试'
  }
  if(features.controlPicker)pickers.pickControl=pickControl
  if(features.imagePicker)pickers.pickImage=()=>request('macro.image').catch(error=>{notify(detail(error))})
  if(features.filePicker)pickers.pickFile=()=>request('macro.file').catch(error=>{notify(detail(error))})
  if(features.recording)role('macro-record').onclick=async()=>{
    const item=active
    if(item?.kind!=='macro'||running()||!await persist())return
    if(isClosing()||active!==item||running()||find('dialog[open]'))return
    recordMacro({name:item.name,uuid,stopPicker:pickers.stopPicker,
      reviewTarget(){
        const version=state.version,toolsVersion=catalogVersion,steps=item.steps
        return {steps,refresh:()=>catalog(true),current:()=>parent(item.id)===item&&active===item&&steps===item.steps&&
          version===state.version&&toolsVersion===catalogVersion&&catalogReady&&!running(item)&&!isClosing()&&!linkedSave}
      },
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
  role('macro-assist').onclick=()=>{
    const item=active
    if(item?.kind!=='macro'||running(item)||linkedSave||find('dialog[open]'))return
    const stamp=state.version,catalog=catalogVersion,record=runs.record(item)
    assist({item,items:library.items,selected:edit.batch.selected(),targets:callTargets(item),uuid,
      revision(){
        if(!state.saved)throw Error('当前修改尚未保存，请先核对保存状态。')
        return state.revision
      },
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
  edit=editor({uuid,getBindings,current:()=>({library,item:active}),change:()=>edited(active,false,inputGroup),render,pickers,links,expansions:history.expansions,evidenceAware:()=>evidenceAware,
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
  function reveal(id,nodeId){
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
  // Publishing a catalog starts an asynchronous join with the macro service.
  // A repeated revision may already be in flight, even if publishCatalog is a no-op.
  let pendingCatalog,currentInventory
  async function catalog(refresh=false){
    if(refresh){
      const snapshot=await request('tools.catalog')
      if(snapshot.toolsReady===false)throw Error('工具目录正在刷新，请稍后复检。')
      publishCatalog(snapshot)
    }
    // A failed action lookup does not advance the host catalog revision.
    if(catalogReady&&currentInventory?.unverified)pendingCatalog=updateCatalog(currentInventory)
    while(!catalogReady&&pendingCatalog){
      const current=pendingCatalog
      await current
      if(current===pendingCatalog)break
    }
    if(!catalogReady||!currentInventory||refresh&&currentInventory.unverified)
      throw Error('工具目录尚未就绪，请稍后复检。')
    return {tools:bindingTools(),inventory:currentInventory}
  }
  const diagnostics={catalog,permissions}
  custom=actionLibrary({diagnostics,items:()=>library.items,settings:()=>library.settings,uuid,pickers,select,reveal:edit.reveal,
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
          runs.forget(item)
          for(const owner of affected){
            history.synchronize(owner)
            if(!running(owner))runs.forget(owner)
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
    reveal
  })
  function reviewOperation(record,step){
    if(isClosing()||workspaceSignal.aborted)return
    if(find('dialog[open]'))return notify('请先关闭当前对话框，再核对操作。')
    return showOperationEvidence(record,{request,dialog,button,reveal,owner:id=>library&&parent(id),step,openMacroAgent})
  }
  const recent=role('operation-recent')
  recent.hidden=!features.recentOperations
  if(features.recentOperations)recent.onclick=()=>reviewOperation()
  tasks={...config.taskMessages,...macroExecutor(config.taskService,{
    consent,stopAll,permissions,journal:journal.related,operation:features.operationEvidence&&reviewOperation,
    interrupted(id){
      const job=byId(id)
      if(job)complete(job,'宏服务已断开，本次运行中断。')
    }
  })}
  launcher=launcherPanel({items:()=>library?.items??[],active:()=>active,path,
    record:item=>running(item)||runs.record(item),pause,stop,open:item=>select(item,true),
    run:(item,args,presetId)=>run(false,item,args,presetId)})
  commands.bind('launcher.toggle',role('macro-launcher'),()=>launcher.toggle())
  role('home-launcher').onclick=()=>commands.execute('launcher.toggle')
  role('macro-stop-all').onclick=stopAll
  role('macro-pause').onclick=()=>setPaused(true)
  role('macro-resume').onclick=()=>setPaused(false)
  role('automation-notices').onclick=()=>{
    const rows=automationRows(library.items,monitoring.automations)
    if(!rows.length)return
    const revision=state.revision,labels=libraryLabels()
    showAutomations(rows,{labels,reveal,
      recheck(macroId){
        if(!reveal(macroId))return
        if(running())return notify('请先停止该宏，再核对触发器。')
        role('macro-triggers').click()
      },
      revoke:features.editTrust&&(({macroId,grantId})=>confirmAction({
        title:'撤销自动归档授权？',description:'「'+labels.get(macroId)+'」将无法按原授权自动归档。宏信任、手动权限和运行记录保持不变。',
        action:'automation-revoke-confirm',label:'撤销自动授权',
        async accept(){
          if(state.revision!==revision||monitoring.automations?.[macroId]?.grantId!==grantId)
            return notify('自动归档范围已变化，请重新核对。')
          try{
            const result=await request('macro.permission',{op:'revokeAutomation',revision,macroId,grantId})
            if(state.revision===revision)applyMonitoring(result.triggers)
            notify('已撤销这项自动归档授权。')
          }catch(error){notify(detail(error))}
        }
      }))
    })
  }
  role('macro-settings').onclick=()=>triggerSettings({
    library,monitoring,describeTrigger,path,dialog,tools:macroTools(),
    edit:item=>{
      select(item,true)
      role('macro-triggers').click()
    },
    save:async (source,settings,limits,draft)=>exclusively(async()=>{
      if(library!==source)throw new Error('宏库已变化，请重新打开设置。')
      const items=draft.items.map((item,i)=>limits.has(source.items[i])?{...item,maxInstances:limits.get(source.items[i])}:item)
      await stage('macro.put',{library:{...source,settings,items}},()=>{
        source.settings=settings
        for(const [i,item] of source.items.entries()){
          if(items[i].actionDefaults)item.actionDefaults=items[i].actionDefaults
          if(items[i].steps!==item.steps)item.steps=items[i].steps
        }
        for(const [item,n] of limits){
          if(n===undefined)delete item.maxInstances
          else item.maxInstances=n
        }
        render()
        libraryTree()
        triggerButtons()
      })
    })
  })
  role('macro-triggers').onclick=()=>{
    if(running()||active?.kind!=='macro')return
    const item=active
    const issue=definitionIssue(item.action)
    if(issue)return notify(issue)
    editTriggers({item,library,uuid,tools:contributions(),pickers,errors:monitoring.errors,automation:monitoring.automations?.[item.id],
      revision:async()=>{
        if(!await persist())throw new Failure('unsaved',state.error)
        return state.revision
      },
      save:({triggers,maxRunSeconds,maxInstances,revision,ticket})=>exclusively(async()=>{
        if(state.revision!==revision)throw new Failure('changed','宏库已变化，请重新核对触发器。')
        let automationTicket
        if(ticket){
          const result=await request('macro.commitAutomation',{ticket})
          automationTicket=result.automationTicket
          if(!automationTicket||state.revision!==revision||!state.saved)
            throw new Failure('changed','授权或宏库已变化，请重新核对触发器。')
        }
        await state.saveTriggers(item,triggers,maxRunSeconds,()=>{
          if(!running(item)&&runs.forget(item)&&item===active)showRecord()
          globalFind.invalidate()
          libraryTree()
          triggerButtons()
          if(legacyHost&&enabled(item).length)notify(upgrade)
        },maxInstances,automationTicket)
      })
    })
  }
  role('home-macro-new').onclick=role('macro-new').onclick=()=>create('macro')
  role('macro-agent').onclick=async()=>{
    const api=await openMacroAgent()
    if(isClosing()||workspaceSignal.aborted||find('dialog[open]'))return
    if(!api)return notify('请核对内置 Agent 的启用状态和服务绑定。')
    draftArchive({api,catalog,save:(draft,previous)=>exclusively(async()=>{
      const {spec}=archiveBinding(await catalog(true),previous)
      const item=archiveMacro(draft,spec,{uuid,toolNode,calendar:features.calendar})
      if(siblings(null).some(m=>m.name===item.name))throw Error('宏库根目录已有同名项，请另取名称。')
      // Leave Agent suggestions out of authored. Trust requires a separate decision.
      await stage('macro.put',{library:{...library,items:[...library.items,item]}},()=>{
        library.items.push(item)
        globalFind.invalidate()
        select(item,true)
      })
    })})
  }
  role('home-example').onclick=()=>{
    const calculator=macroTools().find(s=>s.plugin==='rmt-basic'&&s.server==='basic'&&s.rawName==='calculate')
    if(!calculator)return notify('未找到预装的计算工具，请在插件中检查基础工具是否启用。')
    const step=toolNode(calculator,uuid())
    step.args.expression='23 * 37'
    create('macro',null,step)
    notify('点击「运行」，在运行记录中查看结果 851。也可以修改表达式再试。')
  }
  role('macro-check-tools').onclick=()=>checkTools()
  if(features.versions)role('macro-versions').onclick=async()=>{
    if(state.conflict)return saveDraft()
    if(!linkedSave&&await persist())showVersions(library,state.revision,restoreVersion,history.restoreImpact)
  }
  role('macro-folder').onclick=()=>create('folder')
  async function checkDependencies(item,refresh){
    const version=state.version
    const {tools,inventory}=await catalog(refresh)
    const {issues,calls}=runDependencies(library.items,item,tools,inventory)
    if(calls.length){
      if(!await persist())throw Error(state.error||'请先保存当前修改。')
      const revision=state.revision
      const {rows}=await request('macro.permissions',{revision})
      if(revision!==state.revision||!state.saved)throw Error('宏库已变化，请重新检查。')
      issues.push(...trustIssues(calls,rows))
    }
    if(version!==state.version||parent(item.id)!==item||!catalogReady||inventory!==currentInventory)
      throw Error('宏库或工具目录已变化，请重新检查。')
    return issues
  }
  preflight=async(item,checkOnly)=>{
    const selected=active
    try{
      const issues=await checkDependencies(item,checkOnly)
      if(active!==selected||linkedSave||running(item)||isClosing()||find('#macro-pop[open]'))return false
      if(!issues.length){
        if(checkOnly)notify('「'+item.name+'」的依赖检查已通过。未运行宏。')
        return true
      }
      showDependencies(issues,{permissions,reveal,checkTools,openMacroAgent,
        reviewStep:features.stepOperations&&(step=>reviewOperation(null,step)),
        labels:libraryLabels(),recheck:()=>checkDependencies(item,true)})
    }catch(error){notify(error.detail||error.message||detail(error))}
    return false
  }
  async function run(debug,item=active,initialArgs,presetId){
    if(linkedSave||running(item)||item?.kind!=='macro')return
    const definition=item.action
    if(state.external&&!await persist())return
    if(state.unknown||state.conflict)return notify(state.error)
    if(!hasExecutable(item.steps))return notify('请先在「'+item.name+'」中添加并启用可执行的步骤。')
    if(!await preflight(item,false))return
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
  if(features.pause)role('macro-run-pause').onclick=()=>pause(running(),true)
  if(features.pause)role('macro-run-resume').onclick=()=>pause(running(),false)
  if(features.debug)role('macro-debug').onclick=()=>run(true)
  for(const action of ['pause','continue','step','over'])role('macro-debug-'+action).onclick=()=>debugControl(action)
  commands.bind('macro.save',role('macro-save'),saveDraft)
  commands.bind('macro.stop',role('macro-stop'),()=>stop(running()))
  status.onclick=()=>{
    if(!log.childElementCount)return
    log.hidden=!log.hidden
    runs.record(active).expanded=!log.hidden
    setState(status.dataset.state,status.title)
  }
  runtimeEvents.addEventListener('catalog',({detail})=>{pendingCatalog=updateCatalog(detail)})
  async function updateCatalog(snapshot){
    const version=++catalogVersion
    openMacroAgent().then(api=>{
      if(version===catalogVersion&&!workspaceSignal.aborted)role('macro-agent').hidden=!api
    })
    catalogReady=false
    let bindings=[],unverified=false
    try{
      if(features.catalog)bindings=await request('macro.catalog',{})
    }catch(error){
      unverified=true
      if(version===catalogVersion&&!workspaceSignal.aborted)notify('无法核对工具定义。'+detail(error))
    }
    if(workspaceSignal.aborted||version!==catalogVersion)return
    const detailCatalog={...snapshot,...actionCatalog(snapshot.tools,bindings)}
    const source=config.toolSources.automation
    migration.catalog({source,rules:snapshot.policyMigration??[],tools:[...detailCatalog.tools,...detailCatalog.flows],plugins:pluginsByName})
    const macroSpec=spec=>scoped(spec,source)
    setCatalog({...detailCatalog,targets:features.targets,tools:detailCatalog.tools.map(macroSpec),flows:detailCatalog.flows.map(macroSpec)})
    globalFind.invalidate()
    edit.sidebar.catalog()
    if(library&&!running())render()
    currentInventory={...snapshot,unverified}
    catalogReady=true
    if(features.refreshTrust&&library&&state.saved&&library.items.some(i=>enabled(i).length)){
      const revision=state.revision
      request('macro.refreshPermissions',{revision}).then(data=>{
        if(state.revision===revision){
          applyMonitoring(data.triggers)
        }
      }).catch(e=>{if(state.revision===revision&&state.saved)notify(detail(e))})
    }
    readyForStartup()
  }
  runtimeEvents.addEventListener('macro.shared',({detail})=>edit.sidebar.sharedVariables(detail))
  runtimeEvents.addEventListener('macro.triggers',({detail})=>{if(library)applyMonitoring(detail)})
  runtimeEvents.addEventListener('macro.started',({detail})=>startedRun(detail))
  runtimeEvents.addEventListener('macro.triggerError',({detail:{macroId,error}})=>{
    const item=library&&parent(macroId)
    notify(item?item.name+' · '+error:error)
  })
  runtimeEvents.addEventListener('macro.hotkey',({detail})=>{
    const job=runs.editor(detail.id)
    if(job&&!detail.enabled)notify('全局急停键不可用，请通过运行面板的停止按钮结束本次运行。')
    if(job)job.shortcut=detail.enabled?'Esc 停止当前 · 全部急停 '+(detail.stopKeys??['Ctrl+Alt+End']).join('、'):'全局快捷键不可用 · 返回工作台按 Esc'
  })
  runtimeEvents.addEventListener('macro.task',({detail})=>startedTask(detail))
  runtimeEvents.addEventListener('macro.pauseState',({detail})=>pauseState(detail))
  runtimeEvents.addEventListener('macro.step',({detail})=>update(detail))
  if(features.repair)runtimeEvents.addEventListener('macro.repair',({detail})=>repairStep(detail,pickers))
  if(features.debug)runtimeEvents.addEventListener('macro.debug',({detail})=>debugUpdate(detail))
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

export async function activate(ctx){
  const toolSources=await discoverFeatures(ctx.platform)
  ctx.signal.throwIfAborted()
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
  const load=initMacros({...ctx.workspace,signal:ctx.signal,onDispose:ctx.onDispose,taskService:ctx.tasks,taskMessages,toolSources})
  tree.replaceChildren(h('p','','正在加载工具…'))
  ctx.workspace.initialize(load,{tools:true})
}
