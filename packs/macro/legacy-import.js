import {convertSteps} from './legacy-steps.js'
import {hasExecutable,walkSteps} from './action-links.js'
import {variableLinks} from './variable-links.js'
import {convertTrigger} from './legacy-trigger.js'
import {terms,unary} from './predicate.js'

function unique(names,base) {
  let value=base
  for(let i=2;names.has(value);i++)value=base+' '+i
  names.add(value)
  return value
}

// Index the detached graph once. Keep the original binding for each field so
// changing a choice never rewrites literals or chains two renames together.
function legacyVariables(macros){
  const links=variableLinks(macros,(link,obj,key)=>{
    if(link.scope!=='shared')return
    const suffix=obj[key]===link.name?null:obj[key].slice(link.path.length)
    ;(link.fields??=[]).push({obj,key,suffix})
  }).filter(link=>link.scope==='shared')
  const conflicts=new Map()
  function apply(link,name){
    for(const {obj,key,suffix} of link.fields)obj[key]=suffix===null?name:'共享.'+name+suffix
  }
  function recheck(items,sharedNames){
    if(!links.length)return false
    const taken=new Set(sharedNames)
    for(const link of variableLinks(items))if(link.scope==='shared')taken.add(link.name)
    const used=new Set([...taken,...links.map(link=>link.name)])
    let changed=false
    for(const link of links){
      const {name}=link
      const prior=conflicts.get(name)
      if(!taken.has(name)){
        if(prior){
          conflicts.delete(name)
          apply(link,name)
          changed=true
        }
        continue
      }
      let alternative=name+'_导入'
      for(let i=2;used.has(alternative);i++)alternative=name+'_导入'+i
      used.add(alternative)
      if(prior?.alternative===alternative)continue
      conflicts.set(name,{link,alternative,shared:false})
      apply(link,alternative)
      changed=true
    }
    return changed
  }
  function share(name,enabled){
    const conflict=conflicts.get(name)
    conflict.shared=enabled
    apply(conflict.link,enabled?name:conflict.alternative)
  }
  function selectedVariables(selected){
    const result=[],sharedNames=[]
    for(const link of links){
      const {name}=link
      const conflict=conflicts.get(name)
      if(!conflict){
        if(link.refs.some(ref=>selected.has(ref.item)))sharedNames.push(name)
        continue
      }
      const {alternative,shared}=conflict
      const kinds=new Set()
      for(const ref of link.refs)if(selected.has(ref.item))for(const kind of ref.kinds)kinds.add(kind)
      if(!kinds.size)continue
      result.push({name,alternative,shared,kinds:[...kinds]})
      if(!shared)sharedNames.push(alternative)
    }
    return {conflicts:result,sharedNames}
  }
  return {share,recheck,selectedVariables}
}

// In old configurations ordering coerced numeric text, and != ignored case.
// Keep both branches editable, but only enable a converted comparison when
// the operand types are known. Nested or conditional writes do not prove a type.
function comparisonIssue(steps){
  const numbers=new Set()
  const numeric=value=>typeof value==='number'||numbers.has(value?.$var)
  let issue=''
  walkSteps(steps,(step,order,disabled)=>{
    if(issue||disabled)return false
    // A later write can reach the first comparison on the next turn. A call
    // can change any shared value, even through another nested macro.
    if(step.kind==='flow'&&step.rawName==='repeat_count'&&step.args.count>1){
      walkSteps(step.branches.body,(inner,_,inactive)=>{
        if(inactive||!numbers.size)return false
        if(inner.kind==='call')numbers.clear()
        if(inner.kind==='variable')numbers.delete('共享.'+inner.name)
      })
    }
    if(step.kind==='call')numbers.clear()
    if(step.kind==='variable'){
      const path='共享.'+step.name
      if(!order.includes('.')&&step.op==='set'&&numeric(step.value))numbers.add(path)
      else numbers.delete(path)
    }
    if(step.kind!=='if')return
    for(const term of terms(step)){
      if(unary(term))continue
      const {op,left,right}=term
      if(numbers.has(left)&&numeric(right))continue
      if(op==='ne')issue='旧版文本不等判断忽略大小写，请核对「不等于」的分支。'
      else if(op!=='eq'||typeof right!=='string')issue='旧版可能把数字文本转为数值，请核对比较两侧的变量类型。'
    }
  })
  return issue
}

