export function macroExecutor(service,{consent,stopAll,permissions,journal}){
  const view=service.present('macro',{
    label:'宏',
    prompt:job=>job.approval&&!job.stopping?consent(job,'task'):[],
    toolbar:records=>[{role:'task-stop-all',label:'停止全部宏',icon:'stop',
      title:'停止所有宏和独立任务，保留触发器',disabled:!records.some(t=>t.canStop),run:stopAll}],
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
    finish(job){view.forget(job.id)}
  }
}
