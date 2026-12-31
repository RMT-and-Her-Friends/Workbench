export function bindTimers(taskService,timers){
  const executor=taskService.register('trial-timers',{
    describe:()=>({name:'试运行计时',kind:'计时',state:'running',canStop:false})
  })
  timers.onclick=()=>{
    timers.disabled=true
    for(const seconds of [4,8]){
      const job={id:crypto.randomUUID()}
      executor.update(job)
      setTimeout(()=>{
        executor.finish(job,{state:'success'})
        if(seconds===8)timers.disabled=false
      },seconds*1000)
    }
  }
}
