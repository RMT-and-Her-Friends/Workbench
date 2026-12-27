import {walkSteps} from './action-links.js'
import {currentDefinition,sameDefinition} from './tool-definition.js'

const identity=node=>JSON.stringify([node.plugin,node.server,node.rawName])

// Keep executable references separate from arbitrary JSON in args, notes, etc.
// Never infer equivalence from a name, a plugin version, or a compatible shape.
export function definitionMigration(items,tools){
  const catalog=new Map(),changes=[],issues=[]
  for(const spec of tools){
    const key=identity(spec)
    catalog.set(key,catalog.has(key)?null:spec)
  }
  for(const item of items){
    if(item.kind!=='macro')continue
    function check(node,where,step,locator=false){
      const spec=catalog.get(identity(node))
      const issue=reason=>issues.push({item,node,where,step,reason})
      if(!spec||spec.blocked)return issue('工具不可用或名称冲突')
      if(!node.definition)return issue('未记录原定义')
      const compatible=locator?currentDefinition:sameDefinition
      if(!!spec.flow!==(node.kind==='flow')||!compatible(node,spec))return issue('需核对定义')
      const next=spec.macroDefinition
      if(typeof next==='string'&&next&&node.definition!==next)
        changes.push({item,node,where,step,next})
    }
    for(const [i,rule] of (item.triggers??[]).entries()){
      if(rule.node)check(rule.node,'触发器 '+(i+1),null)
    }
    walkSteps(item.steps,(step,order)=>{
      const where='步骤 '+order
      if(step.kind==='tool'||step.kind==='flow')check(step,where,step)
      if(step.kind==='flow'&&step.probe)check(step.probe,where+' · 检测',step)
      if(step.kind==='target')for(const loc of step.locators??[]){
        if(loc.type==='plugin')check(loc,where+' · 定位',step,true)
      }
    })
  }
  return {changes,issues,apply(){
    for(const {node,next} of changes)node.definition=next
  }}
}
