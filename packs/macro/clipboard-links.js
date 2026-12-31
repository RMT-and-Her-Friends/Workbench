import {actionIssue,inputTypeLabel} from './action.js'
import {remap} from './action-links.js'
import {branches,editableReferences,walkSteps} from './step-links.js'
import {resultShadows} from './variable-links.js'

const own=(obj,key)=>obj&&Object.hasOwn(obj,key)?obj[key]:undefined
const inputs=owner=>owner?.action?.inputs??[]
const describe=owner=>owner&&{id:owner.id,name:owner.name,inputs:inputs(owner)}
const contract=p=>JSON.stringify([p.type,!!p.required,p.options,Object.hasOwn(p,'default'),p.default])

// Inspect selected nodes in their actual frame. A detached list would forget
// preceding results called 参数 or 共享. An inline action owns its body and
// output, but its argument expressions still belong to the enclosing frame.
function inspect(item,nodes,visit){
  const selected=new Set()
  walkSteps(nodes,n=>{selected.add(n)})
  let count=0
  function frame(owner,prefix=''){
    const steps=owner===item?item.steps:owner.body
    const shadows=resultShadows({steps,action:owner.action})
    const scope={macro:item.id,inline:owner===item?null:owner.id,inputs:inputs(owner)}
    function read(site,order){
      return (path,obj,key)=>{
        if(typeof path!=='string')return
        const [root,name]=path.split('.',2)
        if(root!=='参数'&&!(root==='共享'&&name))return
        visit({root,name,path,order,shadow:shadows.get(site)?.get(root),
          scope:root==='参数'&&!selected.has(owner)?scope:null},obj,key)
      }
    }
    walkSteps(steps,(n,order)=>{
      if(selected.has(n)){
        count++
        editableReferences(n,read(n,order))
        if(n.kind==='variable'&&n.scope==='shared'&&n.name)
          visit({root:'共享',name:n.name,path:n.name,order,target:true},n,'name')
        if(n.kind==='flow'&&n.feedback)for(const [key,list] of Object.entries(branches(n)))
          read(list,order)(own(n.feedback,key),n.feedback,key)
      }
      if(n.kind==='inline'){
        frame(n,order+'.A')
        return false
      }
    },prefix)
    if(selected.has(owner)&&owner.action?.output)
      read(owner.action,prefix+' · 返回值')(owner.action.output,owner.action,'output')
  }
  frame(item)
  if(count!==selected.size)throw new Error('步骤位置已变化，请重新选择。')
}

export function snapshotClipboard(nodes,item,{lookupMacro,getBindings=()=>({})}){
  const {shared,revision}=getBindings(),targets=new Map(),refs=[]
  walkSteps(nodes,n=>{
    if(n.kind==='call'&&!targets.has(n.macroId))targets.set(n.macroId,describe(lookupMacro(n.macroId)))
  })
  inspect(item,nodes,ref=>{
    if(ref.root==='共享'&&!ref.shadow)ref.id=own(shared,ref.name)
    refs.push(ref)
  })
  return structuredClone({source:item.id,revision,nodes,targets,refs})
}

