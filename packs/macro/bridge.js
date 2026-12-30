import {contextFor} from '../../sdk/workspace.js'
export {Failure} from '../../sdk/workspace.js'
import {openAssistant} from './assistance-service.js'
import {macroFeatures} from './features.js'
export let features
export async function discoverFeatures(platform){
  const service=await services.discover('macro',1)
  if(!service)throw Error('宏服务已变化，请重新打开工作区。')
  features=macroFeatures(service,platform)
  return service.toolSources
}

const {workspace,services}=contextFor(import.meta.url)
export const assistant=feature=>openAssistant(services,feature)
export const {request,events:runtimeEvents,listen}=workspace
