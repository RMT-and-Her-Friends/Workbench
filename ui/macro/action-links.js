// Only visit fields that the macro interpreter resolves. A literal containing
// "$var" and other keys is data, as are target locators and window selectors.
export function references(n,visit){
  function path(obj,key){
    const replacement=visit(obj[key],obj,key)
    if(replacement!==undefined)obj[key]=replacement
  }
  function value(v){
    if(!v||typeof v!=='object')return
    if(Object.hasOwn(v,'$var')&&Object.keys(v).length===1)path(v,'$var')
    else Object.values(v).forEach(value)
  }
  switch(n.kind){
    case 'if':path(n,'left');value(n.right);break
    case 'task':value(n.taskId);break
    case 'return':value(n.value);break
    case 'variable':
      if(!['delete','read'].includes(n.op))value(n.value)
      if(n.op==='compareSet')value(n.expected)
      break
    case 'tool':case 'flow':case 'call':case 'inline':
      Object.values(n.args).forEach(value)
      if(n.probe)references(n.probe,visit)
  }
}
export function branches(n){
  if(n.kind==='if')return {then:n.then,else:n.else}
  if(n.kind==='try')return {body:n.body,catch:n.catch,finally:n.finally}
  if(n.kind==='inline'||n.kind==='group')return {body:n.body}
  return n.kind==='flow'?n.branches:{}
}

export function hasExecutable(steps){
  return steps.some(n=>!n.disabled&&n.kind!=='comment'&&(n.kind!=='group'||hasExecutable(n.body)))
}

// Tool policies follow enabled calls, including probes and nested actions.
// Visit each macro once even if the user is editing a circular call graph.
export function macroToolSteps(steps,items){
  const macros=new Map(items.filter(m=>m.kind==='macro').map(m=>[m.id,m.steps]))
  const pending=new Set([steps]),tools=[]
  function visit(nodes){
    for(const n of nodes){
      if(n.disabled)continue
      if(n.kind==='call'&&macros.has(n.macroId))pending.add(macros.get(n.macroId))
      if(n.kind==='flow'&&n.probe)visit([n.probe])
      Object.values(branches(n)).forEach(visit)
      if(n.kind==='tool'||n.kind==='flow')tools.push(n)
    }
  }
  for(const list of pending)visit(list)
  return tools
}

export function walkSteps(list,visit,prefix='',disabled=false){
  list.forEach((node,index)=>{
    const order=prefix+(index+1)
    const inactive=disabled||!!node.disabled
    if(visit(node,order,inactive)===false)return
    Object.values(branches(node)).forEach((steps,i)=>{
      const suffix=i<26?String.fromCharCode(65+i):(i+1)+'.'
      walkSteps(steps,visit,order+'.'+suffix,inactive)
    })
  })
}

export function findCalls(items,item){
  const calls=[]
  for(const owner of items){
    if(owner.kind!=='macro')continue
    walkSteps(owner.steps,(node,order,disabled)=>{
      if(node.kind==='call'&&node.macroId===item.id)calls.push({owner,node,order,disabled})
    })
  }
  return calls
}

// Move all keys in one pass so swaps preserve both values. Extra arguments
// may already occupy a destination name, even on a disabled call.
function checkKeys(keys,names,where){
  for(const key of names.values()){
    if(!names.has(key)&&keys.includes(key))
      throw new Error(where+' 已有参数「'+key+'」，请先处理重名参数，原值已保留。')
  }
}
export function remap(args,names,where){
  const keys=Object.keys(args)
  checkKeys(keys,names,where)
  if(!keys.some(k=>names.has(k)))return args
  return Object.fromEntries(keys.map(k=>[names.get(k)??k,args[k]]))
}

function changedInputs(before,after,names){
  const changes=new Map()
  const next=new Map(after.map(p=>[p.name,p]))
  for(const old of before){
    const name=names.get(old.name)??old.name
    const input=next.get(name)
    next.delete(name)
    if(!input)changes.set(old.name,'删除「'+old.name+'」')
    else if(input.type!==old.type)changes.set(old.name,'更改「'+name+'」的类型')
    else if(old.type==='choice'&&old.options.some(v=>!input.options.includes(v)))
      changes.set(old.name,'移除「'+name+'」的选项')
    else if(input.required&&!Object.hasOwn(input,'default')&&(!old.required||Object.hasOwn(old,'default')))
      changes.set(old.name,'「'+name+'」改为必填且无默认值')
  }
  for(const input of next.values()){
    if(input.required&&!Object.hasOwn(input,'default'))changes.set(input.name,'新增必填参数「'+input.name+'」')
  }
  return changes
}

// Build a reversible set of edits. Never replace a running macro or its nodes.
// Only the source macro owns the 参数.* namespace. A caller's values belong
// to that caller, even if both macros happen to use identical input names.
export function planEdit({item,action,names,calls,path,triggerName}){
  const changes=changedInputs(item.action?.inputs??[],action.inputs,names)
  const locations=new Set(),patches=[],affected=new Set()
  function patch(obj,key,value){
    if(value!==obj[key])patches.push({obj,key,value,old:obj[key],exists:Object.hasOwn(obj,key)})
  }
  function binding(value,obj,key,where){
    if(typeof value!=='string')return
    const parts=value.split('.')
    if(parts[0]!=='参数')return
    if(changes.size&&(parts.length===1||changes.has(parts[1])))locations.add(where)
    if(names.has(parts[1])){
      parts[1]=names.get(parts[1])
      patch(obj,key,parts.join('.'))
    }
  }
  if(names.size||changes.size){
    walkSteps(item.steps,(node,order)=>{
      const update=(value,obj,key)=>binding(value,obj,key,'当前宏 · 步骤 '+order)
      references(node,update)
      if(node.kind==='flow'&&node.feedback){
        for(const [key,value] of Object.entries(node.feedback))update(value,node.feedback,key)
      }
      if(node.kind==='call'||node.kind==='inline'){
        for(const row of node.drafts?.call??[])references({kind:'return',value:row.value},update)
        if(node.kind==='inline')return false
      }
    })
    if(action.output&&action.output===item.action?.output)
      binding(action.output,action,'output','当前宏 · 返回值')
    for(const p of action.presets??[]){
      if([...changes.keys()].some(k=>Object.hasOwn(p.args,names.get(k)??k)))locations.add('预设 · '+p.name)
    }
    function argumentsAt(node,where){
      const rows=node.drafts?.call??[]
      checkKeys(rows.map(row=>row.name),names,where)
      if(node.args)patch(node,'args',remap(node.args,names,where))
      if(node.drafts?.action)patch(node.drafts,'action',remap(node.drafts.action,names,where))
      for(const row of rows)if(names.has(row.name))patch(row,'name',names.get(row.name))
    }
    for(const {owner,node,order} of calls){
      const where=path(owner)+' · 步骤 '+order
      argumentsAt(node,where)
      affected.add(owner)
      if(changes.size)locations.add(where)
    }
    for(const t of item.triggers??[]){
      const where='触发器 · '+triggerName(t)
      argumentsAt(t,where)
      if(changes.size)locations.add(where)
    }
  }
  patch(item,'action',action)
  return {
    warnings:[...changes.values()],locations:[...locations],affected,
    apply(){
      for(const p of patches)p.obj[p.key]=p.value
      return ()=>{
        for(const p of patches){
          if(p.exists)p.obj[p.key]=p.old
          else delete p.obj[p.key]
        }
      }
    }
  }
}
