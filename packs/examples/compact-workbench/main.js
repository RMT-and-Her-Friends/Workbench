import {startWorkbench} from '/sdk/shell.js'
const status=document.querySelector('#status')
const notify=text=>{status.textContent=text}
const shell=await startWorkbench({notify,slots:{titlebar:document.querySelector('#actions')}})
window.rmtClose=window.rmtRequestClose=shell.exit
document.querySelector('#exit').onclick=shell.exit
document.querySelector('#restore').onclick=async()=>{
  await shell.restore()
  notify('已选择默认工作台，重新启动后生效。')
}
notify('已连接。使用上方任务按钮查看执行记录。')
