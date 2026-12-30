import {stepTools,walkSteps} from './action-links.js'
import {bindingIssue,toolIdentity as identity} from './tool-definition.js'

// Keep executable references separate from arbitrary JSON in args, notes, etc.
// Never infer equivalence from a name, a plugin version, or a compatible shape.
export function definitionMigration(items,tools,plugin){
  const catalog=new Map(),changes=[],issues=[],failures=[]
  for(const spec of tools){
    const key=identity(spec)
    catalog.set(key,catalog.has(key)?null:spec)
  }
  for(const item of items){
    if(item.kind!=='macro')continue
    function check(node,where,step,role){
      if(plugin&&node.plugin!==plugin)return
      const spec=catalog.get(identity(node))
      if(node===step&&step.kind==='tool'&&spec?.readOnly!==true){
        const policy=step.failure
        const impact=[]
        if(policy?.retries>0)impact.push('仅确认未派发时重试')
        if(policy?.ignore&&!policy.continueOnUnknown)impact.push('忽略失败不再放行未知结果')
        if(impact.length)failures.push({item,node,where,step,reason:impact.join('，')})
      }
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
  return {changes,issues,failures,apply(){
    for(const {node,next} of changes)node.definition=next
  }}
}
