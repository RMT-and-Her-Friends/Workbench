import {contextFor} from '../../sdk/workspace.js'
export {Failure} from '../../sdk/workspace.js'
const {workspace}=contextFor(import.meta.url)
export const {request,events:runtimeEvents,listen}=workspace
