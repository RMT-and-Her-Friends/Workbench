import {request,runtimeEvents} from './protocol.js'
import {createTaskService} from './task-service.js'

export const taskService=createTaskService({
  request,events:runtimeEvents,
  report:error=>runtimeEvents.dispatchEvent(new CustomEvent('tasks.error',{detail:error}))
})
