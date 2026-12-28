import {h,icon} from '../dom.js'
import {role,notify} from '../ai/controls.js'
import {button} from './steps.js'

const labels={running:'运行中',checking:'确认运行状态中',approval:'待确认',pausing:'暂停中',paused:'已暂停',stopping:'停止中',success:'已完成',error:'失败',stopped:'已停止',skipped:'已跳过'}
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
function row({id,name,kind,parentId,parentName,detached,saveAs,chatId},state){
  const heading=h('div','task-heading',h('strong','',name),saveAs?h('span','task-output',saveAs):null,
    h('span','task-kind',kind),h('span','task-state',labels[state]))
  const code=h('code','',id),info=h('div','task-id','ID',code)
  const el=h('div','task-row',heading,chatId?null:info)
  if(chatId)el.dataset.chatId=chatId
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
function finishedRow(record,openLog,chatLink){
  const el=row(record,record.state)
  if(record.timedOut)el.querySelector('.task-state').textContent='运行超时'
  const elapsed=record.ms!=null?' · '+record.ms+' ms':''
  const repeats=record.count>1?' × '+record.count:''
  el.firstChild.append(h('small','',record.time+elapsed+repeats))
  if(record.chatId)el.firstChild.append(chatLink(record.chatId))
  else if(record.traceId)el.firstChild.append(button('task-journal','日志',()=>openLog(record.traceId),'journal'))
  if(record.result)el.append(h('pre','',record.result))
  return el
}

export function taskPanel({allJobs,pause,stop,stopAll,consent,journal,chat,permissions}){
  const open=role('macro-tasks'),panel=role('macro-task-panel')
  const summary=panel.querySelector('[role=status]'),warning=panel.querySelector('[role=alert]')
  const active=panel.querySelector('.task-active'),history=panel.querySelector('.task-history')
  const all=role('macro-stop-all'),stopButton=role('task-stop-all')
  const recent=[],rows=new Map(),failures=new Map()
  let failureCount=0
  function acknowledge(record,count) {
    if (failures.get(record.id)!==record || count>record.count) return
    failureCount-=count
    record.count-=count
    if (!record.count) failures.delete(record.id)
    showHistory()
    update()
  }
  const openLog=id=>{panel.close();journal(id)}
  const chatLink=(id,pending=false)=>button('task-chat',pending?'前往确认':'查看对话',()=>{
    panel.close()
    chat.open(id)
  })
  const chatInfo=job=>({id:job.id,chatId:job.chat.id,name:job.chat.title,kind:'AI 对话'})
  let lastNotice='0,0'
  // Leave other approvals and their keyboard focus intact when a run changes.
  function render(job){
    const old=rows.get(job.id)
    if(job.state||job.pick||(job.chat&&!chat.jobs.has(job.chat))){
      old?.remove()
      rows.delete(job.id)
      return
    }
    const state=stateOf(job),el=row(job.chat?chatInfo(job):describe(job),state)
    if(job.chat){
      el.firstChild.append(chatLink(job.chat.id,state==='approval'))
    }else if(!job.debug&&!job.repair){
      const resume=!!job.pauseState
      const toggle=button(resume?'task-resume':'task-pause',resume?'继续':'暂停',()=>pause(job,!resume),resume?'play':'pause')
      toggle.title=resume?'继续运行或撤回暂停请求':'只暂停本任务。正在执行的工具将先完成当前调用，最长运行时间继续计时。'
      toggle.disabled=!job.started||!!job.stopping||!!job.pausePending
      el.firstChild.append(toggle)
    }
    const cancel=button('task-stop','停止',()=>job.chat?chat.stop(job.chat):stop(job),'stop')
    cancel.disabled=!!job.stopping
    el.firstChild.append(cancel)
    if(!job.chat&&state==='approval')el.append(h('div','task-prompt',...consent(job,'task')))
    if(old)old.replaceWith(el)
    else active.append(el)
    rows.set(job.id,el)
  }
  function update(...changed){
    const jobs=allJobs(),macros=jobs.filter(job=>!job.pick)
    const list=[...macros,...chat.jobs.values()]
    const waiting=list.filter(job=>job.approval&&!job.stopping&&!job.deciding).length
    const errors=failureCount
    const notice=waiting+','+errors
    if(lastNotice!==notice){
      window.rmtPost('window:tasks:'+notice)
      lastNotice=notice
    }
    open.classList.toggle('task-waiting',waiting>0)
    open.classList.toggle('task-failed',!waiting&&errors>0)
    const label=waiting?'任务待确认 · '+waiting+(errors?' / 失败 '+errors:''):errors?'任务失败 · '+errors:list.length?'任务 · '+list.length:'任务'
    if(open.lastChild.textContent!==label)open.lastChild.textContent=label
    all.hidden=!jobs.length
    all.disabled=jobs.every(job=>job.stopping)
    if(!panel.open)return
    stopButton.disabled=macros.every(job=>job.stopping)
    summary.textContent=list.length+' 项进行中'+(waiting?' · '+waiting+' 项待确认':'')+(errors?' · '+errors+' 项失败':'')
    for(const job of changed)render(job)
  }
  function add(record){
    record.time=new Date().toLocaleTimeString('zh-CN')
    const prior=recent[0]
    if(record.state==='skipped' && prior?.state==='skipped' && prior.id===record.id && prior.result===record.result){
      prior.count=(prior.count||1)+1
      prior.time=record.time
    }else{
      if(record.state==='error'){
        if(failures.has(record.id)||recent.some(r=>r.state==='error'&&r.id===record.id))return
        // Keep the first occurrence and log link when a timer repeatedly fails.
        const group=failures.size>=100 && [...failures.values()].find(r=>r.owner===record.owner &&
          r.chatId===record.chatId && r.name===record.name)
        if(group){
          group.count++
          group.latest=record.time
        }else failures.set(record.id,{...record,result:record.result?.slice(0,1024),count:1})
        failureCount++
      }
      recent.unshift(record)
      if(recent.length>historyLimit)recent.pop()
    }
    if(panel.open)showHistory()
  }
  // Retain only a result summary, never the run's library, step log or permissions.
  function finish(job,{error,ms,returned,returnValue,timedOut}){
    const result=job.state==='error'?error:returned?'返回值　'+returnValue:''
    add({...describe(job),owner:job.item?.id||job.macroId,state:job.state,result,ms,timedOut})
  }
  function trigger(name,triggerId,result,traceId){
    add({id:traceId||triggerId,owner:triggerId,name,kind:'自动触发',traceId,state:traceId?'error':'skipped',result})
    update()
  }
  chat.update=update
  chat.finish=(job,status)=>{
    add({...chatInfo(job),state:status==='done'?'success':status,result:job.reply.error})
    update(job)
  }
  chat.rename=({id,title})=>{
    for(const record of [...recent,...failures.values()])if(record.chatId===id)record.name=title
  }
  chat.remove=id=>{
    for(const [key,r] of failures)if(r.chatId===id){
      failureCount-=r.count
      failures.delete(key)
    }
    for(let i=recent.length-1;i>=0;i--){
      if(recent[i].chatId===id)recent.splice(i,1)
    }
    if(panel.open)showHistory()
    update()
  }
  function showHistory(){
    history.parentElement.hidden=!recent.length&&!failureCount
    const pinned=[]
    for(const record of failures.values()){
      const count=record.count,el=finishedRow(record,openLog,chatLink)
      if(record.latest)el.append(h('small','','同一来源多次失败，显示首次记录。最近一次 '+record.latest))
      if(!record.chatId&&/权限|授权|禁止/.test(record.result||''))
        el.firstChild.append(button('task-security','安全与权限',()=>permissions(record.owner)))
      el.firstChild.append(button('task-ack',count>1?'确认这 '+count+' 次失败':'确认失败',()=>acknowledge(record,count)))
      pinned.push(el)
      if(pinned.length===20)break
    }
    const rest=recent.filter(r=>!failures.has(r.id))
    history.replaceChildren(...pinned,
      ...(pinned.length&&rest.length?[h('h3','','最近活动')]:[]),
      ...rest.map(record=>finishedRow(record,openLog,chatLink)))
  }
  window.rmtShowTasks=open.onclick=()=>{
    if(!panel.open&&document.querySelector('dialog[open]')){
      notify('请先关闭当前对话框，再打开任务中心。')
      return
    }
    warning.textContent=''
    rows.clear()
    active.replaceChildren()
    showHistory()
    if(!panel.open)panel.showModal()
    update(...allJobs(),...chat.jobs.values())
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
  return {update,finish,warn,alert,trigger}
}
