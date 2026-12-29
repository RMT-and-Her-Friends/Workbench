// SPDX-License-Identifier: MPL-2.0
// Public entry point for a signed replacement shell. The platform supplies
// IPC, plugin activation, task controls and teardown. Layout belongs to the shell.
import {request,exit} from './platform/protocol.js'
import {createCommands} from './platform/commands.js'
import {taskService} from './platform/task-runtime.js'
import {initPlugins,publishCatalog} from './platform/plugin-runtime.js'

export async function startWorkbench({notify,slots={},mountWorkspace,openManager,navigation,collapse=()=>{},journal,workspaces=new Map(),isClosing=()=>false}){
  if(typeof notify!=='function')throw Error('需要通知入口')
  const commands=createCommands()
  const plugins=initPlugins(taskService,notify,()=>crypto.randomUUID(),{slots,mountWorkspace,openManager,navigation,workspaces,commands,journal,collapse,isClosing})
  const info=await request('updates.handshake',{api:3,requires:['sdk.workbench.v1','tools.sourcePolicy','tasks.v1']})
  if(info.warning)notify(info.warning)
  const catalog=await request('tools.catalog')
  publishCatalog(catalog)
  await Promise.all([plugins.ready(),taskService.refresh()])
  document.documentElement.dataset.ready='true'
  async function close(){
    try{
      for(const w of workspaces.values())await w.prepareDisable?.()
      exit()
    }catch(error){notify(error.message)}
  }
  return {plugins,commands,workspaces,exit:close,restore:()=>request('updates.resetUI')}
}
