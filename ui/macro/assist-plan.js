import {walkSteps,findCalls} from './action-links.js'
import {variableLinks} from './variable-links.js'
import {defaults} from './fields.js'
import {savedDefinition} from './tool-definition.js'

const own=(o,key)=>Object.hasOwn(o,key)
const record=o=>!!o&&typeof o==='object'&&!Array.isArray(o)
const keyOf=t=>[t.plugin,t.server,t.rawName].join('/')
const safeKey=k=>!['__proto__','prototype','constructor'].includes(k)
const name=s=>typeof s==='string'&&s&&s.length<=128&&s.trim()===s&&safeKey(s)&&!/[.\p{Cc}]/u.test(s)
const usable=t=>!t.blocked&&(t.flow||t.macro)&&t.macro?.trigger?.mode!=='event'
const editable=n=>['tool','flow','return'].includes(n.kind)||n.kind==='variable'&&!['delete','read'].includes(n.op)
function check(ok,message='模型建议中的步骤格式无效。'){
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

// A model can only name a published tool. Keep definitions, identities and
// executable nodes on this side of the transport.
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

function params(spec,args){
  check(record(args)&&Object.keys(args).every(k=>own(spec.parameters?.properties??{},k)),'工具名称或参数不在当前动作定义中。')
  return args
}
function draft(list,catalog,uuid){
  let count=0
  function build(arr,depth){
    check(Array.isArray(arr)&&depth<=8,'步骤分支无效或超过 8 层。')
    return arr.map(o=>{
      check(++count<=64&&record(o)&&typeof o.action==='string','草稿格式无效或超过 64 步。')
      const id=uuid()
      if(o.action==='set'){
        only(o,['action','name','value'])
        check(name(o.name)&&own(o,'value'))
        return {id,kind:'variable',scope:'macro',op:'set',name:o.name,value:o.value}
      }
      if(o.action==='return'){
        only(o,['action','value'])
        check(own(o,'value'))
        return {id,kind:'return',value:o.value}
      }
      if(o.action==='if'){
        only(o,['action','left','op','right','then','else'])
        check(own(o,'right')&&typeof o.op==='string'&&typeof o.left==='string')
        return {id,kind:'if',left:o.left,op:o.op,right:o.right,
          then:build(o.then,depth+1),else:build(o.else,depth+1)}
      }
      const spec=catalog.get(o.action)
      check(spec&&!spec.flow?.probe,'未知或不可用的动作。')
      only(o,spec.flow?['action','args','saveAs','branches']:['action','args','saveAs'])
      const {plugin,server,rawName,title}=spec
      const node={id,kind:'tool',plugin,server,rawName,title:title||rawName,definition:savedDefinition(spec),
        args:{...defaults(spec),...params(spec,o.args)}}
      if(own(o,'saveAs')){
        check(name(o.saveAs),'请检查结果名称。')
        node.saveAs=o.saveAs
      }
      if(spec.flow){
        const keys=Object.keys(spec.flow.branches)
        only(o.branches,keys)
        node.kind='flow'
        node.branches=Object.fromEntries(keys.map(k=>[k,build(o.branches[k],depth+1)]))
        if(spec.flow.each)node.itemAs='本轮'
      }
      return node
    })
  }
  return build(list,1)
}

export function planReview(review,answer,uuid,issue){
  const {context,targets,catalog}=review
  const mode=context.mode
  checkData(answer)
  only(answer,mode==='draft'?['summary','steps']:mode==='edit'?['summary','changes']:['summary'])
  const body=mode==='draft'?answer.steps:answer.changes
  if(body===undefined)return
  check(Array.isArray(body)&&body.length<=64)
  if(!body.length)return
  const rows=[]
  function validate(n){
    const problem=issue(n)
    if(problem)throw new Error(problem)
  }
  if(mode==='draft'){
    const nodes=draft(body,catalog,uuid)
    walkSteps(nodes,(node,order)=>{
      validate(node)
      rows.push({order,after:node})
    })
    return {rows,apply(item){item.steps.push(...nodes)}}
  }
  const seen=new Set()
  for(const change of body){
    check(record(change)&&Number.isInteger(change.index)&&!seen.has(change.index),'修改序号无效或重复。')
    seen.add(change.index)
    const before=targets[change.index-1]
    check(before,'不可修改未选中的步骤。')
    const args=['tool','flow'].includes(before.kind),field=args?'args':'value'
    only(change,['index',field])
    check(own(change,field))
    const next=args?{...before.args,...params(catalog.get(keyOf(before)),change.args)}:change.value
    if(JSON.stringify(before[field])===JSON.stringify(next))continue
    const after={...before,[field]:next}
    validate(after)
    rows.push({order:context.steps[change.index-1].order,before,after,field})
  }
  if(!rows.length)return
  return {rows,apply(){
    for(const {before,after,field} of rows)before[field]=after[field]
  }}
}
