import {branches,findCalls} from './action-links.js'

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
    cache.set(node,next)
    return next
  })
}

function restore(version,cache){
  const {node,text,children}=version
  for(const key of Object.keys(node))delete node[key]
  Object.defineProperties(node,Object.getOwnPropertyDescriptors(JSON.parse(text)))
  for(const [i,list] of Object.values(branches(node)).entries()){
    for(const child of children[i])list.push(restore(child,cache))
  }
  cache.set(node,version)
  return node
}

export function stepHistory(){
  const histories=new WeakMap(),cache=new WeakMap()
  function watch(item){
    if(item?.kind==='macro'&&!histories.has(item))reset(item)
  }
  function reset(item){
    histories.set(item,{current:snapshot(item.steps,cache),undo:[],redo:[]})
  }
  // Parameter renames can rewrite bindings in several macros at once.
  // Never let an old step snapshot revert only half of such a migration.
  function synchronize(item){
    const h=histories.get(item)
    if(h&&!same(h.current,snapshot(item.steps,cache)))reset(item)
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
      h.undo.push(entry)
      if(h.undo.length>100)h.undo.shift()
    }
    h.redo.length=0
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
      if(!items.includes(owner))throw new Error('相关宏已移除，无法恢复这次编辑。')
      if(histories.get(owner)?.[direction].at(-1)?.linked!==change)
        throw new Error('「'+owner.name+'」的编辑历史已变化，请先核对该宏。')
    }
    return change
  }
  function commitLinked(change,direction){
    for(const owner of change.owners){
      const h=histories.get(owner)
      const next=snapshot(owner.steps,cache)
      if(direction){
        const entry=h[direction].pop()
        h[direction==='undo'?'redo':'undo'].push(entry)
      }else{
        h.undo.push({before:h.current,after:next,linked:change})
        if(h.undo.length>100)h.undo.shift()
        h.redo.length=0
      }
      h.current=next
    }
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
          if(busy(action)||JSON.stringify(action)!==created.text||findCalls(items,action).length||
            items.some(m=>m!==item&&historicalCall(m,action.id)))
            return {kept:action}
          created.index=index
          items.splice(index,1)
        }
      }else if(created.index!==undefined){
        if(action.parent&&!items.some(m=>m.id===action.parent))action.parent=item.parent??null
        items.splice(created.index,0,action)
        delete created.index
      }
    }
    return {}
  }
  return {watch,synchronize,record,can,move,linkedAt,commitLinked}
}
