import {terms,unary} from './predicate.js'

// Visit the binding object as well as its slot. Renaming changes the path,
// while expansion can replace the entire object with a fixed argument.
export function walkBindings(value,visit,owner,key){
  if(!value||typeof value!=='object')return true
  const keys=Object.keys(value)
  if(keys.length===1&&keys[0]==='$var')return visit(value,owner,key)!==false
  return keys.every(k=>walkBindings(value[k],visit,value,k))
}
export const hasBinding=value=>!walkBindings(value,()=>false)

// Only visit fields that the macro interpreter resolves. A literal containing
// "$var" and other keys is data, as are target locators and window selectors.
export function references(n,visit,optional=visit){
  function path(obj,key,read){
    const replacement=read(obj[key],obj,key)
    if(replacement!==undefined)obj[key]=replacement
  }
  function value(v,read=visit){
    walkBindings(v,ref=>path(ref,'$var',read))
  }
  switch(n.kind){
    case 'if':case 'while':
      for(const term of terms(n)){
        // A missing path is valid for unary tests. A later term may never run.
        const read=term!==n||unary(term)?optional:visit
        path(term,'left',read)
        if(!unary(term))value(term.right,read)
      }
      break
    case 'task':value(n.taskId);break
    case 'return':value(n.value);break
    case 'variable':
      if(!['delete','read'].includes(n.op))value(n.value)
      if(n.op==='compareSet')value(n.expected)
      break
    case 'tool':case 'flow':case 'call':case 'inline':
      for(const arg of Object.values(n.args??{}))value(arg)
      if(n.probe)references(n.probe,optional)
  }
}

// Unfinished call arguments are retained by the editor and may be restored.
export function editableReferences(node,visit){
  references(node,visit)
  if(node.kind==='call'||node.kind==='inline'){
    for(const row of node.drafts?.call??[])references({kind:'return',value:row.value},visit)
  }
}

export function branches(n){
  if(n.kind==='if')return {then:n.then,else:n.else}
  if(n.kind==='try')return {body:n.body,catch:n.catch,finally:n.finally}
  if(['inline','group','while'].includes(n.kind))return {body:n.body}
  return n.kind==='flow'?n.branches:{}
}

export const loopBody=(n,isLoop)=>n.kind==='while'||n.kind==='flow'&&isLoop(n)

export function hasExecutable(steps){
  return steps.some(n=>!n.disabled&&n.kind!=='comment'&&(n.kind!=='group'||hasExecutable(n.body)))
}

export const branchPrefix=(order,i)=>order+'.'+(i<26?String.fromCharCode(65+i):(i+1)+'.')
export function walkSteps(list,visit,prefix='',disabled=false){
  list.forEach((node,index)=>{
    const order=prefix+(index+1)
    const inactive=disabled||!!node.disabled
    if(visit(node,order,inactive)===false)return
    Object.values(branches(node)).forEach((steps,i)=>{
      walkSteps(steps,visit,branchPrefix(order,i),inactive)
    })
  })
}
