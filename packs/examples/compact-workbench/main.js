import {startWorkbench} from '/sdk/shell.js'
const status=document.querySelector('#status')
const notify=text=>{status.textContent=text}
const home=document.querySelector('#home'),tabs=new Map()
function select(name){
  home.ariaPressed=String(!name)
  for(const [id,{button,frame}] of tabs){
    frame.hidden=name!==id
    button.ariaPressed=String(id===name)
  }
}
home.onclick=()=>select()
function mountWorkspace({name,title,frame,own}){
  const button=document.createElement('button')
  button.textContent=title
  button.dataset.workspace=frame.dataset.workspace=name
  button.ariaPressed='false'
  button.onclick=()=>select(name)
  document.querySelector('nav').append(button)
  frame.hidden=true
  document.querySelector('main').append(frame)
  tabs.set(name,{button,frame})
  own(()=>{tabs.delete(name);button.remove();if(!frame.hidden)select()})
  return ()=>select(name)
}
const shell=await startWorkbench({notify,mountWorkspace,
  checkLayout:()=>['#home','#review','#restore','#exit','main'].every(s=>document.querySelector(s)?.getClientRects().length),
  slots:{titlebar:document.querySelector('#actions')}})
if(!shell.trial)connect()
function connect(){
  window.rmtClose=window.rmtRequestClose=shell.exit
  document.querySelector('#review').onclick=async()=>{
    try{notify(await shell.reviewInstallations()?'已核对执行范围。':'没有待集体确认的插件。')}
    catch(error){notify(error.detail||'未完成确认。')}
  }
  document.querySelector('#exit').onclick=shell.exit
  document.querySelector('#restore').onclick=async()=>{
    const state=await shell.restore()
    notify(state.builtinName===''?'没有随附工作台，重新启动后进入恢复页面。':'已选择默认工作台，重新启动后生效。')
  }
  if(status.textContent==='正在连接平台…')notify('已连接。使用上方任务按钮查看执行记录。')
}
