import {branches} from './action-links.js'

function walk(list,visit,covered=false){
  list.forEach((node,index)=>{
    const picked=visit(node,list,index,covered)
    for(const child of Object.values(branches(node)))walk(child,visit,covered||picked)
  })
}

export function stepSelection(){
  let selected=new Set(),anchor
  function select(nodes){
    selected=new Set(nodes)
    anchor=nodes.at(-1)
  }
  function pick(root,node,{range=false,toggle=false}={}){
    if(range&&anchor){
      const order=[]
      walk(root,n=>{order.push(n)})
      const start=order.indexOf(anchor),end=order.indexOf(node)
      if(start>=0&&end>=0){
        if(!toggle)selected.clear()
        for(let i=Math.min(start,end);i<=Math.max(start,end);i++)selected.add(order[i])
        return
      }
    }
    if(!toggle)selected.clear()
    if(!selected.delete(node))selected.add(node)
    anchor=node
  }
  function entries(root){
    const result=[]
    let found=false
    walk(root,(node,list,index,covered)=>{
      if(node===anchor)found=true
      if(covered||!selected.has(node))return
      result.push({node,list,index})
      return true
    })
    selected=new Set(result.map(e=>e.node))
    if(!found)anchor=undefined
    return result
  }
  function focus(node){
    selected.clear()
    anchor=node
  }
  return {reset:()=>focus(),focus,pick,all:select,select,entries}
}

export function removeSteps(entries){
  for(let i=entries.length-1;i>=0;i--){
    const {list,index}=entries[i]
    list.splice(index,1)
  }
  return entries.length>0
}

export function shiftSteps(entries,delta){
  const selected=new Set(entries.map(e=>e.node))
  let changed=false
  for(const {list,index,node} of delta>0?[...entries].reverse():entries){
    const next=index+delta
    if(next<0||next>=list.length||selected.has(list[next]))continue
    list[index]=list[next]
    list[next]=node
    changed=true
  }
  return changed
}

export function moveSteps(entries,list,index){
  const nodes=entries.map(e=>e.node)
  function containsTarget(node){
    return Object.values(branches(node)).some(child=>child===list||child.some(containsTarget))
  }
  if(nodes.some(containsTarget))return false
  // The drop position refers to the list before removing the selection.
  const at=index-entries.filter(e=>e.list===list&&e.index<index).length
  if(entries.every((e,i)=>e.list===list&&e.index===at+i))return false
  removeSteps(entries)
  list.splice(at,0,...nodes)
  return true
}