// Deliberately build a separate graph. No command can resolve into an existing
// macro by guessing its name or ID, including when importing the same file twice.
export function planLegacy({data,filename,items,tools,uuid,sharedNames=[]}){
  const {macros:rows,files,warnings}=data
  if(!rows.length)throw new Error('旧配置中没有可导入的宏。')
  const base=filename.replace(/\.(rmt|toml|ini)$/i,'').trim()
  const label=!base||/^MacroFile$/i.test(base)?'旧版宏':'旧版 · '+base
  const names=new Set(items.filter(m=>!m.parent).map(m=>m.name))
  const root={kind:'folder',id:uuid(),parent:null,name:unique(names,label)}
  const folders=new Map([[root.id,root]])
  const children=new Map(),siblings=new Map()
  function create(kind,parent,title){
    if(!siblings.has(parent))siblings.set(parent,new Set())
    const name=unique(siblings.get(parent),title.trim()||(kind==='macro'?'未命名宏':'未命名模块'))
    return {kind,parent,id:uuid(),name}
  }
  const ids=new Map(),aliases=new Map()
  const entries=rows.map(row=>{
    let parent=root.id
    const parts=[]
    if(row.folderKeys?.length!==row.folders.length)throw new Error('旧配置缺少文件夹标识。')
    for(const [i,title] of row.folders.entries()){
      const path=JSON.stringify([parent,row.folderKeys[i]])
      if(!children.has(path)){
        const folder=create('folder',parent,title)
        folders.set(folder.id,folder)
        children.set(path,folder.id)
      }
      parent=children.get(path)
      parts.push(folders.get(parent).name)
    }
    const item=create('macro',parent,row.name)
    if(!row.key||ids.has(row.key))throw new Error('旧配置的宏标识缺失或重复。')
    ids.set(row.key,item.id)
    const serial=String(row.meta.Serial??'').trim()
    if(serial&&serial!=='-1')aliases.set(serial,aliases.has(serial)?null:item.id)
    return {item,path:[...parts,item.name].join(' / '),refs:new Set(),callers:[]}
  })
  for(const [key,id] of aliases){
    if(ids.has(key)&&ids.get(key)!==id)ids.delete(key)
    else if(id)ids.set(key,id)
  }
  const index=new Map(entries.map(e=>[e.item.id,e]))
  // Numbered commands can reference the same large text repeatedly. Bound
  // the expanded graph as well as the source archive, before building the UI.
  const encoder=new TextEncoder()
  let count=0,remainingBytes=16*1024*1024
  for(const [i,entry] of entries.entries()){
    const row=rows[i]
    const result=convertSteps(row,{files,tools,uuid,ids,rows})
    remainingBytes-=encoder.encode(JSON.stringify(result)).length
    if(remainingBytes<0)throw new Error('转换后超过 16 MiB，请从旧版分批导出。')
    entry.warnings=[...new Set(result.warnings)]
    entry.item.steps=result.steps
    entry.review=result.unsupported>0
    if(!row.source.trim()){
      entry.review=true
      entry.warnings.push('旧宏正文为空，请核对执行前、正常结束后或终止时的操作。')
    }
    convertTrigger(row,entry,uuid,files)
    const issue=comparisonIssue(result.steps)
    if(issue){
      entry.review=true
      entry.warnings.push(issue)
    }
    walkSteps(result.steps,node=>{
      if(++count>50000)throw new Error('转换后超过 5 万步，请从旧版分批导出。')
      if(node.kind==='call'){
        const target=index.get(node.macroId)
        if(!target)throw new Error('发现无效的子宏引用，请核对旧配置。')
        entry.refs.add(target)
      }
    })
    entry.remaining=entry.refs.size
    for(const target of entry.refs)target.callers.push(entry)
  }

  // Resolve leaves first. Block both incomplete macros and their callers,
  // including cycles, instead of running the remainder of a broken workflow.
  const ready=entries.filter(e=>!e.remaining)
  for(const target of ready)if(target.callers.length&&!hasExecutable(target.item.steps)){
    target.review=true
    target.warnings.push('此子宏没有可执行的步骤，请核对调用关系。')
  }
  for(const target of ready)for(const caller of target.callers){
    if(target.review)caller.review=true
    caller.remaining--
    if(!caller.remaining)ready.push(caller)
  }
  for(const entry of entries){
    const {item,remaining}=entry
    if(remaining){
      entry.review=true
      entry.warnings.push('存在循环调用，请检查子宏关系。')
    }else if([...entry.refs].some(e=>e.review))entry.warnings.push('依赖的子宏需要核对。')
    if(entry.review){
      item.steps=[{kind:'group',id:uuid(),disabled:true,title:'待核对 · 修正后再启用',
        note:entry.warnings.join('\n').slice(0,4096),body:item.steps}]
    }else if(entry.warnings.length){
      item.steps.unshift({kind:'comment',id:uuid(),note:entry.warnings.join('\n').slice(0,4096)})
    }
  }

  const {share,recheck,selectedVariables}=legacyVariables(entries.map(e=>e.item))
  recheck(items,sharedNames)
  function selection(ids){
    const selected=new Set(entries.filter(e=>ids.has(e.item.id)))
    const parents=new Set()
    for(const entry of selected){
      for(const child of entry.refs)selected.add(child)
      let parent=entry.item.parent
      while(parent&&!parents.has(parent)){
        parents.add(parent)
        parent=folders.get(parent).parent
      }
    }
    const macros=entries.filter(e=>selected.has(e)).map(e=>e.item)
    return {macros,root:macros[0],items:[...[...folders.values()].filter(f=>parents.has(f.id)),...macros],
      ...selectedVariables(new Set(macros))}
  }
  return {root,entries,warnings,selection,share,recheck}
}
