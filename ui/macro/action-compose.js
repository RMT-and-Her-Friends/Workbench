// Only visit fields that the macro interpreter resolves. A literal containing
// "$var" and other keys is data, as are target locators and window selectors.
const object=v=>!!v&&typeof v==='object'&&!Array.isArray(v)
const text=v=>typeof v==='string'&&!!v.trim()
const scoped=n=>({local:'局部',macro:'宏',shared:'共享'})[n.scope]+'.'+n.name
function root(path){
  if(!text(path)||path.split('.').some(k=>!k.trim()))throw new Error('请先修正变量路径。')
  const parts=path.split('.')
  return parts.length>1&&['参数','局部','宏','共享'].includes(parts[0])?parts.slice(0,2).join('.'):parts[0]
}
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
    case 'tool':case 'flow':case 'call':
      Object.values(n.args).forEach(value)
      if(n.probe)references(n.probe,visit)
  }
}
export function branches(n){
  if(n.kind==='if')return {then:n.then,else:n.else}
  if(n.kind==='try')return {body:n.body,catch:n.catch,finally:n.finally}
  return n.kind==='flow'?n.branches:{}
}

// Locate by array identity. Ordinary results can pass out of an if, but a
// loop turn or try/catch phase retains only writes to macro-scoped variables.
function selectionContext(item,list,start,count,isLoop){
  const needed=new Set(),outsideWrites=new Set(),reserved=new Set()
  const end=start+count
  let found=false,repeated=false
  function read(path,ordinary,local){
    if(!text(path))return
    const key=root(path)
    if(key.startsWith('宏.')||(key.startsWith('局部.')?local:ordinary))needed.add(key)
  }
  function scan(nodes,after=false,local=false,inLoop=false){
    if(nodes===list){found=true;repeated=inLoop}
    for(const [index,n] of nodes.entries()){
      for(const name of [n.saveAs,n.itemAs])if(['参数','局部','宏','共享'].includes(name))reserved.add(name)
      if(nodes===list&&index>=start&&index<end){
        after=local=true
        continue
      }
      const see=path=>read(path,after,local)
      references(n,see)
      if(n.kind==='variable'){
        if(n.op!=='set')see(scoped(n))
        if(n.op!=='read')outsideWrites.add(scoped(n))
      }
      let escapes=false
      for(const [key,branch] of Object.entries(branches(n))){
        const child=scan(branch,after,local,inLoop||n.kind==='flow'&&isLoop(n))
        if(n.feedback?.[key])read(n.feedback[key],child,local||branch===list)
        if(child&&n.kind==='if')escapes=true
      }
      if(escapes)after=true
    }
    return after
  }
  const escapes=scan(item.steps)
  if(item.action?.output)read(item.action.output,escapes,list===item.steps)
  if(!found)throw new Error('所选步骤已变更，请重新选择。')
  return {needed,outsideWrites,reserved,repeated}
}

