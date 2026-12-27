import {h,icon} from '../dom.js'
import {role,notify} from '../ai/controls.js'
import {button} from './steps.js'

const labels={running:'运行中',checking:'确认运行状态中',approval:'待确认',pausing:'暂停中',paused:'已暂停',stopping:'停止中',success:'已完成',error:'失败',stopped:'已停止'}
const historyLimit=50
function stateOf(job){
  if(job.stopping)return 'stopping'
  if(job.approval)return 'approval'
  if(job.checking)return 'checking'
  return job.repair||job.debug?.state==='paused'?'paused':job.pauseState||'running'
}
function describe(job){
  const {id,parentId,parentName,detached,saveAs}=job
  const name=job.item?.name??job.name
  const kind=parentId?(detached?'独立子任务':'跟随父任务'):
    job.debug?'调试':job.trigger?'触发 · '+job.trigger.label:'手动运行'
  return {id,name,kind,parentId,parentName,detached,saveAs,traceId:job.traceId||id}
}
function row({id,name,kind,parentId,parentName,detached,saveAs},state){
  const heading=h('div','task-heading',h('strong','',name),saveAs?h('span','task-output',saveAs):null,
    h('span','task-kind',kind),h('span','task-state',labels[state]))
  const code=h('code','',id),info=h('div','task-id','ID',code)
  const el=h('div','task-row',heading,info)
  el.dataset.taskId=id
  el.dataset.state=state
  if(parentId){
    el.dataset.parentId=parentId
    el.dataset.detached=String(detached)
    const copy=h('button','task-copy',icon('copy'))
    copy.title=copy.ariaLabel='复制任务 ID'
    copy.onclick=async()=>{
      try{
        await navigator.clipboard.writeText(id)
        copy.replaceChildren(icon('check'))
        setTimeout(()=>copy.replaceChildren(icon('copy')),1400)
      }catch{
        window.getSelection().selectAllChildren(code)
        copy.replaceChildren('按 Ctrl+C 复制')
      }
    }
    const parent=h('span','','父任务 · '+parentName+' #'+parentId.slice(0,8))
    parent.title=parentName+' · '+parentId
    info.append(copy,parent)
  }
  return el
}
function finishedRow(record,openLog){
  const el=row(record,record.state)
  if(record.timedOut)el.querySelector('.task-state').textContent='运行超时'
  const elapsed=record.ms!=null?' · '+record.ms+' ms':''
  el.firstChild.append(h('small','',record.time+elapsed),button('task-journal','日志',()=>openLog(record.traceId),'journal'))
  if(record.result)el.append(h('pre','',record.result))
  return el
}

export function taskPanel({allJobs,pause,stop,stopAll,consent,journal}){
  const open=role('macro-tasks'),panel=role('macro-task-panel')
  const summary=panel.querySelector('[role=status]'),warning=panel.querySelector('[role=alert]')
  const active=panel.querySelector('.task-active'),history=panel.querySelector('.task-history')
  const all=role('macro-stop-all'),stopButton=role('task-stop-all')
  const recent=[],rows=new Map()
  const openLog=id=>{panel.close();journal(id)}
  // Leave other approvals and their keyboard focus intact when a run changes.
  function render(job){
    const old=rows.get(job.id)
    if(job.state||job.pick){
      old?.remove()
      rows.delete(job.id)
      return
    }
    const state=stateOf(job),el=row(describe(job),state)
    if(!job.debug&&!job.repair){
      const resume=!!job.pauseState
      const toggle=button(resume?'task-resume':'task-pause',resume?'继续':'暂停',()=>pause(job,!resume),resume?'play':'pause')
      toggle.title=resume?'继续运行或撤回暂停请求':'只暂停本任务。正在执行的工具将先完成当前调用，最长运行时间继续计时。'
      toggle.disabled=!job.started||!!job.stopping||!!job.pausePending
      el.firstChild.append(toggle)
    }
    const cancel=button('task-stop','停止',()=>stop(job),'stop')
    cancel.disabled=job.stopping
    el.firstChild.append(cancel)
    if(state==='approval')el.append(h('div','task-prompt',...consent(job,'task')))
    if(old)old.replaceWith(el)
    else active.append(el)
    rows.set(job.id,el)
  }
  function update(...changed){
    const jobs=allJobs(),list=jobs.filter(job=>!job.pick)
    const waiting=list.filter(job=>job.approval&&!job.stopping&&!job.deciding).length
    open.classList.toggle('task-waiting',waiting>0)
    open.lastChild.textContent=waiting?'任务待确认 · '+waiting:list.length?'任务 · '+list.length:'任务'
    all.hidden=!jobs.length
    all.disabled=jobs.every(job=>job.stopping)
    if(!panel.open)return
    stopButton.disabled=list.every(job=>job.stopping)
    summary.textContent=list.length+' 项进行中'+(waiting?' · '+waiting+' 项待确认':'')
    for(const job of changed)render(job)
  }
  // Retain only a result summary, never the run's library, step log or permissions.
  function finish(job,{error,ms,returned,returnValue,timedOut}){
    const result=job.state==='error'?error:returned?'返回值　'+returnValue:''
    const record={...describe(job),state:job.state,result,ms,timedOut,time:new Date().toLocaleTimeString('zh-CN')}
    recent.unshift(record)
    if(recent.length>historyLimit)recent.pop()
    if(!panel.open)return
    history.parentElement.hidden=false
    history.prepend(finishedRow(record,openLog))
    if(history.childElementCount>historyLimit)history.lastElementChild.remove()
  }
  open.onclick=()=>{
    warning.textContent=''
    rows.clear()
    active.replaceChildren()
    history.parentElement.hidden=!recent.length
    history.replaceChildren(...recent.map(record=>finishedRow(record,openLog)))
    panel.showModal()
    update(...allJobs())
    panel.querySelector('.task-list').scrollTop=0
  }
  panel.onclose=()=>{
    if(panel.open)return
    rows.clear()
    active.replaceChildren()
    history.replaceChildren()
  }
  stopButton.onclick=stopAll
  function warn(message){
    if(panel.open)warning.textContent=message
    else notify(message)
  }
  function alert(job){
    if(!panel.open)notify('「'+job.name+'」等待确认，请打开标题栏的任务面板。')
  }
  return {update,finish,warn,alert}
}
