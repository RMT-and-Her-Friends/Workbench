import {stepTools,walkSteps} from './action-links.js'
import {bindingIssue,captureForm,toolIdentity as identity} from './tool-definition.js'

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
    function check(node,where,step,role,trigger){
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
        changes.push({item,node,where,step,next,spec,index:changes.length,
          key:referenceKey(item,node,step,role,trigger)})
    }
    for(const [i,rule] of (item.triggers??[]).entries()){
      if(rule.node)check(rule.node,'触发器 '+(i+1),null,'probe',rule)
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
  return {changes,issues,failures,apply(selected){
    const saved=[]
    for(const {node,next,index,spec,key,item,where} of changes){
      if(selected&&!selected.has(index))continue
      const before=fields(node)
      node.definition=next
      if(node.actionForm)captureForm(node,spec)
      saved.push({key,before,after:stamp(node),owner:item.id,where,tool:node.rawName})
    }
    return saved
  }}
}

// 只保留本次改写的定义，后续参数、分支、标题等均不从历史版本回填。
const fields=node=>({definition:node.definition,actionForm:node.actionForm})
const stamp=node=>JSON.stringify([fields(node),node.args,node.inheritFields,node.drafts])
function referenceKey(item,node,step,role,trigger){
  return JSON.stringify([item.id,trigger?'trigger':'step',trigger?.id??step?.id,role,
    role==='locator'?step.locators.indexOf(node):null,identity(node)])
}
export function undoMigration(items,saved){
  const current=new Map(),changes=[],conflicts=[]
  for(const item of items){
    if(item.kind!=='macro')continue
    function add(node,step,role,trigger){
      const key=referenceKey(item,node,step,role,trigger)
      current.set(key,current.has(key)?null:{node,item})
    }
    for(const rule of item.triggers??[])if(rule.node)add(rule.node,null,'probe',rule)
    walkSteps(item.steps,step=>stepTools(step,(node,role)=>{
      if(role!=='implicit')add(node,step,role)
    }))
  }
  for(const record of saved){
    const match=current.get(record.key)
    if(!match||stamp(match.node)!==record.after)conflicts.push(record)
    else changes.push({...match,record})
  }
  return {changes,conflicts,apply(){
    for(const {node,record} of changes){
      node.definition=record.before.definition
      if(record.before.actionForm)node.actionForm=record.before.actionForm
      else delete node.actionForm
    }
  }}
}
