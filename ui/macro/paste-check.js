import {branches,hasExecutable,references} from './action-links.js'

const scopes={local:'局部',macro:'宏',shared:'共享'}
const shared=name=>name.startsWith('共享.')
const persistent=name=>shared(name)||name.startsWith('宏.')

function frame(owner,outer=[]){
  const names=new Set([...outer].filter(shared))
  if(owner.action||owner.kind==='inline')names.add('参数')
  for(const input of owner.action?.inputs??[])names.add('参数.'+input.name)
  for(const key of Object.keys(owner.args??{}))names.add('参数.'+key)
  return names
}

// Only the lists on this route contribute enclosing scopes. The destination
// can also be an empty branch, so use list identity rather than step IDs.
function route(steps,list,index){
  if(steps===list)return [{steps,index}]
  for(const [i,node] of steps.entries()){
    for(const [key,child] of Object.entries(branches(node))){
      const rest=route(child,list,index)
      if(rest)return [{steps,index:i,node,key},...rest]
    }
  }
}

export function pasteWarnings(item,list,index,nodes,{isLoop=()=>false}={}){
  const warnings=new Set()
  function read(names,path){
    if(typeof path!=='string'||!path.trim())return
    const [head,field]=path.split('.')
    const name=field&&['局部','宏','共享','参数'].includes(head)?head+'.'+field:head
    if(names.has(name)||head!=='参数'&&names.has(head))return
    warnings.add(shared(name)?'请确认其他宏或会话中已设置「'+name+'」。':
      '粘贴位置未找到「'+name+'」，请核对变量来源。')
  }
  function save(names,name,check){
    if(!name)return
    if(check&&names.has(name))warnings.add('「'+name+'」已存在，粘贴的步骤可能覆盖同名值。')
    names.add(name)
  }
  function enter(n,key,names,check){
    if(n.kind==='inline')return frame(n,names)
    const child=new Set(names)
    if(n.kind==='flow')save(child,n.itemAs,check)
    if(n.kind==='try'&&key==='catch')child.add('错误')
    return child
  }
  function carry(names,child,keep=persistent){
    for(const name of names)if(keep(name)&&!child.has(name))names.delete(name)
    for(const name of child)if(keep(name))names.add(name)
  }
  function phases(node,names,loop,check,until){
    const falls={}
    for(const [key,steps] of Object.entries(branches(node))){
      if(key===until)break
      const child=enter(node,key,names,check)
      falls[key]=run(steps,child,loop,check)
      carry(names,child)
    }
    return falls
  }
  function run(steps,names,loop,check){
    for(const n of steps){
      if(n.disabled||n.kind==='comment')continue
      if(n.kind==='group'){
        if(!run(n.body,names,loop,check))return false
        continue
      }
      if(check)references(n,path=>read(names,path))
      if(['break','continue','return'].includes(n.kind)){
        if(check&&!loop&&n.kind!=='return')warnings.add('「'+(n.kind==='break'?'跳出循环':'继续循环')+'」需要放在循环内。')
        return false
      }
      if(n.kind==='variable'&&n.name){
        const name=scopes[n.scope]+'.'+n.name
        if(n.op==='delete')names.delete(name)
        else if(['read','compareSet'].includes(n.op)){
          if(check)read(names,name)
        }else save(names,name,check&&n.op==='set')
      }
      if(n.kind==='inline'){
        const child=frame(n,names)
        if(run(n.body,child,false,check)&&check)read(child,n.action?.output)
        if(n.mode!=='async')carry(names,child,shared)
      }
      if(n.kind==='if'||n.kind==='flow'){
        const paths=[]
        for(const [key,steps] of Object.entries(branches(n))){
          const child=enter(n,key,names,check)
          const falls=run(steps,child,loop||n.kind==='flow'&&isLoop(n),check)
          if(falls&&check&&n.kind==='flow')read(child,n.feedback?.[key])
          if(falls||n.kind==='flow')paths.push(child)
        }
        // Like the editor, suggest macro/session writes from any branch.
        // Ordinary results must exist on every path reaching the next step.
        if(paths.length)carry(names,new Set(paths.flatMap(path=>[...path])))
        if(n.kind==='if'){
          if(!paths.length)return false
          for(const name of paths[0])if(!name.includes('.')&&paths.every(path=>path.has(name)))names.add(name)
        }
      }
      if(n.kind==='try'){
        const falls=phases(n,names,loop,check)
        if(!falls.finally||!falls.body&&!(falls.catch&&hasExecutable(n.catch)))return false
      }
      save(names,n.saveAs,check)
    }
    return true
  }

  let names=frame(item),loop=false
  const path=route(item.steps,list,index)
  if(!path)return []
  for(const {steps,index,node,key} of path){
    run(steps.slice(0,index),names,loop,false)
    if(!node)break
    if(node.kind==='try')phases(node,names,loop,false,key)
    names=enter(node,key,names,false)
    loop=node.kind!=='inline'&&(loop||node.kind==='flow'&&isLoop(node))
  }
  run(nodes,names,loop,true)
  return [...warnings]
}
