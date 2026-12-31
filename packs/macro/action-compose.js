import {offlineForm} from './tool-definition.js'
import {definitionIssue} from './action.js'
import {predicateIssue} from './predicate.js'
import {targetIssue} from './target.js'
import {branches,hasExecutable,loopBody,references} from './action-links.js'
import {bindingRoot,isolateShared,resultShadows,scoped} from './variable-links.js'
export {branches,references,portableSteps,definition}

const object=v=>!!v&&typeof v==='object'&&!Array.isArray(v)
const text=v=>typeof v==='string'&&!!v.trim()
// Any controller may request the same branch again. The loop flag only
// determines which controller handles break and continue.
const mayRepeat=n=>n.kind==='while'||n.kind==='flow'

// Inline arguments and saveAs belong to the caller. Its body is a separate
// macro, even when the block itself is nested in a loop or another block.
function selectionScope(list,scope,nodes=scope.steps){
  if(nodes===list)return scope
  for(const n of nodes){
    const owner=n.kind==='inline'?{steps:n.body,action:n.action}:scope
    for(const branch of Object.values(branches(n))){
      const found=selectionScope(list,owner,branch)
      if(found)return found
    }
  }
}

// Locate by array identity. Ordinary results can pass out of an if, but a
// loop turn or try/catch phase retains only writes to macro-scoped variables.
function selectionContext(item,list,start,count){
  const needed=new Set(),outsideWrites=new Set()
  const available=new Set(),deleted=new Set()
  const end=start+count
  let repeated=false
  function read(path,ordinary,local,outputs){
    if(!text(path))return
    const key=bindingRoot(path,outputs)
    // A conditional result may hide a scoped variable on just one path.
    // Preserve both dependencies until we can check the selected writes.
    const label=path.split('.',1)[0]
    if(ordinary&&outputs?.get(label)===false)needed.add(label)
    if(key.startsWith('宏.')||(key.startsWith('局部.')?local:ordinary))needed.add(key)
  }
  function scan(nodes,after=false,local=false,inRepeat=false){
    if(nodes===list)repeated=inRepeat
    for(const [index,n] of nodes.entries()){
      if(nodes===list&&index>=start&&index<end){
        after=local=true
        continue
      }
      // Groups share both ordinary results and local variables with their parent.
      if(n.kind==='group'){
        const inside=scan(n.body,after,local,inRepeat)
        after=inside.after
        local=inside.local
        continue
      }
      references(n,path=>read(path,after,local,shadows.get(n)))
      if(n.kind==='inline')continue
      if(n.kind==='variable'){
        if(n.op!=='set')read(scoped(n),after,local)
        if(n.op!=='read')outsideWrites.add(scoped(n))
        if(n.op==='delete')deleted.add(scoped(n))
      }
      let escapes=false
      for(const [key,branch] of Object.entries(branches(n))){
        const child=scan(branch,after,local,inRepeat||mayRepeat(n))
        if(n.feedback?.[key])read(n.feedback[key],child.after,child.local,shadows.get(branch))
        if(child.after&&n.kind==='if')escapes=true
      }
      if(escapes)after=true
    }
    return {after,local}
  }
  const scope=selectionScope(list,item)
  if(!scope)throw new Error('所选步骤已变更，请重新选择。')
  const shadows=resultShadows(scope),entry=shadows.get(list[start])??new Map()
  const {after,local}=scan(scope.steps)
  for(const [key,bound] of entry)if(bound)available.add(key)
  // Declared inputs are always bound (possibly to JSON null). A preceding
  // assignment in this list also runs before entry, barring a later delete.
  for(const p of scope.action?.inputs??[])available.add('参数.'+p.name)
  for(const n of list.slice(0,start)){
    if(n.disabled)continue
    if(n.saveAs)available.add(n.saveAs)
    if(n.kind==='variable'&&!deleted.has(scoped(n))&&['set','add','subtract','append','read'].includes(n.op))
      available.add(scoped(n))
  }
  if(scope.action?.output)read(scope.action.output,after,local,shadows.get(scope.action))
  return {needed,outsideWrites,entry,repeated,available}
}