// Only return insertable steps once every choice has been resolved. Replaying
// the same snapshot is safe after cancel, rollback, or another target rename.
export function resolveClipboard(clip,{item,list,index,lookupMacro,getBindings=()=>({}),targets=()=>[]},choices=new Map()){
  const {shared={}}=getBindings()
  const current=Object.entries(shared),byId=new Map(current.map(([name,id])=>[id,name]))
  const nodes=structuredClone(clip.nodes),questions=[],errors=[],evidence=new Set()
  const dest=structuredClone({item,list})
  dest.list.splice(index,0,...nodes)
  let pending=false,group
  function ask(text,options=[['yes','确认使用当前定义']]){
    const key=JSON.stringify([group,text])
    questions.push({key,text,options})
    const value=choices.get(key)
    if(options.some(([id])=>id===value))return value
    pending=true
  }
  function optionsFor(params){
    return params.map(p=>[p.name,p.name+' · '+inputTypeLabel(p.type)])
  }
  // A call's valid args and unfinished editor rows may share a binding
  // object. Read every original path before rewriting any of them.
  const edits=[]
  let i=0
  inspect(dest.item,nodes,(next,obj,key)=>{
    const prev=clip.refs[i++]
    group='ref'+i
    if(!prev||prev.path!==next.path)throw new Error('粘贴位置已改变，请重新选择。')
    if(prev.shadow&&next.shadow)return
    const shadow=prev.shadow!==next.shadow||prev.shadow===false
    const label='步骤 '+next.order+' · 「'+prev.path+'」'+(shadow?'存在同名结果，':' · ')
    if(next.shadow){
      ask(label+'粘贴后将改为读取步骤结果。')
      return
    }
    let name
    if(prev.root==='共享'){
      const id=own(shared,prev.name)
      if(!shadow&&!prev.id&&!id)return
      if(!shadow)name=byId.get(prev.id)
      if(!name){
        evidence.add(current)
        const options=current.map(([key])=>[key,'共享.'+key])
        if(!id)options.push([prev.name,'重新使用原名「'+prev.name+'」'])
        name=ask(label+'请重新指定共享变量。',options)
      }
      evidence.add(JSON.stringify([name,own(shared,name)]))
    }else{
      if(!prev.scope)return
      const a=prev.scope,b=next.scope
      const same=a.macro===b.macro&&a.inline===b.inline
      evidence.add(b)
      if(!prev.name){
        if(shadow||!same||a.inputs.length!==b.inputs.length||
            a.inputs.some(p=>!p.id||!b.inputs.some(q=>q.id===p.id&&q.name===p.name&&contract(q)===contract(p))))
          ask(label+'读取整个参数对象，字段或来源已变化，请核对后续读取。')
        return
      }
      const old=a.inputs.find(p=>p.name===prev.name)
      const match=!shadow&&same&&old?.id&&b.inputs.find(p=>p.id===old.id)
      if(!shadow&&!old&&!b.inputs.some(p=>p.name===prev.name))return
      if(match&&contract(old)===contract(match))name=match.name
      else{
        const options=optionsFor(b.inputs)
        if(!b.inputs.some(p=>p.name===prev.name))options.push([prev.name,'保留额外参数「'+prev.name+'」'])
        name=ask(label+'请重新指定调用方的参数。',options)
      }
    }
    if(name)edits.push([obj,key,prev.target?name:prev.root+'.'+name+prev.path.slice(prev.root.length+1+prev.name.length)])
  })
  if(i!==clip.refs.length)throw new Error('粘贴位置已改变，请重新选择。')
  for(const [obj,key,name] of edits)obj[key]=name

  walkSteps(nodes,(n,order)=>{
    if(n.kind!=='call')return
    const old=clip.targets.get(n.macroId)
    group='target'+order
    const where='粘贴步骤 '+order+' · '+(old?.name||n.macroId||'未选择宏')
    let target=lookupMacro(n.macroId)
    if(!old||target?.kind!=='macro'||target.id===item.id){
      const options=[...targets()]
      for(const [id] of options)evidence.add(lookupMacro(id))
      const id=ask(where+' · 请重新选择目标宏。',options)
      if(!id)return
      target=lookupMacro(id)
      if(target?.kind!=='macro'||target.id===item.id)return errors.push(where+' · 目标宏不可用。')
      n.macroId=id
    }
    group='call'+order+':'+n.macroId
    evidence.add(target)
    const before=old?.inputs??[],after=inputs(target)
    const rows=n.drafts?.call??[]
    const keys=new Set([...Object.keys(n.args??{}),...Object.keys(n.drafts?.action??{}),...rows.map(r=>r.name)])
    const names=new Map(),taken=new Set()
    let resolved=true
    for(const key of keys){
      const input=before.find(p=>p.name===key)
      const match=target.id===old?.id&&input?.id&&after.find(p=>p.id===input.id)
      let name=key
      if(match&&contract(input)===contract(match))name=match.name
      else if(input||after.some(p=>p.name===key)){
        const value=own(n.drafts?.action,key)??(Object.hasOwn(n.args??{},key)?n.args[key]:rows.find(r=>r.name===key)?.value)
        const options=optionsFor(after)
        if(!after.some(p=>p.name===key))options.push([key,'保留额外参数「'+key+'」'])
        else if(!input){
          let free=key+'_额外'
          while(keys.has(free)||after.some(p=>p.name===free))free+='_'
          options.push([free,'保留为额外参数「'+free+'」'])
        }
        name=ask(where+' · 原参数「'+key+'」 = '+JSON.stringify(value)+'，请重新指定。',options)
        if(!name){resolved=false;continue}
      }
      if(taken.has(name))errors.push(where+' · 多个值指向「'+name+'」，请分别指定。')
      taken.add(name)
      if(key!==name)names.set(key,name)
    }
    if(!resolved||errors.length)return
    for(const p of before){
      if(!Object.hasOwn(p,'default')||Object.hasOwn(n.args??{},p.name))continue
      if(target.id!==old.id||!p.id||!after.some(q=>q.id===p.id))
        ask(where+' · 原参数「'+p.name+'」的默认值 '+JSON.stringify(p.default)+' 已不再沿用。')
    }
    if(n.args)n.args=remap(n.args,names,where)
    if(n.drafts?.action)n.drafts.action=remap(n.drafts.action,names,where)
    for(const row of rows)if(names.has(row.name))row.name=names.get(row.name)
    if(n.linkedPresetId!==undefined&&target.id!==old?.id){
      ask(where+' · 更换目标宏将解除原预设关联，请重新核对参数。')
      delete n.linkedPresetId
    }
    const issue=actionIssue(target.action,n.args,true,n.linkedPresetId)
    if(issue)ask(where+' · '+issue+'。粘贴为待修正的步骤，运行前需要补全参数。')
    for(const p of after){
      if(Object.hasOwn(n.args??{},p.name)&&(p.type==='json'||n.args[p.name]!==null))continue
      const prior=target.id===old?.id&&before.find(q=>q.id&&q.id===p.id)
      if(prior?contract(prior)!==contract(p):Object.hasOwn(p,'default'))
        ask(where+' · 「'+p.name+'」的默认值或约束已变化，请核对。')
    }
  })
  const stamp=JSON.stringify([questions,Array.from(evidence,v=>v?.kind==='macro'?describe(v):v)])
  return {nodes:pending||errors.length?null:nodes,questions,errors,stamp}
}
