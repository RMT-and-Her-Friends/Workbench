import {branches,findCalls,walkSteps} from './action-links.js'
import {expansionHistory} from './expand.js'
import {variableLinks} from './variable-links.js'

// Version only step data. Keep the live step objects for expansion/repair
// bookmarks, and share unchanged subtrees between consecutive revisions.
function same(a,b){
  return a.length===b.length&&a.every((v,i)=>v===b[i])
}
function snapshot(list,cache,editedRoot){
  return list.map(node=>{
    const prev=cache.get(node)
    // Typing into a field only changes the subtree containing that field.
    if(editedRoot&&node.id!==editedRoot&&prev)return prev
    const state={...node},children=[]
    if(node.kind==='flow')state.branches=Object.create(null)
    for(const [key,steps] of Object.entries(branches(node))){
      const target=node.kind==='flow'?state.branches:state
      target[key]=[]
      children.push(snapshot(steps,cache))
    }
    const text=JSON.stringify(state)
    if(prev?.text===text&&children.every((list,i)=>same(prev.children[i],list)))return prev
    const next={node,text,children}
    if(node.kind==='call')next.macroId=node.macroId
    if(node.kind==='inline')next.inline=true
    cache.set(node,next)
    return next
  })
}

function restore(version,cache){
  // Without a cache, read a detached version for binding analysis.
  const {text,children}=version
  let node=JSON.parse(text)
  if(cache){
    for(const key of Object.keys(version.node))delete version.node[key]
    Object.defineProperties(version.node,Object.getOwnPropertyDescriptors(node))
    node=version.node
  }
  for(const [i,list] of Object.values(branches(node)).entries()){
    for(const child of children[i])list.push(restore(child,cache))
  }
  cache?.set(node,version)
  return node
}

// A restored macro may have kept an input's name but not its identity.
// Check only arguments the call actually supplies, plus inherited defaults.
function restoredInputs(before,after){
  const previous=new Map(before.map(p=>[p.name,p])),next=new Map(after.map(p=>[p.name,p]))
  const changed=new Set(),implicit=new Set()
  for(const key of new Set([...previous.keys(),...next.keys()])){
    const a=previous.get(key),b=next.get(key)
    const sameId=a?.id&&a.id===b?.id
    if(!sameId||a.type!==b.type||a.type==='choice'&&a.options?.some(value=>!b.options?.includes(value)))
      changed.add(key)
    const inherited=b?.default!==undefined&&(!sameId||a.type!==b.type)
    const required=b?.required&&b.default===undefined&&!a?.required
    if(inherited||required||JSON.stringify(a?.default)!==JSON.stringify(b?.default))implicit.add(key)
  }
  if(!changed.size&&!implicit.size)return
  return node=>{
    for(const key of changed){
      if(Object.hasOwn(node.args??{},key)||Object.hasOwn(node.drafts?.action??{},key))return true
    }
    if(node.drafts?.call?.some(row=>changed.has(row.name)))return true
    for(const key of implicit){
      if(!Object.hasOwn(node.args??{},key)||node.args[key]===null&&next.get(key)?.type!=='json')return true
    }
    return false
  }
}

