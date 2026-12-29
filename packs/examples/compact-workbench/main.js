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
const shell=await startWorkbench({notify,mountWorkspace,slots:{titlebar:document.querySelector('#actions')}})
window.rmtClose=window.rmtRequestClose=shell.exit
document.querySelector('#exit').onclick=shell.exit
document.querySelector('#restore').onclick=async()=>{
  await shell.restore()
  notify('已选择默认工作台，重新启动后生效。')
}
notify('已连接。使用上方任务按钮查看执行记录。')