export function extractAction({item,list,start,count,name,uuid,isLoop=()=>false}){
  if(!text(name))throw new Error('请填写动作名称。')
  if(!Array.isArray(list)||!Number.isInteger(start)||!Number.isInteger(count)||start<0||count<1||start+count>list.length)
    throw new Error('请在同一分支中选择连续步骤。')
  const steps=structuredClone(list.slice(start,start+count))
  if(!steps.some(n=>!n.disabled))throw new Error('请至少选择一个已启用的步骤。')
  const {needed,outsideWrites,reserved,repeated}=selectionContext(item,list,start,count,isLoop)
  const inputs=[],bindings=new Map(),initial=new Map()
  function input(key){
    if(!bindings.has(key)){
      const base=key.split('.').at(-1)
      let label=base
      for(let i=2;inputs.some(p=>p.name===label);i++)label=base+' '+i
      bindings.set(key,label)
      inputs.push({name:label,type:'json',required:true})
    }
    return '参数.'+bindings.get(key)
  }
  // true = definitely produced here, false = only some paths produce it.
  // Missing keys still refer to the caller. Do not redirect a conditional
  // update to the original input, which would lose the new value.
  function check(state,key){
    if(state.get(key)===false)throw new Error('变量「'+key+'」只在部分分支中赋值，请将初始化步骤一起封装。')
    return state.has(key)
  }
  function run(nodes,state,loop,top=false,feedback=null,branchKey=''){
    function bind(path){
      const key=root(path)
      if(reserved.has(path.split('.')[0]))throw new Error('变量名与作用域冲突，请先重命名「'+path.split('.')[0]+'」。')
      if(key.startsWith('共享.')||check(state,key))return path
      return input(key)+path.slice(key.length)
    }
    for(const n of nodes){
      if(n.disabled)continue
      if(n.kind==='return')throw new Error('「结束宏」不能跨宏返回，请将它留在原宏中。')
      if(!loop&&['break','continue'].includes(n.kind))throw new Error('不能跨宏跳出或继续外层循环，请连同循环一起封装。')
      if(n.saveAs==='参数'||n.itemAs==='参数')throw new Error('请先将结果「参数」改名，以免覆盖动作输入。')
      if(Object.keys(n.drafts||{}).length)throw new Error('请先修正未完成的参数编辑。')
      references(n,bind)
      if(n.kind==='variable'&&n.scope!=='shared'){
        const key=scoped(n)
        if(n.op!=='set'&&!check(state,key)){
          if(n.op==='read'){
            // A variable read takes a scope and name, not a binding expression.
            initial.set(key,{kind:'variable',scope:n.scope,name:n.name,op:'set',value:{$var:input(key)}})
          }else if(repeated&&n.scope==='macro'){
            throw new Error('「'+key+'」可能沿用上一轮的值，请连同循环一起封装。')
          }else if(outsideWrites.has(key)||bindings.has(key)){
            throw new Error('「'+key+'」需要原宏中的旧值，请将初始化步骤一起封装。')
          }
        }
        if(n.op!=='read'){
          if((top||n.scope==='macro')&&needed.has(key))
            throw new Error('封装后无法将「'+key+'」的写入带回原宏，请将使用它的步骤一起封装。')
          state.set(key,true)
        }
      }
      if(n.kind==='if'){
        const a=run(n.then,new Map(state),loop),b=run(n.else,new Map(state),loop)
        for(const key of new Set([...a.keys(),...b.keys()]))
          if(!key.startsWith('局部.'))state.set(key,!!a.get(key)&&!!b.get(key))
      }
      if(n.kind==='flow'||n.kind==='try'){
        for(const [key,branch] of Object.entries(branches(n))){
          const local=new Map(state)
          if(n.itemAs)local.set(n.itemAs,true)
          if(n.kind==='try'&&key==='catch')local.set('错误',true)
          run(branch,local,loop||n.kind==='flow'&&isLoop(n),false,n.feedback,key)
          for(const name of local.keys())if(name.startsWith('宏.')&&!state.has(name))state.set(name,false)
        }
      }
      if(n.saveAs)state.set(n.saveAs,true)
    }
    if(feedback?.[branchKey])feedback[branchKey]=bind(feedback[branchKey])
    return state
  }
  const state=run(steps,new Map(),false,true)
  const outputs=[...state.keys()].filter(key=>!key.includes('.')&&needed.has(key))
  if(outputs.length>1)throw new Error('后续步骤需要多个返回值（'+outputs.join('、')+'），请调整选择范围。')
  const output=outputs[0]
  if(output)check(state,output)
  const action={kind:'macro',id:uuid(),parent:item.parent??null,name:name.trim(),
    action:{enabled:true,inputs,...(output?{output}:{})},steps}
  steps.unshift(...[...initial.values()].map(n=>({...n,id:uuid()})))
  const args=Object.fromEntries([...bindings].map(([key,label])=>[label,{$var:key}]))
  const call={kind:'call',id:uuid(),macroId:action.id,mode:'sync',args,saveAs:output||''}
  return {action,call}
}

