import {h} from '../../sdk/core.js'
import {walkSteps} from './step-links.js'

export function macroExecutor(service,{consent,stopAll,permissions,journal,interrupted,operation}){
  const view=service.present('macro',{
    label:'宏',interrupted,
    prompt:job=>job.approval&&!job.stopping?consent(job,'task'):[],
    toolbar:records=>[{role:'task-stop-all',label:'停止全部宏',icon:'stop',
      title:'停止所有宏和独立任务，保留触发器',disabled:!records.some(t=>t.state!=='stopping'),run:stopAll}],
    actions(record,{finished,pinned}={}){
      const actions=[]
      // Match the admitted task as well as the reusable run ID.
      if(operation&&finished&&record.native&&record.id&&record.runId&&record.state!=='skipped')
        actions.push({role:'task-operation',reveal:true,label:'核对结果',run:()=>operation(record)})
      if(finished&&record.traceId)actions.push({role:'task-journal',label:'日志',icon:'journal',run:()=>journal(record.traceId)})
      if(pinned&&/权限|授权|禁止/.test(record.result))
        actions.push({role:'task-security',reveal:true,label:'安全与权限',run:()=>permissions(record.owner)})
      return actions
    }
  })
  return {
    update(...changed){for(const job of changed)if(!job.pick&&!job.state)view.prompt(job)},
    finish(job){view.forget(job.id)},
    // 'running' is ordered behind the original command. Check the host's
    // authoritative terminal record after that barrier, not a cached snapshot.
    async resolveStart(id,running){
      if(await running(id))return {state:'running'}
      const record=await view.lookup(id)
      if(!record)return {state:'unknown'}
      // The task event can still be queued on the host. Only the service
      // can establish liveness, only a terminal snapshot can prove the result.
      return record.terminal?record:{state:'checking'}
    }
  }
}

const effects={
  notSent:['未发出','请先处理阻止原因。再次执行仍需核对权限。'],
  applied:['已生效','请查看原结果，避免重复执行。'],
  partial:['部分生效','请核实哪些部分已完成，避免重复执行整个操作。'],
  unknown:['结果未知','请核对原目标或稍后重新查询，核实前请勿重复执行。']
}

// Only the condition is sent to the local Agent. The evidence, arguments
// and record identifiers stay in the macro workspace.
export function explainCondition(prefix,state,button,openMacroAgent){
  const advice=h('p')
  advice.dataset.role=prefix+'-advice'
  advice.role='status'
  const explain=button(prefix+'-explain','本机 Agent 解释',async()=>{
    if(explain.disabled)return
    explain.disabled=true
    const unavailable='本机 Agent 不可用，仍可手动核对。'
    try{
      const api=await openMacroAgent()
      if(explain.isConnected===false)return
      const answer=await api?.call('macroExplain',{state})
      advice.textContent=answer?.advice||unavailable
    }catch{
      advice.textContent=unavailable
    }finally{explain.disabled=false}
  })
  return h('div','',explain,advice)
}

