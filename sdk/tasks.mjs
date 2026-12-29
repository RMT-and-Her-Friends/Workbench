// SPDX-License-Identifier: MPL-2.0
// Optional tasks.v1 extension for Node stdio plugins. One instance per server.
import {randomUUID} from 'node:crypto'

export function createTasks(send=message=>process.stdout.write(JSON.stringify(message)+'\n')){
  const live=new Map()
  function start({name,stage='',step,stop,pause,resume}){
    if(typeof name!=='string'||!name.trim())throw TypeError('请提供任务名称')
    if(live.size>=64)throw Error('同时运行的任务过多')
    const id=randomUUID(),callbacks={pause,resume,stop}
    let state='running',busy=false,closed=false
    function report(op,result){
      const ready=!closed&&!busy
      send({jsonrpc:'2.0',method:'notifications/rmt/tasks/report',params:{
        id,op,name:name.slice(0,256),state,stage:String(stage).slice(0,128),step,
        canStop:!closed&&state!=='stopping'&&typeof stop==='function',
        canPause:ready&&state==='running'&&typeof pause==='function'&&typeof resume==='function',
        canResume:ready&&state==='paused'&&typeof resume==='function',
        result:result===undefined?'':String(result).slice(0,2048)
      }})
    }
    function update(progress){
      if(closed)return
      if(progress.step!=null&&(!Number.isSafeInteger(progress.step)||progress.step<0))throw TypeError('无效的步骤序号')
      if(progress.stage!==undefined)stage=progress.stage
      if('step' in progress)step=progress.step
      report('update')
    }
    function finish(outcome='success',result=''){
      if(closed)return
      if(!['success','error','stopped'].includes(outcome))throw TypeError('无效的任务结果')
      closed=true
      live.delete(id)
      state=outcome
      report('finish',result)
    }
    async function control(action){
      const stopping=action==='stop'
      if(closed||state==='stopping'||!['stop','pause','resume'].includes(action)||
        typeof callbacks[action]!=='function')return
      if(!stopping&&(busy||!pause||!resume||(action==='pause')!==(state==='running')))return
      if(stopping)state='stopping'
      else busy=true
      report('update')
      try{
        // A fulfilled stop callback confirms cancellation. An earlier natural
        // finish always wins, including while a callback is awaiting cleanup.
        await callbacks[action]()
        if(stopping)return finish('stopped')
        if(closed||state==='stopping')return
        state=action==='pause'?'paused':'running'
        busy=false
        report('update')
      }catch{
        if(stopping||state!=='stopping')finish('error','任务控制失败，请核对实际执行情况。')
      }
    }
    if(step!=null&&(!Number.isSafeInteger(step)||step<0))throw TypeError('无效的步骤序号')
    live.set(id,control)
    report('start')
    return {id,update,finish}
  }
  function handle({method,params,id}){
    if(id!==undefined||method!=='notifications/rmt/tasks/control')return false
    live.get(params?.id)?.(params?.action)
    return true
  }
  return {start,handle}
}