// The file is a portable definition. Only copy editor fields, never grants,
// triggers, run history, breakpoints, or interpreter-generated properties.
const format='rmt-workbench-action'
const idValid=s=>text(s)&&/^[A-Za-z0-9_-]+$/.test(s)
function requireValid(ok){
  if(!ok)throw new Error('动作包格式不正确，请检查宏、步骤及参数。')
}
function pick(from,keys){
  requireValid(object(from))
  return structuredClone(Object.fromEntries(keys.split(' ').filter(k=>Object.hasOwn(from,k)).map(k=>[k,from[k]])))
}
function definition(source){
  const action=pick(source,'enabled description output')
  requireValid(typeof action.enabled==='boolean'&&Array.isArray(source.inputs))
  action.inputs=source.inputs.map(p=>{
    requireValid(text(p?.name)&&text(p.type))
    return pick(p,'name type required default options')
  })
  if(source.presets!==undefined){
    requireValid(Array.isArray(source.presets))
    action.presets=source.presets.map(p=>{
      requireValid(text(p?.name)&&object(p.args))
      return pick(p,'name args')
    })
  }
  return action
}
function complete(n){
  if(n?.drafts&&Object.keys(n.drafts).length)throw new Error('请先修正未完成的参数编辑。')
}
function portableSteps(nodes,dependency,newId){
  const ids=new Set()
  function list(steps,depth){
    requireValid(Array.isArray(steps)&&depth<=64)
    return steps.map(n=>step(n,depth))
  }
  function step(n,depth){
    requireValid(idValid(n?.id)&&!ids.has(n.id)&&(n.disabled===undefined||typeof n.disabled==='boolean'))
    ids.add(n.id)
    complete(n)
    const out={...pick(n,'kind disabled'),id:newId(n.id)}
    function copy(keys){Object.assign(out,pick(n,keys))}
    switch(n.kind){
      case 'break':case 'continue':break
      case 'return':copy('value');break
      case 'if':
        requireValid(text(n.left)&&['eq','ne','lt','le','gt','ge'].includes(n.op)&&Object.hasOwn(n,'right'))
        copy('left op right')
        out.then=list(n.then,depth+1)
        out.else=list(n.else,depth+1)
        break
      case 'try':
        for(const key of ['body','catch','finally'])out[key]=list(n[key],depth+1)
        break
      case 'variable':
        requireValid(text(n.name)&&['local','macro','shared'].includes(n.scope)&&
          ['set','read','add','subtract','append','delete','compareSet','wait'].includes(n.op))
        copy('scope name op value expected timeoutMs saveAs')
        break
      case 'task':
        requireValid(['wait','query','stop'].includes(n.op)&&Object.hasOwn(n,'taskId'))
        copy('op taskId timeoutMs saveAs')
        break
      case 'call':
        requireValid(object(n.args)&&idValid(n.macroId)&&[undefined,'sync','async'].includes(n.mode)&&
          (n.detached===undefined||typeof n.detached==='boolean'))
        copy('mode detached args saveAs')
        out.macroId=dependency(n.macroId)
        break
      case 'target':
        requireValid(['desktop','window','foreground'].includes(n.scope)&&Array.isArray(n.locators))
        copy('scope windowTitle timeoutMs')
        out.locators=n.locators.map(l=>{
          complete(l)
          requireValid(text(l?.type)&&object(l.args))
          return pick(l,'type args plugin server rawName definition')
        })
        break
      case 'tool':case 'flow':
        requireValid(text(n.plugin)&&text(n.server)&&text(n.rawName)&&object(n.args))
        copy('title plugin server rawName definition args saveAs')
        if(n.kind==='tool'&&n.failure!=null){
          complete(n.failure)
          out.failure=pick(n.failure,'retries delayMs timeoutMs ignore requireMatch')
        }
        if(n.kind==='flow'){
          requireValid(object(n.branches)&&(n.feedback===undefined||object(n.feedback)))
          copy('itemAs feedback')
          if(n.probe!=null){
            requireValid(n.probe.kind==='tool')
            out.probe=step(n.probe,depth)
          }
          out.branches=Object.fromEntries(Object.entries(n.branches).map(([k,b])=>[k,list(b,depth+1)]))
        }
        break
      default:throw new Error('动作包中包含无法识别的步骤。')
    }
    return out
  }
  return list(nodes,1)
}

// Both directions use the same traversal, including disabled calls. A diamond
// has a single copy of its shared dependency, and the root is always first.
function bundle(rootId,source,newId=id=>id){
  const lookup=new Map(),copies=new Map(),visiting=new Set()
  for(const item of source){
    requireValid(item?.kind==='macro'&&idValid(item.id)&&!lookup.has(item.id))
    lookup.set(item.id,item)
  }
  function visit(id){
    if(visiting.has(id))throw new Error('动作包中存在循环调用，请检查宏之间的调用关系。')
    if(copies.has(id))return copies.get(id).id
    const item=lookup.get(id)
    if(!item)throw new Error('动作包缺少引用的宏「'+id+'」，请重新导出完整动作。')
    requireValid(visiting.size<64&&text(item.name))
    const copy={id:newId(id),kind:'macro',name:item.name,parent:null}
    if(item.action!==undefined)copy.action=definition(item.action)
    copies.set(id,copy)
    visiting.add(id)
    copy.steps=portableSteps(item.steps,visit,newId)
    visiting.delete(id)
    return copy.id
  }
  visit(rootId)
  if(!copies.get(rootId).action)throw new Error('请先将根宏设为自定义动作。')
  return [...copies.values()]
}
export function exportAction({item,items}){
  requireValid(item?.kind==='macro'&&Array.isArray(items))
  const source=[item,...items.filter(m=>m.kind==='macro'&&m.id!==item.id)]
  return {format,version:1,root:item.id,items:bundle(item.id,source)}
}
export function importAction({data,items,uuid}){
  if(data?.format!==format||data.version!==1)throw new Error('无法识别动作包或版本不受支持。')
  requireValid(idValid(data.root)&&Array.isArray(data.items))
  const used=new Set([...items,...data.items].map(i=>i?.id))
  function fresh(){
    const id=uuid()
    if(!idValid(id)||used.has(id))throw new Error('新编号无效或重复，请重试。')
    used.add(id)
    return id
  }
  const copies=bundle(data.root,data.items,fresh)
  if(copies.length!==data.items.length)throw new Error('动作包包含未被引用的宏，请重新导出。')
  const names=new Set(items.map(i=>i.name))
  for(const copy of copies){
    const base=copy.name
    for(let i=2;names.has(copy.name);i++)copy.name=base+' '+i
    names.add(copy.name)
  }
  return {action:copies[0],items:copies}
}
