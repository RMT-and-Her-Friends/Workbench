// SPDX-License-Identifier: MPL-2.0
// Public entry point for a signed replacement shell. The platform supplies
// IPC, plugin activation, task controls and teardown. Layout belongs to the shell.
import {request} from './platform/protocol.js'
import {createCommands} from './platform/commands.js'
import {taskService} from './platform/task-runtime.js'
import {initPlugins,reviewPending,startCatalog} from './platform/plugin-runtime.js'
import {executionChoices} from './platform/workbench-state.js'

export async function startWorkbench({notify,checkLayout,slots={},mountWorkspace,openManager,navigation,collapse=()=>{},journal,workspaces=new Map(),isClosing=()=>false}){
  if(typeof notify!=='function')throw Error('需要通知入口')
  const commands=createCommands()
  const plugins=initPlugins(taskService,notify,()=>crypto.randomUUID(),{slots,mountWorkspace,openManager,navigation,workspaces,commands,journal,collapse,isClosing})
  const info=await request('updates.handshake',{api:3,requires:['sdk.workbench.v1','plugins.execution.v1','tools.sourcePolicy','tasks.v1']})
  if(info.warning)notify(info.warning)
  if(info.trial){
    const catalog=await request('tools.catalog')
    const status=await request('updates.status')
    if(!Array.isArray(catalog.plugins)||!status.recovery)throw Error('无法核对插件目录和恢复入口')
    if((typeof mountWorkspace!=='function'&&!slots.workspace)||!document.body?.getClientRects().length||
      Object.values(slots).some(slot=>!slot?.isConnected))throw Error('工作区挂载或布局不可用')
    if(checkLayout&&await checkLayout()!==true)throw Error('工作台必要入口不可用')
    await request('updates.usable',{revision:catalog.revision})
    return {trial:true}
  }
  await startCatalog(notify)
  await Promise.all([plugins.ready(),taskService.refresh()])
  if(info.switching)await plugins.confirmMount()
  document.documentElement.dataset.ready='true'
  window.rmtClose=window.rmtRequestClose=()=>plugins.close()
  async function reviewInstallations(){
    const items=executionChoices(await request('tools.catalog'))
    if(!items.length)return false
    await reviewPending(items)
    await plugins.ready()
    return true
  }
  return {plugins,commands,workspaces,reviewInstallations,switchWorkbench:plugins.switchWorkbench,exit:window.rmtClose,restore:()=>request('updates.resetUI')}
}