export function stepHistory(){
  let histories=new WeakMap(),cache=new WeakMap()
  const removed=new Map()
  const expansions=expansionHistory()
  function clear(){
    histories=new WeakMap()
    cache=new WeakMap()
    removed.clear()
    expansions.clear()
  }
  function watch(item){
    if(item?.kind==='macro'&&!histories.has(item))reset(item)
  }
  // Both stacks replay from the end. Losing a linked entry makes every
  // snapshot below it unreachable on each owner's stack, including other
  // linked edits. Keep the nearer edits and the opposite direction intact.
  function discard(h,direction,count=h[direction].length,lookup=owner=>histories.get(owner)){
    if(!count)return
    const pending=h[direction].splice(0,count),seen=new Set()
    while(pending.length){
      const {linked}=pending.pop()
      if(!linked||seen.has(linked))continue
      seen.add(linked)
      for(const owner of linked.owners){
        const stack=lookup(owner)?.[direction]
        const index=stack?.findIndex(e=>e.linked===linked)
        if(index>=0)pending.push(...stack.splice(0,index+1))
      }
    }
  }
  function hasLinked(item){
    const h=histories.get(item)
    return !!h&&[h.undo,h.redo].some(stack=>stack.some(e=>e.linked?.owners.length>1))
  }
  function forget(item){
    const h=histories.get(item)
    if(!h)return
    discard(h,'undo')
    discard(h,'redo')
    histories.delete(item)
  }
  function remove(item){
    if(item.kind==='macro')removed.set(item.id,{inputs:item.action?.inputs??[]})
    forget(item)
  }
  // Preview and commit run the same linked invalidation. Restoring a
  // deleted target can affect an owner even without a live call to it.
  function reconcile(items,replacements,preview){
    const copies=new Map(),lost=new Set(),checks=new Map()
    const current=new Map(items.map(item=>[item.id,item]))
    function lookup(owner){
      const h=histories.get(owner)
      if(!preview||!h)return h
      if(!copies.has(owner))copies.set(owner,{current:h.current,undo:h.undo.slice(),redo:h.redo.slice()})
      return copies.get(owner)
    }
    const replaced=new Set()
    for(const item of replacements){
      const old=current.get(item.id),h=lookup(old),missing=removed.get(item.id)
      if(h){
        // A reset can leave only the expanded copy, with no undo entry.
        walkSteps(old.steps,node=>{
          if(expansions.invalidate(node,()=>true,false,preview))lost.add(old)
        })
        for(const direction of ['undo','redo'])discard(h,direction,h[direction].length,lookup)
        if(!preview)histories.delete(old)
      }
      replaced.add(item.id)
      const before=old?.action?.inputs??missing?.inputs??[]
      const stale=restoredInputs(before,item.action?.inputs??[])
      if(stale)checks.set(item.id,stale)
      if(!preview){
        // Once recovered, redo may reuse this macro but never reinsert
        // the old extraction body if the recovered macro is deleted again.
        if(missing?.pending)delete missing.pending.index
        removed.delete(item.id)
      }
    }
    const owners=checks.size?pruneInputs(items,checks,{lookup,preview,lost,replaced}):undefined
    for(const [owner,next] of copies){
      const old=histories.get(owner)
      if(old.undo.length!==next.undo.length||old.redo.length!==next.redo.length)lost.add(owners?.get(owner)??owner)
    }
    return [...lost]
  }
  const restoreImpact=(items,replacements)=>reconcile(items,replacements,true)
  const applyRestore=(items,replacements)=>reconcile(items,replacements,false)
  const forgetImpact=item=>restoreImpact([item],[item])
  function reset(item){
    forget(item)
    histories.set(item,{current:snapshot(item.steps,cache),undo:[],redo:[]})
  }
  function pushUndo(h,entry){
    h.undo.push(entry)
    if(h.undo.length>100)discard(h,'undo',1)
  }
  // Parameter renames can rewrite bindings in several macros at once.
  // Never let an old step snapshot revert only half of such a migration.
  function synchronize(item){
    const h=histories.get(item)
    if(h&&!same(h.current,snapshot(item.steps,cache)))reset(item)
  }
  // Live migrations miss deleted calls and undone insertions. Prune only up
  // to the nearest stale version on each stack, including its linked edits.
  function invalidateInputs(item,items,stale){
    pruneInputs(items,new Map([[item.id,stale]]),{item})
  }
  function pruneInputs(items,checks,{item,lookup=owner=>histories.get(owner),preview,lost,replaced=new Set()}){
    const present=new Set([...items.map(owner=>owner.id),...replaced])
    const stale=(node,own)=>checks.get(own?item.id:node.macroId)?.(node,own)
    const owners=new Map(items.map(owner=>[owner,owner]))
    for(const [owner,root] of owners){
      if(replaced.has(owner.id))continue
      const h=lookup(owner)
      if(!h)continue
      const caller=new Map(),source=new Map(),possible=new Set()
      function test(v,own,current=false){
        const seen=own?source:caller
        if(seen.has(v))return seen.get(v)
        if(expansions.invalidate(v.node,stale,own,preview))lost?.add(root)
        const invalid=!current&&checks.has(v.macroId)&&stale(JSON.parse(v.text),false)||
          v.children.some(list=>list.some(child=>test(child,own&&!v.inline,current)))
        if(own&&(v.text.includes('参数.')||!v.inline&&v.children.some(list=>list.some(child=>possible.has(child)))))
          possible.add(v)
        seen.set(v,invalid)
        return invalid
      }
      // Call arguments are local to the node. A shared source subtree can
      // instead see a different preceding result named 参数 in each snapshot.
      for(const v of h.current)test(v,owner===item,true)
      const output=owner.action?.output?.startsWith('参数.')
      for(const direction of ['undo','redo']){
        const field=direction==='undo'?'before':'after'
        const i=h[direction].findLastIndex(e=>{
          // Undoing extraction may have removed the action itself. A redo
          // would reinsert its entire body, including calls not in e.after.
          if(direction==='redo'&&e.created?.pending?.index!==undefined&&!present.has(e.created.item.id)){
            const action=e.created.item
            let invalid=false
            walkSteps(action.steps,node=>{
              if(node.kind==='call'&&stale(node,false))invalid=true
            })
            if(invalid)return true
            owners.set(action,root)
          }
          const versions=e[field]
          if(versions.some(v=>test(v,owner===item)))return true
          return owner===item&&(output||versions.some(v=>possible.has(v)))&&
            stale({...owner,steps:versions.map(v=>restore(v))},true)
        })
        discard(h,direction,i+1,lookup)
      }
    }
    return owners
  }
  function invalidateVariables({scope,owners,from,to},items){
    const linked=new Set(owners)
    const conflicts=item=>variableLinks([item]).some(link=>
      link.scope===scope&&(link.name===from||link.name===to))
    const stale=node=>conflicts({kind:'macro',steps:[node]})
    const names=[from,to].map(name=>JSON.stringify(name).slice(1,-1))
    const seen=new Map()
    // Scan each unique step once, including expansion bookmarks. Only rebuild
    // full snapshots that could resolve a reference to one of these names.
    function scan(versions){
      let possible=false
      for(const v of versions){
        if(!seen.has(v)){
          expansions.invalidate(v.node,stale)
          let match=(v.text.includes('共享.')||v.text.includes('"shared"'))&&names.some(name=>v.text.includes(name))
          for(const list of v.children)if(scan(list))match=true
          seen.set(v,match)
        }
        if(seen.get(v))possible=true
      }
      return possible
    }
    // An expansion's original call can bypass the regular undo stack. For
    // local and macro bindings the linked edit already protects older steps.
    for(const owner of scope==='shared'?items:owners){
      const h=histories.get(owner)
      if(!h)continue
      scan(h.current)
      if(scope!=='shared')continue
      const output=owner.action?.output?.startsWith('共享.')
      // Owners must cross the linked rename before any older step can return.
      // Other macros can still replay a deleted reference in either direction.
      for(const direction of ['undo','redo']){
        const undo=direction==='undo'
        const i=h[direction].findLastIndex(entry=>{
          const versions=undo?entry.before:entry.after
          const possible=scan(versions)
          if(linked.has(owner))return false
          if(!undo&&entry.created?.pending?.index!==undefined&&conflicts(entry.created.item))return true
          // A preceding result named 共享 may shadow a path, so resolve the
          // entire snapshot, including inline scopes and branch feedback.
          return (possible||output)&&conflicts({...owner,steps:versions.map(v=>restore(v))})
        })
        discard(h,direction,i+1)
      }
    }
  }
  function record(item,{group,created}={}){
    const h=histories.get(item)
    if(!h)return watch(item)
    const next=snapshot(item.steps,cache,group?.root)
    if(same(h.current,next))return
    const last=h.undo.at(-1)
    if(group&&last?.group===group){
      last.after=next
      if(sameContent(last.before,next))h.undo.pop()
    }else{
      const entry={before:h.current,after:next,group}
      if(created)entry.created={item:created,text:JSON.stringify(created)}
      pushUndo(h,entry)
    }
    discard(h,'redo')
    h.current=next
  }
  function sameContent(a,b){
    return a.length===b.length&&a.every((v,i)=>v===b[i]||v.node===b[i].node&&
      v.text===b[i].text&&v.children.every((list,j)=>sameContent(list,b[i].children[j])))
  }
  function can(item,direction){
    return !!histories.get(item)?.[direction].length
  }
  // Each affected macro has the same linked edit on its own history stack. Never
  // pop just one stack, or pop any stack before the library write succeeds.
  function linkedAt(item,direction,items){
    const change=histories.get(item)?.[direction].at(-1)?.linked
    if(!change)return
    for(const owner of change.owners){
      if(!items.includes(owner)){
        forget(owner)
        throw new Error('相关宏已移除，无法恢复这次编辑。')
      }
      if(histories.get(owner)?.[direction].at(-1)?.linked!==change)
        throw new Error('「'+owner.name+'」的编辑历史已变化，请先核对该宏。')
    }
    return change
  }
  function commitLinked(change,direction,items){
    for(const owner of change.owners){
      const h=histories.get(owner)
      const next=snapshot(owner.steps,cache)
      if(direction){
        const entry=h[direction].pop()
        h[direction==='undo'?'redo':'undo'].push(entry)
      }else{
        pushUndo(h,{before:h.current,after:next,linked:change})
        discard(h,'redo')
      }
      h.current=next
    }
    if(change.scope)invalidateVariables(change,items)
  }
  // A different macro might have just undone an insertion. Its redo must
  // still be able to restore a working call after this macro undoes extraction.
  function historicalCall(owner,id){
    const h=histories.get(owner)
    if(!h)return false
    const seen=new Set()
    function uses(v){
      if(seen.has(v))return false
      seen.add(v)
      return v.macroId===id||v.children.some(list=>list.some(uses))
    }
    return h.undo.some(e=>e.before.some(uses))||h.redo.some(e=>e.after.some(uses))
  }
  function move(item,direction,items,busy){
    const h=histories.get(item)
    if(h?.[direction].at(-1)?.linked)return
    const entry=h?.[direction].pop()
    if(!entry)return
    const undo=direction==='undo'
    h.current=undo?entry.before:entry.after
    item.steps=h.current.map(v=>restore(v,cache))
    h[undo?'redo':'undo'].push(entry)
    entry.group=undefined
    const created=entry.created
    if(created){
      const action=created.item
      if(undo){
        const index=items.indexOf(action)
        if(index>=0){
          if(busy(action)||hasLinked(action)||JSON.stringify(action)!==created.text||findCalls(items,action).length||
            items.some(m=>m!==item&&historicalCall(m,action.id)))
            return {kept:action}
          created.pending={index}
          removed.set(action.id,{inputs:action.action?.inputs??[],pending:created.pending})
          items.splice(index,1)
        }
      }else if(created.pending){
        // Recovery may already have reintroduced this ID since extraction
        // was undone. Preserve that version, including any subsequent edits.
        const {index}=created.pending
        delete created.pending
        const recovered=items.find(m=>m.id===action.id)
        if(recovered)return {recovered}
        if(index===undefined)return {}
        if(action.parent&&!items.some(m=>m.id===action.parent))action.parent=item.parent??null
        items.splice(index,0,action)
        removed.delete(action.id)
      }
    }
    return {}
  }
  return {watch,synchronize,invalidateInputs,record,can,move,linkedAt,commitLinked,hasLinked,
    forget,forgetImpact,remove,clear,restoreImpact,applyRestore,expansions}
}
