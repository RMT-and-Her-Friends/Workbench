export function macroExecutor(service,{consent,stopAll,permissions,journal,interrupted}){
  const view=service.present('macro',{
    label:'宏',interrupted,
    prompt:job=>job.approval&&!job.stopping?consent(job,'task'):[],
    toolbar:records=>[{role:'task-stop-all',label:'停止全部宏',icon:'stop',
      title:'停止所有宏和独立任务，保留触发器',disabled:!records.some(t=>t.state!=='stopping'),run:stopAll}],
    actions(record,{finished,pinned}){
      const actions=[]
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
