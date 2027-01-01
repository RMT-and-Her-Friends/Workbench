import {stepTools,walkSteps} from './action-links.js'
import {bindingIssue,toolIdentity} from './tool-definition.js'

// A timer belongs to the root macro. Its blocked step may live in a child
// with the same step ID as another macro, so only look in the reported owner.
export function automationRows(items,automations){
  const macros=new Map(items.filter(m=>m.kind==='macro').map(m=>[m.id,m]))
  const rows=[]
  for(const [macroId,notice] of Object.entries(automations??{})){
    if(!macros.has(macroId))continue
    const owner=macros.get(notice.ownerId)
    const state=notice.revoked?'revoked':notice.blocked?'blocked':'ready'
    const row={...notice,macroId,state}
    if(owner&&notice.nodeId){
      walkSteps(owner.steps,(step,order)=>{
        if(step.id===notice.nodeId){
          row.order=order
          row.tool=step.rawName||step.title
        }
      })
    }
    rows.push(row)
  }
  return rows.sort((a,b)=>Number(b.state==='blocked')-Number(a.state==='blocked'))
}

// Only the exact service and saved action binding participate. A different
// service from the same plugin may be online and expose an identically named tool.
export function dependencyCheck(tools,inventory){
  const catalog=new Map(tools.map(t=>[toolIdentity(t),t]))
  const plugins=new Map(inventory?.plugins?.map(p=>[p.name,p]))
  const services=new Map(inventory?.servers?.map(s=>[s.id,s]))
  const available=new Map(inventory?.tools?.map(t=>[toolIdentity(t),t]))
  return (tool,role)=>{
    const key=toolIdentity(tool),spec=catalog.get(key),raw=available.get(key)
    const p=plugins.get(tool.plugin)
    function status(state,issue,reason){
      return {plugin:tool.plugin,server:tool.server,name:tool.rawName,displayName:p?.displayName,
        title:spec?.title||raw?.title||tool.title,spec,state,issue,reason}
    }
    if(!p&&!spec)return inventory?.plugins?status('missing','未发现插件','请安装提供此工具的插件。'):status('unknown','状态待核对')
    if(p?.compatible===false)return status('incompatible','插件不兼容',p.compatibilityError)
    if(p?.enabled===false)return status('disabled','插件已停用','请核对并启用插件。')
    const declared=p?.servers?.some(id=>(p.bundled||id===p.name?id:p.name+'/'+id)===tool.server)
    const service=services.get(tool.server)
    if(declared===false&&!spec)return status('unavailable','缺少服务','请核对插件版本。')
    if(service?.online===false||declared&&inventory.servers&&!service)
      return status('offline','服务已停用或离线',service?.error||'请检查服务启动状态。')
    if(!spec&&inventory?.unverified)return status('unknown','状态待核对','暂时无法读取宏动作目录，请稍后复检。')
    if(!spec&&raw)return status('unbound','工具未绑定','当前宏服务没有此工具的动作定义，请核对提供方。')
    if(!spec)return service?.online?status('unavailable','缺少工具','请核对插件版本。'):status('unknown','状态待核对')
    if(p?.globalDeny||spec.globalDeny||spec.blocked){
      if(!p?.globalDeny&&!spec.globalDeny&&spec.policies)
        return status('scope','自动化授权不可用','请检查宏服务及工具的授权范围。')
      const reason=p?.globalDeny?'整个插件已被全局禁用。':'此工具已被全局禁用。'
      return {...status('blocked','工具已禁用',reason),policy:p?.globalDeny?{plugin:p.name}:{tool:spec.name}}
    }
    const issue=bindingIssue(tool,spec,role)
    if(issue)return tool.definition?status('changed',issue,'请核对原参数和当前定义。'):
      status('unbound','工具未绑定','未记录原定义，请核对参数并重新绑定工具。')
    return status('ready','')
  }
}

export function callReference(reference,node){
  return {...reference,childId:node.macroId,state:'trust',issue:'子宏待信任'}
}

// Manual runs ignore triggers, inactive branches and unrelated macros.
// Keep call sites even when several calls share one child.
export function runDependencies(items,root,tools,inventory){
  const macros=new Map(items.filter(i=>i.kind==='macro').map(i=>[i.id,i]))
  const check=dependencyCheck(tools,inventory)
  const pending=new Set([root]),issues=[],calls=[]
  for(const item of pending){
    walkSteps(item.steps,(node,order,inactive)=>{
      if(inactive)return false
      const reference={owner:item.id,nodeId:node.id,order}
      if(node.kind==='call'){
        const child=macros.get(node.macroId)
        if(child){
          pending.add(child)
          calls.push(callReference(reference,node))
        }else issues.push({...reference,state:'missingChild',issue:'找不到子宏',reason:'请重新选择调用目标。'})
      }
      stepTools(node,(tool,role)=>{
        const {spec,...result}=check(tool,role)
        if(result.issue)issues.push({...reference,role,...result})
      },'step',{dynamicWindows:false})
    })
  }
  return {issues,calls}
}

export function trustIssues(calls,rows){
  const access=new Map(rows.map(row=>[row.id,row]))
  return calls.flatMap(call=>{
    const row=access.get(call.childId)
    if(row?.blocked)return [{...call,issue:'子宏已禁止',reason:'请在宏信任中核对禁止记录。'}]
    return row?.trusted?[]:[{...call,reason:'请在宏信任中核对被调用的宏。'}]
  })
}
