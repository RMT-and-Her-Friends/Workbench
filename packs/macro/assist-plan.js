import {walkSteps,findCalls} from './action-links.js'
import {variableLinks} from './variable-links.js'
import {samePreview} from './assistance-service.js'
import {actionKey as keyOf,savedDefinition} from './tool-definition.js'

const own=(o,key)=>Object.hasOwn(o,key)
const record=o=>!!o&&typeof o==='object'&&!Array.isArray(o)
const safeKey=k=>!['__proto__','prototype','constructor'].includes(k)
const name=s=>typeof s==='string'&&s&&s.length<=128&&s.trim()===s&&safeKey(s)&&!/[.\p{Cc}]/u.test(s)
const usable=t=>!t.blocked&&(t.flow||t.macro)&&t.macro?.trigger?.mode!=='event'
const editable=n=>['tool','flow','return'].includes(n.kind)||n.kind==='variable'&&!['delete','read'].includes(n.op)
function check(ok,message='宏服务返回的步骤格式无效。'){
  if(!ok)throw new Error(message)
}
function only(obj,keys){
  check(record(obj)&&Object.keys(obj).every(k=>keys.includes(k)),'建议中包含未允许的字段。')
}
function checkData(v,depth=0){
  check(depth<=32,'建议内容嵌套过深。')
  if(typeof v==='number')check(Number.isFinite(v)&&(!Number.isInteger(v)||Number.isSafeInteger(v)),'数值超出可用范围。')
  if(!v||typeof v!=='object')return
  if(own(v,'$var'))check(Object.keys(v).length===1&&typeof v.$var==='string'&&v.$var.split('.').every(name),'变量引用无效。')
  for(const [key,value] of Object.entries(v)){
    check(safeKey(key),'参数包含保留字段。')
    checkData(value,depth+1)
  }
}

// Descriptions are data. Saved definitions and selection identities stay local.
function describeTool(t){
  const props=t.parameters?.properties??{}
  const fields=Object.fromEntries(Object.entries(props).map(([key,rule])=>{
    const {type,title,enum:choices,minimum,maximum,const:fixed}=rule??{}
    return [key,{type,title,enum:choices,minimum,maximum,const:fixed}]
  }))
  const out={action:keyOf(t),title:t.title,fields,required:t.parameters?.required,
    results:Object.keys(t.outputSchema?.properties??{})}
  if(t.flow)out.branches=Object.keys(t.flow.branches)
  if(t.flow?.each)out.itemAs='本轮'
  return out
}
function facts(item,items){
  const names=new Map(items.filter(m=>m.kind==='macro').map(m=>[m.id,m.name]))
  const variables=variableLinks([item]).map(v=>({
    path:v.path,branch:v.branch||undefined,ambiguous:v.ambiguous,
    uses:v.refs.map(r=>({order:r.order,kinds:r.kinds,disabled:r.disabled||undefined})),
  }))
  const calls=[]
  walkSteps(item.steps,(n,order,disabled)=>{
    if(n.kind==='call')calls.push({order,disabled,mode:n.mode||'sync',target:names.get(n.macroId)??null})
  })
  const callers=findCalls(items,item).map(({owner,order,disabled})=>({name:owner.name,order,disabled}))
  return {variables,calls,callers}
}

// Avoid enabling unattended changes through an indirect caller. The same
// guard is checked before preview and at commit, independent of job state.
export function automaticCaller(item,items){
  const parents=new Map()
  for(const m of items)if(m.kind==='macro')walkSteps(m.steps,(n,_,disabled)=>{
    if(disabled||n.kind!=='call')return
    if(!parents.has(n.macroId))parents.set(n.macroId,[])
    parents.get(n.macroId).push(m)
  })
  const pending=new Set([item])
  for(const m of pending){
    if(m.triggers?.some(t=>t.enabled))return m
    for(const parent of parents.get(m.id)??[])pending.add(parent)
  }
}

