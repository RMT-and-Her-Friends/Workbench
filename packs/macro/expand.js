import {actionIssue,definitionIssue} from './action.js'
import {branches,hasBinding,hasExecutable,walkBindings} from './action-links.js'
import {copyRunLimit} from './action-compose.js'

// Substitution is safe only for fixed values. A live binding must be evaluated
// once on entry, even when the body never uses it or uses it more than once.
function flatten(call,source,body){
  if(call.linkedPresetId!==undefined||call.mode==='async'||call.disabled||call.breakpoint||call.note!==undefined||call.saveAs||source.action?.output||
    Object.keys(call.drafts??{}).length||actionIssue(source.action,call.args)||
    Object.values(call.args).some(hasBinding)||!hasExecutable(body))return false
  const args=new Map(Object.entries(call.args))
  for(const input of source.action?.inputs??[]){
    if(!args.has(input.name)||input.type!=='json'&&args.get(input.name)===null)
      args.set(input.name,Object.hasOwn(input,'default')?input.default:null)
  }
  const writes=[]
  function resolve(ref,owner,key){
    const path=ref.$var
    if(typeof path!=='string'||!path.startsWith('参数.'))return false
    const name=path.slice('参数.'.length)
    if(name.includes('.')||!args.has(name)||hasBinding(args.get(name)))return false
    writes.push(()=>{owner[key]=structuredClone(args.get(name))})
    return true
  }
  function simple(n){
    if(n.saveAs||Object.keys(n.drafts??{}).length)return false
    if(n.kind==='group')return n.body.every(simple)
    if(n.kind==='tool')return Object.keys(n.args).every(k=>walkBindings(n.args[k],resolve,n.args,k))
    return n.kind==='comment'||n.kind==='target'
  }
  if(!body.every(simple))return false
  for(const write of writes)write()
  return true
}

export function copySteps(steps,uuid){
  const body=structuredClone(steps)
  function fresh(n){
    n.id=uuid()
    if(n.probe)fresh(n.probe)
    for(const list of Object.values(branches(n)))list.forEach(fresh)
  }
  body.forEach(fresh)
  return body
}

export function expandCall(call,source,uuid,{follow=false}={}){
  if(!source||source.kind!=='macro'||call.kind!=='call'||call.macroId!==source.id)
    throw new Error('找不到原宏，请重新选择。')
  if(!source.steps.length)throw new Error('原宏还没有步骤。')
  const issue=definitionIssue(source.action)
  if(issue)throw new Error('请先修正原动作 · '+issue)
  if(call.linkedPresetId!==undefined&&!source.action?.presets?.some(p=>p.id&&p.id===call.linkedPresetId))
    throw new Error('关联预设已失效，请重新选择或解除关联。')
  const body=copySteps(source.steps,uuid)
  if(!follow){
    function freeze(node){
      if(node.kind==='tool')delete node.inheritFields
      for(const list of Object.values(branches(node)))list.forEach(freeze)
    }
    body.forEach(freeze)
  }
  if(flatten(call,source,body))return body

  // The editable body owns its definition. Only nested calls keep references.
  const block={...structuredClone(call),kind:'inline',title:source.name,body}
  delete block.macroId
  delete block.maxRunSeconds
  copyRunLimit(source,block)
  if(source.action)block.action=structuredClone(source.action)
  return [block]
}

// Undo belongs to the inserted objects, never a stale numerical position.
export function expansionHistory(){
  let entries=new WeakMap()
  function clear(){entries=new WeakMap()}
  function expand(list,node,source,uuid,options){
    const index=list.indexOf(node)
    if(index<0)throw new Error('调用步骤已更改，请重新选择。')
    const added=expandCall(node,source,uuid,options)
    const snapshot=JSON.stringify(added)
    list.splice(index,1,...added)
    entries.set(added[0],{node,added,snapshot})
    return added[0]
  }
  function undoFor(list,first){
    const saved=entries.get(first)
    if(!saved)return
    const {added,node,snapshot}=saved
    const position=()=>{
      if(entries.get(first)!==saved)return -1
      const start=list.indexOf(first)
      return start>=0&&added.every((step,i)=>list[start+i]===step)?start:-1
    }
    if(position()<0)return
    return {
      original:node,edited:()=>JSON.stringify(added)!==snapshot,
      restore(){
        const start=position()
        if(start<0)return false
        list.splice(start,added.length,node)
        // General undo can put this exact copy back into the editor.
        return true
      }
    }
  }
  // The original call can be absent from both the editor and its undo stacks.
  function invalidate(first,stale,own,preview=false){
    const saved=entries.get(first)
    if(!saved||!stale(saved.node,own))return false
    if(!preview)entries.delete(first)
    return true
  }
  return {expand,undoFor,invalidate,clear}
}
