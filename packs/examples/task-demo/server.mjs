import {servePlugin} from './plugin.mjs'

function activate(ctx){
  const timers=new Set()
  function demo(){
    let paused=false,step=1
    function clear(){clearInterval(timer);timers.delete(timer)}
    const run=ctx.tasks.start({name:'批量整理演示',stage:'模拟处理',step,
      pause(){paused=true},resume(){paused=false},stop:clear})
    const timer=setInterval(()=>{
      if(paused)return
      if(++step>30){
        clear()
        run.finish('success','已完成 30 步')
      }else run.update({step})
    },1000)
    timers.add(timer)
  }
  ctx.tools.register('start_demo',()=>{
    if(timers.size)return {isError:true,content:[{type:'text',text:'请先结束上一组任务。'}]}
    demo()
    demo()
    return '已启动，请在任务中心查看。'
  })
  ctx.onDispose(()=>{for(const timer of timers)clearInterval(timer)})
}

await servePlugin(import.meta.url,activate)
