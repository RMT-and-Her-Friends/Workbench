import {startWorkbench} from '/sdk/shell.js'
import {request} from '/sdk/platform/protocol.js'
import {bindTimers} from './timers.js'
import {taskService} from '/sdk/platform/task-runtime.js'

const state=document.querySelector('#state')
const actions=document.querySelector('#actions')
const workspace=document.querySelector('main')
const notify=text=>{document.querySelector('#notice').textContent=text}
const report=data=>window.rmtPost('trial:'+JSON.stringify(data))
document.querySelector('#exit').onclick=()=>window.rmtPost('close')
try{
  const shell=await startWorkbench({notify,slots:{titlebar:actions},
    mountWorkspace({frame}){
      frame.hidden=false
      workspace.append(frame)
      return ()=>frame.focus()
    }})
  document.querySelector('#exit').onclick=shell.exit
  const timers=document.querySelector('#timers')
  bindTimers(taskService,timers)
  const {plugins}=await request('tools.catalog')
  state.replaceChildren()
  const results=plugins.map(({name,displayName,version,enabled,frontend})=>{
    const {active,subscriptions}=shell.plugins.activationStatus(name)
    const stage=!enabled||!frontend?'加载失败':active?'已激活':'激活失败'
    const row=document.createElement('p')
    row.textContent=displayName+' · '+name+' '+version+' · '+stage+
      (active?' · 任务订阅 '+subscriptions:' · 请检查 main.js 的 activate(ctx) 和依赖')
    state.append(row)
    const detail=active?undefined:'请检查 main.js 的 activate(ctx) 和依赖，修正后重载。'
    return {name,displayName,version,loaded:enabled&&frontend,stage,subscriptions,detail}
  })
  report({stage:!results.length||results.some(p=>!p.loaded)?'加载失败':
    results.every(p=>p.stage==='已激活')?'已激活':'激活失败',
    plugins:results,mounts:actions.childElementCount+workspace.childElementCount,
    visible:[...actions.children,...workspace.children].filter(el=>el.getClientRects().length).length})
}catch{
  state.textContent='加载失败，请核对试运行工作台与插件依赖。'
  report({stage:'加载失败'})
}