export function showOperationEvidence(record,{request,dialog,button,reveal,owner,step,openMacroAgent}){
  const {name,state,timedOut}=record??{}
  const task=timedOut?'运行超时':state==='success'?'任务已完成':state==='stopped'?'任务已停止':'任务失败'
  const status=h('p'),list=h('div','ma-preview')
  status.role='status'
  const filter=step&&{ownerId:step.owner,nodeId:step.nodeId,plugin:step.plugin,server:step.server,rawName:step.name}
  const tasks=new Map()
  const runs=h('select')
  runs.dataset.role='operation-run-id'
  runs.ariaLabel='运行号，最近的运行排在最前'
  runs.hidden=true
  runs.onchange=refresh
  const check=button('operation-refresh','重新核对原操作',refresh)
  const content=h('div','ma-preview',
    step?h('p','',step.issue,' · ',h('bdi','',[step.plugin,step.server,step.name].join(' / ')),
      '。本次检查没有运行宏。这里只显示该步骤使用同一工具的历史写入记录，最多十次运行。'):null,
    record?h('strong','',h('bdi','',name),' · '+task):runs,
    h('p','','任务中断后，写入仍可能生效。这里只查询原操作，不会再次执行。'),
    h('div','ma-buttons',status,check),list)
  content.dataset.role='operation-evidence'
  const d=dialog(step?'核对此步骤的历史写入':record?'核对操作结果':'最近待核对的运行',content)
  d.addEventListener('close',()=>content.remove(),{once:true})
  const visible=()=>d.open&&d.contains(content)

  function render(row,runId){
    const {ownerId,nodeId,operationId,attempt}=row
    const effect=Object.hasOwn(effects,row.effect)?row.effect:'unknown'
    const [label,action]=effects[effect]
    const macro=owner(ownerId)
    let order
    if(macro?.kind==='macro'&&nodeId)walkSteps(macro.steps,(n,index)=>{if(n.id===nodeId)order=index})
    const location=(macro?.name||ownerId)+' · '+(order?'第 '+order+' 步':'原步骤已不可用')
    const title=h('strong','',label)
    title.dataset.role='operation-effect'
    const section=h('section','',title)
    Object.assign(section.dataset,{role:'operation-item',operationId,ownerId,nodeId,effect})
    function field(role,label,text){
      const p=h('p','',label+' · ',h('bdi','',text||'未记录'))
      p.dataset.role='operation-'+role
      return p
    }
    const ids=h('details','',h('summary','','操作编号与工具标识'),
      field('run','运行号',runId),field('id','操作号',operationId),
      field('provider','提供方标识',row.sourceStamp),field('definition','工具定义',row.definition),
      field('digest','参数摘要值',row.argumentsDigest))
    section.append(field('source','证据',row.evidence),
      field('location','步骤位置',location),
      field('tool','当次工具',[row.plugin,row.server,row.rawName].join(' / ')+(attempt?' · 第 '+attempt+' 次尝试':' · 派发前已拦截')),
      field('target','当次目标',row.target),field('parameters','当次参数',row.parameters),
      field('current','当前已保存配置',row.current),ids,field('action','处理建议',action))
    if(openMacroAgent&&(effect==='unknown'||effect==='notSent'))
      section.append(explainCondition('operation',effect==='unknown'?'unknown':'failed',button,openMacroAgent))
    if(order)section.append(h('div','ma-buttons',button('operation-locate','返回步骤',()=>{
      d.close()
      reveal(ownerId,nodeId)
    })))
    return section
  }
  async function refresh(){
    if(check.disabled||!visible())return
    check.disabled=runs.disabled=true
    list.replaceChildren()
    status.textContent='正在核对原操作…'
    try{
      // A history action always keeps its original run, even after expiry.
      // A preflight only lists matching writes, never the last unrelated run.
      if(!record&&!runs.value){
        const choices=filter?(await request('macro.stepOperations',filter)).runs:
          (await request('macro.recentOperations',{})).runIds.map(runId=>({runId}))
        if(!visible())return
        if(!choices.length){
          status.textContent=step?'该步骤没有可核对的写入记录。':'最近没有可核对的写入记录。'
          return
        }
        runs.replaceChildren(...choices.map(({runId:id,taskId},i)=>{
          if(taskId)tasks.set(id,taskId)
          const option=h('option','',(i?'运行号 · ':'最近运行 · ')+id)
          option.value=id
          return option
        }))
        runs.value=choices[0].runId
        runs.hidden=false
      }
      const runId=record?record.runId:runs.value
      const taskId=record?record.id:tasks.get(runId)
      const response=await request('macro.operationEvidence',record||taskId?{runId,taskId}:{runId})
      if(!visible())return
      const rows=filter?response.rows.filter(row=>Object.keys(filter).every(k=>row[k]===filter[k])):response.rows
      list.replaceChildren(...rows.map(row=>render(row,runId)))
      status.textContent=rows.length?'':'没有可核对的记录，无法据此判断操作是否生效。'
    }catch{
      status.textContent='暂时无法核对原操作。请检查服务和查看权限，核实前请勿重复执行。'
    }finally{check.disabled=runs.disabled=false}
  }
  return refresh()
}
