import {stepTools,walkSteps} from './action-links.js'
import {bindingIssue,toolIdentity as identity} from './tool-definition.js'

// Keep executable references separate from arbitrary JSON in args, notes, etc.
// Never infer equivalence from a name, a plugin version, or a compatible shape.
export function definitionMigration(items,tools,plugin){
  const catalog=new Map(),changes=[],issues=[]
  for(const spec of tools){
    const key=identity(spec)
    catalog.set(key,catalog.has(key)?null:spec)
  }
  for(const item of items){
    if(item.kind!=='macro')continue
    function check(node,where,step,role){
      if(plugin&&node.plugin!==plugin)return
      const spec=catalog.get(identity(node))
      const issue=reason=>issues.push({item,node,where,step,reason})
      if(!spec||spec.blocked)return issue('工具不可用或名称冲突')
      if(!node.definition)return issue('未记录原定义')
      if(bindingIssue(node,spec,role))return issue('需核对定义')
      const next=spec.macroDefinition
      if(typeof next==='string'&&next&&node.definition!==next)
        changes.push({item,node,where,step,next})
    }
    for(const [i,rule] of (item.triggers??[]).entries()){
      if(rule.node)check(rule.node,'触发器 '+(i+1),null,'probe')
    }
    walkSteps(item.steps,(step,order)=>{
      const where='步骤 '+order
      stepTools(step,(node,role)=>{
        if(role==='implicit')return
        const suffix=role==='probe'?' · 检测':role==='locator'?' · 定位':''
        check(node,where+suffix,step,role)
      })
    })
  }
  return {changes,issues,apply(){
    for(const {node,next} of changes)node.definition=next
  }}
}
