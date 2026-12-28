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

// Keep real bindings distinct from host-selected dependencies. Only real
// nodes can carry a saved definition or be rewritten during migration.
export function stepTools(n,visit,role='step'){
  const builtin=(server,rawName)=>visit({plugin:'rmt-'+server,server,rawName},'implicit')
  function action(node,role){
    const window=node.args?.window_id
    if((window?.$window||window?.$var)&&node.plugin==='rmt-'+node.server&&
        ['input','desktop','vision','ocr','uia'].includes(node.server))builtin('desktop','list_windows')
    visit(node,role)
  }
  if(n.kind==='tool'||n.kind==='flow')action(n,role)
  if(n.kind==='flow'&&n.probe)action(n.probe,'probe')
  if(n.kind!=='target')return
  if(n.scope==='window')builtin('desktop','list_windows')
  for(const locator of n.locators??[]){
    switch(locator.type){
      case 'plugin':visit(locator,'locator');break
      case 'control':
        builtin('uia','find_control')
        builtin('uia','invoke_control')
        continue
      case 'image':builtin('vision',locator.args?.scales===undefined?'find_image':'find_scaled_image');break
      case 'color':builtin('vision','find_color_pattern');break
      case 'text':builtin('ocr','find_text');break
    }
    builtin('input',n.scope==='desktop'?'screen_mouse':'click_window')
  }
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
      // Probes precede branches. The flow controller follows its body.
      stepTools(n,tool=>{if(tool!==n||n.kind!=='flow')tools.push(tool)})
      Object.values(branches(n)).forEach(visit)
      if(n.kind==='flow')tools.push(n)
    }
  }
  for(const list of pending)visit(list)
  return tools
}

const branchPrefix=(order,i)=>order+'.'+(i<26?String.fromCharCode(65+i):(i+1)+'.')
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

// A result named 参数 hides the input object. Only groups and if branches
// can expose ordinary results to the following steps. Flow feedback runs
// inside the turn, after its body. Inline bodies have their own input object.
function inputBindings(steps,binding,source='input',prefix=''){
  for(const [i,node] of steps.entries()){
    const order=prefix+(i+1),where='当前宏 · 步骤 '+order
    const update=(value,obj,key)=>binding(value,obj,key,where,source)
    references(node,update)
    if(node.kind==='call'||node.kind==='inline'){
      for(const row of node.drafts?.call??[])references({kind:'return',value:row.value},update)
    }
    if(node.kind!=='inline'){
      const child=node.kind==='flow'&&node.itemAs==='参数'?'result':source
      const paths=Object.entries(branches(node)).map(([key,list],j)=>{
        const end=inputBindings(list,binding,child,branchPrefix(order,j))
        if(node.kind==='flow'&&node.feedback?.[key])binding(node.feedback[key],node.feedback,key,where,end)
        return end
      })
      if(!node.disabled&&node.kind==='group')source=paths[0]
      if(!node.disabled&&node.kind==='if')source=paths[0]===paths[1]?paths[0]:'ambiguous'
    }
    if(!node.disabled&&node.saveAs==='参数'&&['tool','flow','call','inline','task','variable'].includes(node.kind))
      source='result'
  }
  return source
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
  function binding(value,obj,key,where,source){
    if(source==='result'||typeof value!=='string')return
    const parts=value.split('.')
    if(parts[0]!=='参数')return
    if(changes.size&&(parts.length===1||changes.has(parts[1])))locations.add(where)
    if(names.has(parts[1])){
      if(source==='ambiguous')throw new Error(where+' 的「参数」可能被同名结果遮蔽，请先调整结果名称。')
      parts[1]=names.get(parts[1])
      patch(obj,key,parts.join('.'))
    }
  }
  if(names.size||changes.size){
    const source=inputBindings(item.steps,binding)
    if(action.output&&action.output===item.action?.output)
      binding(action.output,action,'output','当前宏 · 返回值',source)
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
  // A call or source binding may exist only in an undo or redo snapshot.
  // An extra argument at the destination would override the renamed default.
  const renamedKeys=new Set([...names.keys(),...names.values()])
  function staleInput(node,own){
    if(node.kind==='call'&&node.macroId===item.id){
      if(changes.size)return true
      for(const key of renamedKeys){
        if(Object.hasOwn(node.args??{},key)||Object.hasOwn(node.drafts?.action??{},key))return true
      }
      if(node.drafts?.call?.some(row=>renamedKeys.has(row.name)))return true
    }
    if(!own)return false
    let stale=false
    function inspect(value,source){
      if(source==='result'||typeof value!=='string')return
      const [root,name]=value.split('.',2)
      if(root==='参数'&&(renamedKeys.has(name)||changes.has(name)))stale=true
    }
    const steps=node.kind==='macro'?node.steps:[node]
    const end=inputBindings(steps,(value,obj,key,where,source)=>inspect(value,source))
    if(node.kind==='macro')inspect(node.action?.output,end)
    return stale
  }
  return {
    warnings:[...changes.values()],locations:[...locations],affected,
    staleInput:names.size||changes.size?staleInput:undefined,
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
