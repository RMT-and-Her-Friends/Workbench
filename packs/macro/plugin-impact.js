import {stepTools,walkSteps} from './action-links.js'
import {definitionMigration} from './definition-migration.js'
import {toolIdentity} from './tool-definition.js'

// A trigger belongs to its own macro. A caller inherits the child's actions,
// never its schedule. Disabled steps are still saved references.
export function pluginImpact(items,plugin,tools){
  const owners=new Map(),callers=new Map(),affected=new Set()
  const missing=[],available=new Set(tools.filter(t=>!t.blocked).map(toolIdentity))
  for(const item of items){
    if(item.kind!=='macro')continue
    const refs=[],detectors=new Set()
    owners.set(item.id,{item,refs,detectors,via:new Set()})
    walkSteps(item.steps,(step,order,inactive)=>{
      if(!inactive&&step.kind==='call'){
        if(!callers.has(step.macroId))callers.set(step.macroId,new Set())
        callers.get(step.macroId).add(item.id)
      }
      const seen=new Set()
      stepTools(step,(node,role)=>{
        if(node.plugin!==plugin)return
        const key=toolIdentity(node)
        if(role==='implicit'){
          if(seen.has(key))return
          seen.add(key)
          if(!available.has(key))missing.push({item,node,step,where:'步骤 '+order,reason:'所需工具不可用'})
        }
        refs.push({order,tool:node.rawName,inactive})
        if(!inactive)affected.add(item.id)
      })
    })
    for(const [i,rule] of (item.triggers??[]).entries()){
      if(!rule.node)continue
      if(rule.node.plugin===plugin)detectors.add(rule)
      stepTools(rule.node,(node,role)=>{
        if(role!=='implicit'||node.plugin!==plugin)return
        detectors.add(rule)
        if(!available.has(toolIdentity(node)))missing.push({item,node,where:'触发器 '+(i+1),reason:'所需工具不可用'})
      },'probe')
    }
  }
  // Iterating a Set visits added parents exactly once, even in a draft cycle.
  for(const id of affected){
    for(const parent of callers.get(id)??[]){
      affected.add(parent)
      owners.get(parent).via.add(id)
    }
  }
  const rows=[]
  for(const data of owners.values()){
    const {item,refs,detectors,via}=data
    if(!refs.length&&!detectors.size&&!via.size)continue
    const triggers=(item.triggers??[]).filter(t=>affected.has(item.id)||detectors.has(t))
    rows.push({item,refs,via:[...via],triggers})
  }
  const {issues,changes}=definitionMigration(items,tools,plugin)
  return {rows,affected,issues:[...issues,...missing],changes}
}
