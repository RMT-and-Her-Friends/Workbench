import {h} from '../../../sdk/platform/dom.js'

// The host returns the exact, frozen arguments that a single-use ticket will run.
// Plugin strings are never used as confirmation controls or as markup.
function confirmCall(info,signal){
  if(signal.aborted||document.querySelector('.ext-approval[open]'))return false
  const cancel=h('button','','取消'),allow=h('button','primary','仅执行这一次')
  cancel.dataset.role='extension-deny'
  allow.dataset.role='extension-allow'
  const identity=[
    ['工具提供方',info.plugin],['服务',info.server],['目标工具',info.rawName],
    ['调用方',info.plugin+' · '+(info.view||'当前视图')],['安装修订',info.stamp||'宿主未提供'],
    ['用途','手动调用本插件工具'],['数据范围','下方全部参数，结果返回当前视图']
  ]
  const args=JSON.stringify(info.args,null,2).replace(/[\u202a-\u202e\u2066-\u2069]/g,
    c=>'\\u'+c.charCodeAt(0).toString(16))
  const dialog=h('dialog','ext-approval',
    h('h2','','确认调用插件工具'),
    h('p','','仅允许这一次手动调用，不授予自动化、录制或外发权限。'),
    h('dl','',...identity.flatMap(([label,value])=>[h('dt','',label),h('dd','',h('bdi','',value))])),
    h('pre','',args),
    h('div','ext-buttons',cancel,allow))
  dialog.ariaLabel='确认调用插件工具'
  document.body.append(dialog)
  return new Promise(resolve=>{
    function finish(accepted){
      if(!dialog.isConnected)return
      signal.removeEventListener('abort',deny)
      dialog.close()
      dialog.remove()
      resolve(accepted)
    }
    const deny=()=>finish(false)
    dialog.onclose=cancel.onclick=deny
    allow.onclick=()=>finish(true)
    signal.addEventListener('abort',deny,{once:true})
    dialog.showModal()
    cancel.focus()
  })
}

// One outstanding action per mounted view. Cancel late previews as well as
// running requests. A detached form must never receive a result or open a prompt.
export function viewActions(view,stop,send,ask=confirmCall){
  let task
  function cancel(current){
    if(!current.ticket)return
    const {ticket}=current
    current.ticket=null
    return send('views.cancel',{ticket}).catch(()=>{})
  }
  function abort(){
    if(!task||task.signal.aborted)return
    task.abort()
    cancel(task)
    stop.disabled=true
    stop.textContent='正在停止'
  }
  async function execute({block,definition,args}){
    if(task)throw new Error('请先完成或停止当前调用。')
    const current=task=new AbortController()
    stop.disabled=false
    stop.hidden=false
    stop.textContent='停止'
    try{
      const {plugin,stamp,id}=view
      const info=await send('views.prepare',{plugin,stamp,view:id,block,definition,args})
      current.ticket=info.ticket
      if(current.signal.aborted||(info.confirm!==false&&!await ask(info,current.signal)))throw new Error('已取消。')
      if(current.signal.aborted)throw new Error('已取消。')
      current.running=true
      const result=await send('views.run',info.confirm===false?{ticket:current.ticket}:{ticket:current.ticket,confirmed:true})
      if(current.signal.aborted)throw new Error('已停止等待。')
      return result.value
    }catch(error){
      if(!current.running||error.code==='writeUnknown')await cancel(current)
      if(error.code==='writeUnknown'){
        throw new Error('未收到执行结果，请先检查实际状态，避免重复执行。')
      }
      if(current.signal.aborted)throw new Error(current.running?'已取消。正在执行的操作可能已经生效。':'已取消。')
      if(error.code)throw new Error(error.detail||'工具不可用，请刷新插件后重试。')
      throw error
    }finally{
      task=null
      stop.hidden=true
    }
  }
  stop.onclick=abort
  return {execute,abort}
}
