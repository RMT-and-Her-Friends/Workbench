import {branches,branchPrefix,editableReferences,hasExecutable} from './step-links.js'

const scopes=new Map([['局部','local'],['宏','macro'],['共享','shared']])
const labels=new Map([...scopes].map(([label,scope])=>[scope,label]))
const reserved=new Set([...scopes.keys(),'参数'])
const valid=name=>typeof name==='string'&&name!==''&&name.trim()===name&&!/[.\p{Cc}]/u.test(name)

export const scoped=({scope,name})=>labels.get(scope)+'.'+name
export function bindingRoot(path,outputs){
  const parts=typeof path==='string'?path.split('.'):[]
  if(!parts.length||parts.some(k=>!k.trim()))throw new Error('请先修正变量路径。')
  const label=parts[0]
  return parts.length>1&&reserved.has(label)&&!outputs?.get(label)?label+'.'+parts[1]:label
}

function environment(parent){
  return {locals:new Map(parent?.locals),outputs:new Map(parent?.outputs)}
}

// lookup() gives ordinary action outputs named 宏, 局部 or 共享 precedence.
// If only some paths supply that output, a rename cannot preserve both meanings.
function mergeOutputs(env,paths){
  for(const label of reserved){
    if(paths.some(path=>path.outputs.has(label)))
      env.outputs.set(label,paths.every(path=>path.outputs.get(label)))
  }
}

function index(items,visit,outputs){
  const links=new Map(),sites=[]
  function location(item,node,order,disabled){
    if(outputs)return {disabled}
    const hits=new Map()
    sites.push(hits)
    return {item,node,order,disabled,hits}
  }
  function record(ctx,site,scope,name,obj,key,kinds,shadowed=false){
    const shared=scope==='shared',local=scope==='local'
    const route=local?ctx.route:[]
    const identity=[scope,shared?null:ctx.ownerId,shared?null:ctx.frameId,route]
    const id=JSON.stringify([...identity,name])
    let link=links.get(id)
    if(!link){
      link={key:id,scope,name,path:scoped({scope,name}),owner:shared?null:ctx.item,
        frame:shared?null:ctx.frame,frameOrder:shared?'':ctx.frameOrder,
        branch:local?ctx.branch:'',route,refs:[]}
      links.set(id,link)
    }
    if(shadowed)link.ambiguous=true
    if(!site.hits.has(link)){
      const {item,node,order,disabled}=site
      site.hits.set(link,{item,node,order,disabled,kinds:[]})
    }
    const ref=site.hits.get(link)
    for(const kind of kinds)if(!ref.kinds.includes(kind))ref.kinds.push(kind)
    visit?.(link,obj,key,identity)
  }
  function read(env,ctx,site){
    return (path,obj,key)=>{
      if(typeof path!=='string')return
      const [label,name]=path.split('.',2),scope=scopes.get(label)
      if(!scope||!valid(name)||env.outputs.get(label))return
      const source=scope==='local'?env.locals.get(name)??ctx:ctx
      record(source,site,scope,name,obj,key,['read'],env.outputs.has(label))
    }
  }
  function target(env,ctx,site){
    const {node}=site,{scope,name,op}=node
    if(!labels.has(scope)||!valid(name))return
    const kinds=op==='set'?['write']:op==='delete'?['delete']:
      op==='read'||op==='wait'?['read']:['read','write']
    // Operands have already been read. A set starts a branch's own binding,
    // while an increment, append or compare-set depends on the inherited value.
    const source=scope==='local'&&op!=='set'?env.locals.get(name)??ctx:ctx
    record(source,site,scope,name,node,'name',kinds)
    if(scope==='local'){
      if(op==='delete')env.locals.delete(name)
      else if(kinds.includes('write')&&op!=='compareSet')env.locals.set(name,source)
    }
  }
  function frame(item,ownerId,site){
    const node=site?.node??item,frameOrder=site?.order??''
    const ctx={item,ownerId,frame:node,frameOrder,frameId:site?node.id??frameOrder:null,route:[],branch:''}
    const env=environment()
    const steps=site?node.body:item.steps
    run(steps,env,ctx,site?frameOrder+'.A':'',!!site?.disabled)
    if(outputs)capture(steps,env)
    if(node.action?.output){
      if(outputs)return capture(node.action,env)
      const out=site??location(item,null,'返回值',false)
      read(env,ctx,out)(node.action.output,node.action,'output')
    }
  }
  function capture(site,env){
    if(env.outputs.size)outputs.set(site,new Map(env.outputs))
  }
  function inspect(node,env,ctx,site){
    if(outputs)return capture(node,env)
    editableReferences(node,read(env,ctx,site))
    if(node.kind==='variable')target(env,ctx,site)
    if(node.kind==='inline')frame(ctx.item,ctx.ownerId,site)
  }
  function run(steps,parent,ctx,prefix,disabled){
    let falls=true
    for(const [i,node] of steps.entries()){
      const order=prefix+(i+1),site=location(ctx.item,node,order,disabled||!!node.disabled)
      // Index disabled blocks internally without leaking writes to enabled steps.
      const env=node.disabled?environment(parent):parent
      inspect(node,env,ctx,site)
      let reaches=!['break','continue','return'].includes(node.kind)
      if(node.kind==='group')reaches=run(node.body,env,ctx,order+'.A',site.disabled)
      else if(['if','while','try','flow'].includes(node.kind)){
        const paths=new Map(),stopped=[]
        for(const [j,[key,list]] of Object.entries(branches(node)).entries()){
          const branch=branchPrefix(order,j)
          const child=environment(env),inner={...ctx,branch,route:[...ctx.route,[node.id??order,key]]}
          if(node.kind==='flow'&&reserved.has(node.itemAs))child.outputs.set(node.itemAs,true)
          if(run(list,child,inner,branch,site.disabled))paths.set(key,child)
          else if(node.kind==='if')stopped.push(child)
          if(node.kind==='flow'&&node.feedback&&Object.hasOwn(node.feedback,key)){
            if(outputs)capture(list,child)
            else read(child,inner,site)(node.feedback[key],node.feedback,key)
          }
        }
        if(node.kind==='if'){
          reaches=paths.size>0
          // If neither branch continues, keep the bindings of dormant steps
          // and the fallback output without making this path reachable.
          mergeOutputs(env,reaches?[...paths.values()]:stopped)
        }else if(node.kind==='try'){
          reaches=paths.has('finally')&&(paths.has('body')||paths.has('catch')&&hasExecutable(node.catch))
        }
      }
      if(reserved.has(node.saveAs)&&['tool','flow','call','inline','task','variable'].includes(node.kind))
        env.outputs.set(node.saveAs,true)
      if(!node.disabled&&!reaches)falls=false
    }
    return falls
  }
  for(const [i,item] of items.entries())if(item.kind==='macro')frame(item,item.id??i)
  // Feedback and inline outputs resolve after their bodies, but the result
  // list follows the cards' display order and includes each card only once.
  for(const site of sites)for(const [link,ref] of site)link.refs.push(ref)
  return links
}