export function reviewContext({mode,item,items,selected,tools,instruction,details,failure}){
  const steps=[],targets=[],catalog=new Map()
  if(mode==='draft'||mode==='edit'){
    for(const spec of tools)if(usable(spec)&&(!spec.flow?.probe||mode==='edit'))catalog.set(keyOf(spec),spec)
  }
  if(mode!=='draft')walkSteps(item.steps,(n,order,disabled)=>{
    if(mode==='edit'&&!selected.has(n))return
    const action=['tool','flow'].includes(n.kind)?keyOf(n):n.kind
    const row={index:steps.length+1,order,action,disabled:disabled||undefined}
    if(mode==='edit'){
      check(editable(n),'选区中有不支持修改的步骤，请只选工具、流程、变量赋值或返回步骤。')
      check(!Object.keys(n.drafts??{}).length,'请先修正第 '+order+' 步尚未完成的输入。')
      if(n.kind==='tool'||n.kind==='flow')check(catalog.has(action),'第 '+order+' 步对应的工具未启用。')
    }
    if(n.kind==='variable')row.op=n.op
    if(mode==='inspect'&&n.saveAs)row.saveAs=n.saveAs
    if(details){
      if(n.kind==='tool'||n.kind==='flow')row.args=structuredClone(n.args)
      else if(editable(n))row.value=structuredClone(n.value)
    }
    steps.push(row)
    targets.push(n)
  })
  if(mode==='edit')check(targets.length>0&&targets.length<=64,'请先选中 1 至 64 个可修改的步骤。')
  const actions=mode==='draft'?[...catalog.keys()]:mode==='edit'?[...new Set(steps.map(s=>s.action).filter(a=>catalog.has(a)))]:[]
  const context={mode,instruction:instruction.trim(),steps,catalog:actions.map(key=>describeTool(catalog.get(key)))}
  if(mode==='inspect')context.relations=facts(item,items)
  if(mode==='diagnose'){
    check(failure,'当前宏没有可分析的失败记录。')
    context.failure=failure
  }
  return {context,targets,catalog}
}

// Display a change to the current working copy. The macro service has already
// resolved the tool definitions, defaults, branch nodes and result bindings.
// A mismatched reply cannot replace a different selection or hidden field.
export function planReview({context,targets,catalog},plan,issue){
  if(!plan)return
  checkData(plan)
  const rows=[]
  function validate(n){
    const problem=issue(n)
    if(problem)throw new Error(problem)
  }
  if(context.mode==='draft'){
    only(plan,['append'])
    const nodes=plan.append,ids=new Set()
    check(Array.isArray(nodes)&&nodes.length>0)
    walkSteps(nodes,(node,order)=>{
      check(typeof node.id==='string'&&node.id&&!ids.has(node.id)&&ids.size<64)
      ids.add(node.id)
      const common=['id','kind']
      if(node.kind==='tool'||node.kind==='flow'){
        const spec=catalog.get(keyOf(node))
        check(spec&&!!spec.flow===(node.kind==='flow')&&node.definition===savedDefinition(spec))
        only(node,[...common,'plugin','server','rawName','title','definition','args','saveAs',
          ...(spec.flow?['branches','itemAs']:[])])
        check(record(node.args)&&Object.keys(node.args).every(k=>own(spec.parameters?.properties??{},k)))
        if(own(node,'saveAs'))check(name(node.saveAs))
        if(spec.flow){
          const keys=Object.keys(spec.flow.branches)
          only(node.branches,keys)
          check(keys.every(k=>Array.isArray(node.branches[k])))
        }
      }else if(node.kind==='variable'){
        only(node,[...common,'scope','op','name','value'])
        check(node.scope==='macro'&&node.op==='set'&&name(node.name)&&own(node,'value'))
      }else if(node.kind==='if'){
        only(node,[...common,'left','op','right','then','else'])
        check(Array.isArray(node.then)&&Array.isArray(node.else))
      }else{
        only(node,[...common,'value'])
        check(node.kind==='return'&&own(node,'value'))
      }
      validate(node)
      rows.push({order,after:node})
    })
    return {rows,apply(item){item.steps.push(...nodes)}}
  }
  check(context.mode==='edit')
  only(plan,['replacements'])
  check(Array.isArray(plan.replacements))
  const seen=new Set()
  for(const change of plan.replacements){
    only(change,['index','id','field','value'])
    const {index,id,field,value}=change
    check(Number.isInteger(index)&&!seen.has(index)&&own(change,'value'))
    seen.add(index)
    const before=targets[index-1]
    check(before&&id===before.id,'宏步骤已变化，请重新预览。')
    const args=['tool','flow'].includes(before.kind)
    check(field===(args?'args':'value'))
    if(args){
      const spec=catalog.get(keyOf(before))
      check(spec&&record(value)&&Object.keys(value).every(k=>own(spec.parameters?.properties??{},k)))
      check(Object.keys(before.args).every(k=>own(value,k)),'建议不能删除未提及的参数。')
    }
    const after={...before,[field]:value}
    validate(after)
    rows.push({order:context.steps[index-1].order,before,after,field})
  }
  if(!rows.length)return
  return {rows,apply(){
    for(const {before,after,field} of rows)before[field]=after[field]
  }}
}

export async function acceptedPlan(review,preview,issue){
  check(typeof preview.adopt==='function'&&Array.isArray(preview.selection))
  const result=await preview.adopt(preview.selection)
  check(samePreview(result,preview.plan),'拟应用的更改与预览不一致，请重新核对。')
  return planReview(review,result,issue)
}