export function extractAction({item,list,start,count,name,uuid,isLoop=()=>false}){
  if(!text(name))throw new Error('请填写动作名称。')
  if(!Array.isArray(list)||!Number.isInteger(start)||!Number.isInteger(count)||start<0||count<1||start+count>list.length)
    throw new Error('请在同一分支中选择连续步骤。')
  const steps=structuredClone(list.slice(start,start+count))
  if(!hasExecutable(steps))throw new Error('请至少选择一个已启用的动作。')
  const {needed,outsideWrites,entry,repeated,available}=selectionContext(item,list,start,count)
  const inputs=[],bindings=new Map(),initial=new Map()
  const repeatedReads=[]
  function input(key,guarded,optional=false){
    if(key.startsWith('宏.'))for(const reads of repeatedReads)reads.add(key)
    if(!bindings.has(key)){
      // Preflight guarantees ordinary results and local roots on every
      // reaching path. Macro variables and undeclared parameters may be
      // absent. Unary tests even allow an unknown ordinary result.
      if(!available.has(key)&&(optional||guarded&&(key.startsWith('宏.')||key.startsWith('参数.'))))
        throw new Error('封装会提前读取可能不存在的「'+key+'」，请将初始化步骤一起封装，或将判断留在原宏中。')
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
  function conflict(label){
    throw new Error('变量名与作用域冲突，请先重命名「'+label+'」。')
  }
  function run(nodes,state,loop,top=false,feedback=null,branchKey=''){
    function bind(path,guarded=!top,optional=false){
      const key=bindingRoot(path,entry),label=key.split('.',1)[0]
      if(check(state,label))return path
      if(entry.get(label)===false)conflict(label)
      if(key.startsWith('共享.')||check(state,key))return path
      return input(key,guarded,optional)+path.slice(key.length)
    }
    for(const n of nodes){
      if(n.disabled||n.kind==='comment')continue
      if(n.kind==='group'){
        run(n.body,state,loop,top)
        continue
      }
      if(n.kind==='return')throw new Error('「结束宏」不能跨宏返回，请将它留在原宏中。')
      if(!loop&&['break','continue'].includes(n.kind))throw new Error('不能跨宏跳出或继续外层循环，请连同循环一起封装。')
      if(n.saveAs==='参数'||n.itemAs==='参数')throw new Error('请先将结果「参数」改名，以免覆盖动作输入。')
      if(Object.keys(n.drafts||{}).length)throw new Error('请先修正未完成的参数编辑。')
      // Controller arguments are resolved once, before the first turn.
      // Probes, while conditions and branch feedback can run on every turn.
      if(n.kind==='flow')references({kind:'flow',args:n.args},path=>bind(path))
      const reads=mayRepeat(n)?new Set():null
      if(reads)repeatedReads.push(reads)
      if(n.kind==='flow'){
        if(n.probe)references(n.probe,path=>bind(path,true))
      }else if(n.kind==='if'||n.kind==='while'){
        references(n,path=>bind(path),path=>bind(path,true,true))
      }else references(n,path=>bind(path),path=>bind(path,true))
      if(n.kind==='variable'&&n.scope!=='shared'){
        const key=scoped(n)
        if(n.op!=='set'&&!check(state,key)){
          if(n.op==='read'){
            // A variable read takes a scope and name, not a binding expression.
            const label=key.split('.',1)[0]
            if(entry.has(label))conflict(label)
            initial.set(key,{kind:'variable',scope:n.scope,name:n.name,op:'set',value:{$var:input(key,!top)}})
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
      if(['flow','while','try'].includes(n.kind)){
        const childLoop=loop||loopBody(n,isLoop)
        for(const [key,branch] of Object.entries(branches(n))){
          const local=new Map(state)
          if(n.itemAs)local.set(n.itemAs,true)
          if(n.kind==='try'&&key==='catch')local.set('错误',true)
          run(branch,local,childLoop,false,n.feedback,key)
          for(const name of local.keys())if(name.startsWith('宏.')&&!state.has(name)){
            // Binding a loop-carried value as an input would freeze it at entry.
            if(reads?.has(name))
              throw new Error('「'+name+'」可能沿用上一轮的值，请将初始化步骤一起封装。')
            state.set(name,false)
          }
        }
        if(reads)repeatedReads.pop()
      }
      if(n.saveAs)state.set(n.saveAs,true)
    }
    if(feedback?.[branchKey])feedback[branchKey]=bind(feedback[branchKey])
    return state
  }
  const state=run(steps,new Map(),false,true)
  // A new action frame is created on every turn of the enclosing loop.
  // A value read before its first write must survive into the next frame.
  if(repeated)for(const key of bindings.keys())if(key.startsWith('宏.')&&state.has(key))
    throw new Error('「'+key+'」可能沿用上一轮的值，请连同初始化和循环一起封装。')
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
export function copyRunLimit(source,out){
  const seconds=source.maxRunSeconds
  if(seconds===undefined)return
  if(!Number.isInteger(seconds)||seconds<0||seconds>604800)throw new Error('最长运行时间应为 0 至 604800 秒。')
  out.maxRunSeconds=seconds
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
      requireValid(text(p?.name)&&object(p.args)&&(p.id===undefined||idValid(p.id)))
      return pick(p,'id name args')
    })
  }
  const issue=definitionIssue(action)
  if(issue)throw new Error('动作包格式不正确，'+issue)
  return action
}
function complete(n){
  if(n?.drafts&&Object.keys(n.drafts).length)throw new Error('请先修正未完成的参数编辑。')
}
function portableSteps(nodes,dependency,newId,follow=false){
  const ids=new Set()
  function list(steps,depth){
    requireValid(Array.isArray(steps)&&depth<=64)
    return steps.map(n=>step(n,depth))
  }
  function step(n,depth){
    requireValid(idValid(n?.id)&&!ids.has(n.id)&&(n.disabled===undefined||typeof n.disabled==='boolean'))
    ids.add(n.id)
    complete(n)
    requireValid(n.note===undefined||typeof n.note==='string')
    const out={...pick(n,'kind disabled note'),id:newId(n.id)}
    function copy(keys){Object.assign(out,pick(n,keys))}
    switch(n.kind){
      case 'comment':requireValid(typeof n.note==='string');break
      case 'group':
        requireValid(text(n.title)&&(n.collapsed===undefined||typeof n.collapsed==='boolean'))
        copy('title collapsed')
        out.body=list(n.body,depth+1)
        break
      case 'break':case 'continue':break
      case 'return':copy('value');break
      case 'if':case 'while':
        requireValid(!predicateIssue(n))
        copy('left op right join')
        if(n.extra)out.extra=n.extra.map(term=>pick(term,'left op right'))
        if(n.kind==='while'){
          copy('maxIterations')
          out.body=list(n.body,depth+1)
        }else{
          out.then=list(n.then,depth+1)
          out.else=list(n.else,depth+1)
        }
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
        requireValid(['wait','query','pause','resume','stop'].includes(n.op)&&Object.hasOwn(n,'taskId'))
        copy('op taskId timeoutMs saveAs')
        break
      case 'call':case 'inline':
        requireValid(object(n.args)&&[undefined,'sync','async'].includes(n.mode)&&
          (n.detached===undefined||typeof n.detached==='boolean'))
        requireValid(n.linkedPresetId===undefined||idValid(n.linkedPresetId))
        copy('mode detached args saveAs linkedPresetId')
        if(n.kind==='call'){
          requireValid(idValid(n.macroId))
          out.macroId=dependency(n.macroId)
        }else{
          requireValid(text(n.title)&&n.macroId===undefined&&(n.saveAs===undefined||typeof n.saveAs==='string'))
          copy('title')
          copyRunLimit(n,out)
          if(n.action!==undefined)out.action=definition(n.action)
          out.body=list(n.body,depth+1)
        }
        break
      case 'target':
        requireValid(['desktop','window','foreground'].includes(n.scope)&&Array.isArray(n.locators))
        copy('scope windowTitle timeoutMs targetAction')
        out.locators=n.locators.map(l=>{
          complete(l)
          requireValid(text(l?.type)&&object(l.args))
          const slot=pick(l,'type args plugin server rawName definition')
          const form=l.type==='plugin'&&offlineForm(l)
          if(form)slot.actionForm=form
          return slot
        })
        requireValid(!targetIssue(out,null))
        break
      case 'tool':case 'flow':
        requireValid(text(n.plugin)&&text(n.server)&&text(n.rawName)&&object(n.args))
        copy('title plugin server rawName definition args saveAs')
        {const form=offlineForm(n);if(form)out.actionForm=form}
        if(follow&&n.kind==='tool'&&n.inheritFields!==undefined){
          const fields=n.inheritFields
          requireValid(Array.isArray(fields)&&fields.length>0&&fields.length<=256&&
            fields.every(key=>text(key)&&!['__proto__','constructor','prototype'].includes(key))&&
            new Set(fields).size===fields.length&&text(n.definition))
          out.inheritFields=[...fields]
        }
        if(n.kind==='tool'&&n.failure!=null){
          complete(n.failure)
          out.failure=pick(n.failure,'retries delayMs timeoutMs ignore continueOnUnknown requireMatch')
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
function bundle(rootId,source,newId=id=>id,follow=false){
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
    copyRunLimit(item,copy)
    if(item.action!==undefined)copy.action=definition(item.action)
    copies.set(id,copy)
    visiting.add(id)
    copy.steps=portableSteps(item.steps,visit,newId,follow)
    visiting.delete(id)
    return copy.id
  }
  visit(rootId)
  if(!copies.get(rootId).action)throw new Error('请先将根宏设为自定义动作。')
  return [...copies.values()]
}
export function exportAction({item,items,follow=false}){
  requireValid(item?.kind==='macro'&&Array.isArray(items))
  const source=[item,...items.filter(m=>m.kind==='macro'&&m.id!==item.id)]
  return {format,version:1,root:item.id,items:bundle(item.id,source,undefined,follow),...(follow?{followDefaults:true}:{})}
}
export function importAction({data,items,uuid,shared=[]}){
  if(data?.format!==format||data.version!==1)throw new Error('无法识别动作包或版本不受支持。')
  requireValid(idValid(data.root)&&Array.isArray(data.items))
  const used=new Set([...items,...data.items].map(i=>i?.id))
  function fresh(){
    const id=uuid()
    if(!idValid(id)||used.has(id))throw new Error('新编号无效或重复，请重试。')
    used.add(id)
    return id
  }
  const copies=bundle(data.root,data.items,fresh,data.followDefaults===true)
  if(copies.length!==data.items.length)throw new Error('动作包包含未被引用的宏，请重新导出。')
  const names=new Set(items.map(i=>i.name))
  for(const copy of copies){
    const base=copy.name
    for(let i=2;names.has(copy.name);i++)copy.name=base+' '+i
    names.add(copy.name)
  }
  const renames=[]
  const sharedNames=isolateShared(copies,items,shared,renames)
  return {action:copies[0],root:copies[0],items:copies,renames,sharedNames}
}