export function variableLinks(items,visit){
  return [...index(items,visit).values()]
}

// Keyed by step at entry, branch list at feedback, and root steps or action
// at exit. True = ordinary result, false = possible result, absent = scope.
export function resultShadows({steps,action}){
  const outputs=new WeakMap()
  index([{kind:'macro',steps,action}],undefined,outputs)
  return outputs
}

// Only rewrite bindings on detached imports. Include untouched names in the
// commit check too, since a running macro can create them during preview.
export function isolateShared(copies,items,shared,renames){
  const taken=new Set(shared)
  for(const link of variableLinks(items))if(link.scope==='shared')taken.add(link.name)
  const links=variableLinks(copies,(link,obj,key)=>{
    if(link.scope==='shared'&&taken.has(link.name))(link.fields??=[]).push({obj,key})
  }).filter(link=>link.scope==='shared')
  const used=new Set([...taken,...links.map(link=>link.name)])
  return links.map(({name,path,fields,ambiguous})=>{
    if(!fields)return name
    if(ambiguous)throw new Error('「'+path+'」可能指向同名动作结果，请在源宏中调整名称再分享。')
    let to=name+'_导入'
    for(let i=2;used.has(to);i++)to=name+'_导入'+i
    used.add(to)
    renames.push({kind:'shared',from:name,to})
    for(const {obj,key} of fields)obj[key]=obj[key]===name?to:'共享.'+to+obj[key].slice(path.length)
    return to
  })
}

export function renameVariable(items,link,newName,{restore=false}={}){
  if(!valid(newName))throw new Error('请填写变量名，不能包含点号、控制字符或首尾空格。')
  const edits=[],expected=[]
  let nextKey
  const links=index(items,(current,obj,key,identity)=>{
    expected.push(current.key)
    if(current.key!==link.key)return
    nextKey??=JSON.stringify([...identity,newName])
    const old=obj[key]
    edits.push({obj,key,old,value:old===current.name?newName:
      labels.get(current.scope)+'.'+newName+old.slice(current.path.length)})
  })
  const current=links.get(link.key)
  if(!current)throw new Error('变量引用已变化，请重新选择变量。')
  if(current.name===newName)return current.key
  if(current.ambiguous)throw new Error('此路径也可能指向同名动作结果，请先调整结果名称。')
  for(const other of links.values()){
    if(other.scope!==current.scope||other.name!==newName||other.frame!==current.frame)continue
    // Siblings never see each other. Ancestors and descendants can capture
    // each other's reads, even when only an increment uses the old value.
    const overlaps=current.route.every(([id,key],i)=>!other.route[i]||
      other.route[i][0]===id&&other.route[i][1]===key)
    if(other.key===nextKey||overlaps&&!restore)
      throw new Error('已有同名变量「'+other.path+'」，改名会导致冲突或遮蔽。')
  }
  // Removing a shadow can expose an outer value after a nested delete.
  // Check untouched references too, both when renaming and restoring.
  let i=0,verified=false
  try{
    for(const {obj,key,value} of edits)obj[key]=value
    index(items,after=>{
      const before=expected[i++]
      if(after.key!==(before===current.key?nextKey:before))
        throw new Error('重命名会改变其他引用的作用域，请先调整同名变量。')
    })
    if(i!==expected.length)throw new Error('重命名会丢失变量引用。')
    verified=true
  }finally{
    if(!verified)for(const {obj,key,old} of edits)obj[key]=old
  }
  return nextKey
}
