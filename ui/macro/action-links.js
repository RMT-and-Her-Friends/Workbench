import {branches,editableReferences,walkSteps} from './step-links.js'
import {resultShadows} from './variable-links.js'
export {branches,hasBinding,hasExecutable,loopBody,references,walkBindings,walkSteps} from './step-links.js'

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

function changedInputs(before,after,edits){
  const names=new Map(),changes=new Map(),added=new Set(),removed=new Set()
  const next=new Map(after.map(p=>[p.name,p]))
  const byId=new Map(after.filter(p=>p.id).map(p=>[p.id,p]))
  for(const old of before){
    // Only legacy definitions have to rely on the dialog's row names.
    const input=old.id?byId.get(old.id):next.get(edits?.get(old.name)??old.name)
    const name=input?.name
    if(input){
      next.delete(name)
      if(name!==old.name)names.set(old.name,name)
    }
    if(!input){
      removed.add(old.name)
      changes.set(old.name,'删除「'+old.name+'」')
    }
    else if(input.type!==old.type)changes.set(old.name,'更改「'+name+'」的类型')
    else if(old.type==='choice'&&old.options.some(v=>!input.options.includes(v)))
      changes.set(old.name,'移除「'+name+'」的选项')
    else if(input.required&&!Object.hasOwn(input,'default')&&(!old.required||Object.hasOwn(old,'default')))
      changes.set(old.name,'「'+name+'」改为必填且无默认值')
  }
  for(const input of next.values()){
    if(input.id)added.add(input.name)
    if(removed.has(input.name))changes.set(input.name,'「'+input.name+'」已删除后同名重建')
    else if(input.required&&!Object.hasOwn(input,'default'))changes.set(input.name,'新增必填参数「'+input.name+'」')
  }
  return {names,changes,added,removed}
}

// Arguments belong to the caller, inline bodies to a different frame.
// Feedback resolves at branch exit, after any per-turn result writes.
function inputBindings(steps,binding){
  const shadows=resultShadows({steps})
  function source(site){
    const result=shadows.get(site)?.get('参数')
    return result===undefined?'input':result?'result':'ambiguous'
  }
  walkSteps(steps,(node,order)=>{
    const where='当前宏 · 步骤 '+order,entry=source(node)
    editableReferences(node,(value,obj,key)=>binding(value,obj,key,where,entry))
    if(node.kind==='inline')return false
    if(node.kind==='flow'&&node.feedback){
      for(const [key,list] of Object.entries(branches(node))){
        if(Object.hasOwn(node.feedback,key))binding(node.feedback[key],node.feedback,key,where,source(list))
      }
    }
  })
  return source(steps)
}

// Build a reversible set of edits. Never replace a running macro or its nodes.
// Only the source macro owns the 参数.* namespace. A caller's values belong
// to that caller, even if both macros happen to use identical input names.
export function planEdit({item,action,names:edits,calls,path,triggerName}){
  const {names,changes,added,removed}=changedInputs(item.action?.inputs??[],action.inputs,edits)
  const destinations=new Set(names.values()),warnings=new Set(changes.values())
  const locations=new Set(),patches=[],affected=new Set()
  function patch(obj,key,value){
    if(value!==obj[key])patches.push({obj,key,value,old:obj[key],exists:Object.hasOwn(obj,key)})
  }
  function capture(name,where,argument=false){
    if(!added.has(name)||!item.action)return
    if(removed.has(name)||argument)
      throw new Error(where+' 的「'+name+'」会绑定到新参数。请先移除旧引用或为新参数换名，原值已保留。')
    if(changes.has(name))return
    warnings.add('保存将把已有的「'+name+'」绑定到新参数')
    locations.add(where)
  }
  function binding(value,obj,key,where,source){
    if(source==='result'||typeof value!=='string')return
    const parts=value.split('.')
    if(parts[0]!=='参数')return
    if(parts.length===1){
      // A copy or return exposes field names even when a swap preserves the key set.
      if(names.size||added.size)warnings.add('此处使用整个「参数」对象，修改后请检查后续步骤和调用方读取的字段')
      locations.add(where)
      return
    }
    if(changes.has(parts[1]))locations.add(where)
    if(names.has(parts[1])){
      if(source==='ambiguous')throw new Error(where+' 的「参数」可能被同名结果遮蔽，请先调整结果名称。')
      parts[1]=names.get(parts[1])
      patch(obj,key,parts.join('.'))
    }else if(destinations.has(parts[1])){
      if(removed.has(parts[1]))throw new Error(where+' 仍在读取已删除的「'+parts[1]+'」，请先调整引用。')
      // A formerly missing name can become present even in unary tests.
      // A swap has a source for both names and takes the migration path above.
      warnings.add('已有引用「参数.'+parts[1]+'」可能改为读取新参数，影响判断或返回值')
      locations.add(where)
    }else capture(parts[1],where)
  }
  const migrated=names.size||changes.size||added.size
  if(migrated){
    const source=inputBindings(item.steps,binding)
    if(action.output&&(action.output===item.action?.output||action.output==='参数'))
      binding(action.output,action,'output','当前宏 · 返回值',source)
    for(const p of action.presets??[]){
      if([...changes.keys()].some(k=>Object.hasOwn(p.args,names.get(k)??k)))locations.add('预设 · '+p.name)
      const before=item.action?.presets?.find(old=>p.id?old.id===p.id:old.name===p.name)
      if(before)for(const key of Object.keys(p.args)){
        if(JSON.stringify(p.args[key])===JSON.stringify(before.args[key]))capture(key,'预设 · '+p.name,true)
      }
    }
    function argumentsAt(node,where){
      const rows=node.drafts?.call??[]
      for(const key of [...Object.keys(node.args??{}),...Object.keys(node.drafts?.action??{}),...rows.map(r=>r.name)])
        if(!names.has(key))capture(key,where,true)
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
  const renamedKeys=new Set([...names.keys(),...destinations,...added])
  const migratedOutput=patches.some(p=>p.obj===action&&p.key==='output')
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
    if(node.kind==='macro'){
      // History restores steps only. The migrated output stays valid unless
      // a restored result named 参数 would take precedence over the inputs.
      if(migratedOutput)return stale||end!=='input'
      inspect(node.action?.output,end)
    }
    return stale
  }
  return {
    warnings:[...warnings],locations:[...locations],affected,
    staleInput:migrated?staleInput:undefined,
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
