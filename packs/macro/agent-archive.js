import {dependencyCheck} from './dependencies.js'
import {calendarIssue} from './calendar.js'

// Only these presentation choices come from the Agent. Tool identity, path
// arguments, step and trigger IDs are owned by the macro workspace.
const archive={plugin:'rmt-files',server:'files',rawName:'archive_files'}
const unsafe=/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/u
const validName=name=>typeof name==='string'&&!!name.trim()&&name.length<=60&&!unsafe.test(name)
const validTime=time=>typeof time==='string'&&(!time||!calendarIssue({kind:'daily',time}))

export function archivePlan(plan){
  if(!plan||Object.keys(plan).length!==2||!Object.hasOwn(plan,'name')||!Object.hasOwn(plan,'time')||
      !validName(plan.name)||!validTime(plan.time))throw Error('未获得有效的归档建议，请修改需求后重试。')
  return {name:plan.name.trim(),time:plan.time}
}

export function archiveBinding({tools,inventory},previous){
  const owner=inventory.plugins.find(p=>p.name===archive.plugin)
  const {state,issue,reason,spec}=dependencyCheck(tools,inventory)({...archive,kind:'tool'},'step')
  if(state!=='ready')throw Error([issue,reason].filter(Boolean).join('。'))
  if(!spec.macro||spec.group!=='files'||!spec.localOnly||spec.readOnly!==false||
    !owner?.stamp||!spec.definition||!spec.macroDefinition)
    throw Error('无法核对归档工具的本机写入范围和动作定义。')
  if(previous&&(previous.stamp!==owner.stamp||previous.spec.definition!==spec.definition||
    previous.spec.macroDefinition!==spec.macroDefinition))throw Error('归档工具已变化，请重新生成草稿。')
  return {spec,stamp:owner.stamp,version:owner.version}
}

function directory(value){
  const path=value.replaceAll('/','\\').replace(/\\$/,'')
  if(unsafe.test(path)||!/^([a-z]):\\/i.test(path)||path.slice(3).split('\\').some(part=>
    !part||/[. ]$|[<>:"|?*]/.test(part)))throw Error('请填写固定的本机绝对目录，如 D:\\下载。')
  return path
}

export function archiveMacro({name,from,to,time},spec,{uuid,toolNode,calendar}){
  if(!validName(name))throw Error('请填写 1 到 60 字的宏名。')
  if(!validTime(time))throw Error('请填写每天的启动时刻，如 20:00，或留空改为手动。')
  if(time&&!calendar)throw Error('当前宏服务不支持定时，请清空时间后手动运行。')
  const path=directory(from),destination=directory(to)
  if(path.toLowerCase()===destination.toLowerCase()||path[0].toLowerCase()!==destination[0].toLowerCase())
    throw Error('来源和归档目录必须在同一盘符下，且不能相同。')
  const step=toolNode(spec,uuid())
  step.args={path,destination}
  const triggers=time?[{id:uuid(),kind:'daily',time,enabled:false}]:[]
  return {id:uuid(),kind:'macro',parent:null,name:name.trim(),steps:[step],triggers}
}
