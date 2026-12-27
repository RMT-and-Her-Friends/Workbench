import {definition,portableSteps} from './action-compose.js'
import {references,walkSteps} from './action-links.js'
import {calendarIssue,intervalIssue} from './calendar.js'
import {failureIssue} from './failure.js'
import {hotkeyModes,keys,modifiers} from './hotkeys.js'
import {variableLinks} from './variable-links.js'
import {taskIssue,variableIssue} from './variables.js'
import {windowIssue} from './window.js'

const format='rmt-workbench-library'
const itemLimit=10000
const folderDepthLimit=64
const text=v=>typeof v==='string'&&!!v.trim()
const record=v=>!!v&&typeof v==='object'&&!Array.isArray(v)
const validId=id=>typeof id==='string'&&/^[A-Za-z0-9_-]+$/.test(id)
const validName=s=>typeof s==='string'&&s===s.trim()&&!/[.\p{Cc}]/u.test(s)
const range=(value,min,max)=>Number.isInteger(value)&&value>=min&&value<=max
function check(ok,message='宏包格式不正确，请检查宏、步骤及参数。'){
  if(!ok)throw new Error(message)
}

// Bound arbitrary JSON (including plugin arguments) before cloning it or
// indexing bindings. The native JSON decoder also needs room for its envelope.
function checkTree(value,depth=0){
  check(depth<=110,'宏包内容嵌套过深，请拆分后再试。')
  if(typeof value==='number')check(Number.isFinite(value),'宏包中的数值超出范围。')
  if(!value||typeof value!=='object')return
  for(const child of Object.values(value))checkTree(child,depth+1)
}

function copyFields(source,out,fields){
  for(const key of fields.split(' ')){
    if(Object.hasOwn(source,key))out[key]=structuredClone(source[key])
  }
}
function limit(source,out){
  if(source.maxRunSeconds===undefined)return
  check(range(source.maxRunSeconds,0,604800),'最长运行时间应为 0 至 604800 秒。')
  out.maxRunSeconds=source.maxRunSeconds
}
function checkStep(n){
  for(const key of ['saveAs','itemAs'])check(n[key]===undefined||validName(n[key]),'请检查步骤结果的变量名。')
  for(const key of ['title','definition'])check(n[key]===undefined||typeof n[key]==='string')
  if(n.timeoutMs!==undefined)check(Number.isSafeInteger(n.timeoutMs)&&n.timeoutMs>=0,'请检查步骤的超时时间。')
  const issue=n.kind==='variable'?variableIssue(n):n.kind==='task'?taskIssue(n):failureIssue(n.failure,true)
  if(issue)throw new Error(issue)
  const path=s=>check(text(s)&&s.split('.').every(p=>p.trim()),'请检查宏包中的变量引用。')
  references(n,path)
  if(n.kind==='flow'){
    if(n.probe)check(!n.probe.disabled&&!n.probe.failure,'请检查流程中的检测动作。')
    for(const [key,value] of Object.entries(n.feedback??{})){
      check(Object.hasOwn(n.branches,key),'流程的回传分支不存在。')
      if(value!=='')path(value)
    }
  }
}

// Monitor nodes are never macro calls. Copy the declarative tool fields only,
// so a package cannot supply a live event cursor, permission or runtime slot.
function trigger(t,ids,stepId){
  check(validId(t?.id)&&!ids.has(t.id),'触发器编号无效或重复。')
  ids.add(t.id)
  check(typeof t.enabled==='boolean'&&(t.args===undefined||record(t.args))&&!Object.keys(t.drafts??{}).length,
    '请检查触发器的开关和运行参数。')
  const out={kind:t.kind,id:t.id,enabled:false}
  limit(t,out)
  copyFields(t,out,'args')
  switch(t.kind){
    case 'startup':break
    case 'hotkey':{
      const parts=text(t.key)?t.key.split('+'):[]
      const main=parts.pop()
      check(keys.includes(main)&&[...modifiers.filter(m=>parts.includes(m)),main].join('+')===t.key&&
        t.key!=='Ctrl+Alt+End'&&(t.mode===undefined||hotkeyModes.some(([mode])=>mode===t.mode))&&
        (t.thresholdMs===undefined||range(t.thresholdMs,50,10000))&&
        (t.window===undefined||!windowIssue(t.window)),'请检查触发器的快捷键和窗口条件。')
      copyFields(t,out,'key mode thresholdMs window')
      break
    }
    case 'interval':
      copyFields(t,out,'seconds startAt endAt')
      check(!intervalIssue(out),'请检查间隔触发器的时间。')
      break
    case 'daily':case 'schedule':
      copyFields(t,out,'time')
      if(t.kind==='schedule'){
        copyFields(t,out,t.repeat==='once'?'repeat date':'repeat startDate endDate')
        if(t.repeat==='weekly')copyFields(t,out,'weekdays')
        if(t.repeat==='monthly')copyFields(t,out,'day')
      }
      check(typeof out.time==='string'&&!calendarIssue(out),'请检查定时触发器的日期和时间。')
      break
    case 'poll':case 'event':
      check(range(t.intervalMs,500,60000)&&t.node?.kind==='tool'&&record(t.node.args)&&
        (t.kind==='poll'?['rising','falling'].includes(t.edge):!Object.hasOwn(t.node.args,'cursor')),
        '请检查监测动作及其参数。')
      copyFields(t,out,t.kind==='poll'?'intervalMs edge':'intervalMs')
      out.node=portableSteps([t.node],null,stepId)[0]
      check(!out.node.disabled&&!out.node.failure,'请检查触发器中的检测动作。')
      references({kind:'return',value:out.node.args},()=>{throw new Error('监测动作只能使用固定参数。')})
      checkStep(out.node)
      break
    default:throw new Error('宏包中有无法识别的触发器。')
  }
  return out
}

// Roots describe the user's selection. Only selected folders bring in their
// children. Calls may add external macros, never their siblings or ancestors.
function graph(items,roots,importing){
  check(Array.isArray(items)&&Array.isArray(roots)&&roots.length,'请选择要分享的宏或文件夹，宏库不能为空。')
  check(roots.length<=itemLimit&&(!importing||items.length<=itemLimit),'宏包超过 1 万个项目，请拆分后再试。')
  check(new Set(roots).size===roots.length,'宏包的入口编号重复。')
  const byId=new Map(),children=new Map()
  for(const item of items){
    check(validId(item?.id)&&!byId.has(item.id),'宏或文件夹编号无效或重复。')
    check(['folder','macro'].includes(item.kind)&&text(item.name))
    byId.set(item.id,item)
    if(item.parent==null)continue
    if(!children.has(item.parent))children.set(item.parent,[])
    children.get(item.parent).push(item)
  }
  const selected=new Set()
  let depthLimitReached=false
  function include(item,depth){
    check(depth<=folderDepthLimit,'文件夹嵌套过深，请拆分后再试。')
    if(depth===folderDepthLimit)depthLimitReached=true
    check(!selected.has(item.id),'宏包中存在循环或重复的文件夹。')
    selected.add(item.id)
    for(const child of children.get(item.id)??[]){
      check(item.kind==='folder','上级项目必须是文件夹。')
      include(child,depth+1)
    }
  }
  for(const id of roots){
    const item=byId.get(id)
    check(item&&(!importing||item.parent==null),'宏包入口不存在或位置无效。')
    include(item,1)
  }
  const copies=new Map(),calls=new Map(),triggerIds=new Set()
  let stepCount=0
  function stepId(id){
    check(++stepCount<=50000,'宏包超过 5 万步，请拆分后再试。')
    return id
  }
  // Set iteration also visits dependencies appended by portableSteps. Keep
  // traversal of deeply nested step bodies off the macro call stack.
  for(const id of selected){
    check(selected.size<=itemLimit,'宏包超过 1 万个项目，请拆分后再试。')
    const item=byId.get(id)
    const copy={kind:item.kind,id,name:item.name,parent:selected.has(item.parent)?item.parent:null}
    copies.set(id,copy)
    if(item.kind==='folder'){
      check(!importing||(item.steps===undefined&&item.triggers===undefined&&item.action===undefined))
      continue
    }
    checkTree(item)
    limit(item,copy)
    if(item.action!==undefined)copy.action=definition(item.action)
    if(item.triggers!==undefined){
      check(Array.isArray(item.triggers),'触发器列表格式不正确。')
      copy.triggers=item.triggers.map(t=>trigger(t,triggerIds,stepId))
    }
    const refs=new Set()
    calls.set(id,refs)
    copy.steps=portableSteps(item.steps,target=>{
      const child=byId.get(target)
      check(child?.kind==='macro','「'+item.name+'」缺少引用的宏「'+target+'」。')
      check(!importing||selected.has(target)||child.parent==null,'依赖宏的文件夹位置无效。')
      refs.add(target)
      selected.add(target)
      return target
    },stepId)
    walkSteps(copy.steps,n=>{
      checkStep(n)
      if(n.probe)checkStep(n.probe)
    })
  }
  // Memoize subtree height as well as visitation. A shared leaf already
  // visited from a short path can still make a second path exceed the limit.
  const heights=new Map(),visiting=new Set()
  function height(id){
    if(heights.has(id))return heights.get(id)
    check(!visiting.has(id),'宏包中存在循环调用，请检查「'+byId.get(id).name+'」。')
    check(visiting.size<64,'子宏调用层级过深。')
    visiting.add(id)
    let result=1
    for(const child of calls.get(id))result=Math.max(result,1+height(child))
    check(result<=64,'子宏调用层级过深。')
    visiting.delete(id)
    heights.set(id,result)
    return result
  }
  for(const id of calls.keys())height(id)
  check(!importing||items.length===selected.size,'宏包包含无效的文件夹或未被引用的项目。')
  return {
    copies:items.filter(i=>selected.has(i.id)).map(i=>copies.get(i.id)),
    canWrap:!depthLimitReached&&selected.size<itemLimit,
  }
}

export function exportPackage({items,root=null}){
  check(Array.isArray(items))
  const roots=root===null?items.filter(i=>i?.parent==null).map(i=>i?.id):[root]
  const {copies}=graph(items,roots,false)
  check(root!==null||items.length===copies.length,'宏库中存在循环或无效的文件夹。')
  const name=root===null?'宏库':copies.find(item=>item.id===root).name
  return {format,version:1,name,items:copies,roots}
}

// Track the fields resolved by the editor, including inline outputs and flow
// feedback. A literal containing the same path remains unchanged.
function isolate(copies,items,shared,renames){
  const taken=new Set(shared)
  for(const link of variableLinks(items))if(link.scope==='shared')taken.add(link.name)
  const links=variableLinks(copies,(link,obj,key)=>{
    if(link.scope==='shared'&&taken.has(link.name))(link.fields??=[]).push({obj,key})
  }).filter(link=>link.scope==='shared')
  const used=new Set([...taken,...links.map(link=>link.name)])
  return links.map(({name,path,fields,ambiguous})=>{
    if(!fields)return name
    check(!ambiguous,'「'+path+'」可能指向同名动作结果，请在源宏中调整名称再分享。')
    let to=name+'_导入'
    for(let i=2;used.has(to);i++)to=name+'_导入'+i
    used.add(to)
    renames.push({kind:'shared',from:name,to})
    for(const {obj,key} of fields)obj[key]=obj[key]===name?to:'共享.'+to+obj[key].slice(path.length)
    return to
  })
}

function ids(items,used){
  for(const item of items){
    used.add(item.id)
    for(const t of item.triggers??[]){
      used.add(t.id)
      if(t.node)used.add(t.node.id)
    }
    if(item.kind==='macro')walkSteps(item.steps,n=>{
      used.add(n.id)
      if(n.kind==='call')used.add(n.macroId)
      if(n.probe)used.add(n.probe.id)
    })
  }
}

export function importPackage({data,items,uuid,shared=[]}){
  check(data?.format===format&&data.version===1,'无法识别宏包或版本不受支持。')
  check(text(data.name))
  const {copies,canWrap}=graph(data.items,data.roots,true)
  const renames=[],used=new Set()
  ids(items,used)
  ids(copies,used)
  function fresh(){
    const id=uuid()
    check(validId(id)&&!used.has(id),'新编号无效或重复，请重试。')
    used.add(id)
    return id
  }
  const targets=new Map(copies.map(item=>[item.id,item]))
  // Adding the container must still allow a full export of this tree.
  const wrapper=canWrap&&copies.filter(i=>!i.parent).length>1?
    {kind:'folder',id:fresh(),parent:null,name:data.name}:null
  for(const item of copies)item.id=fresh()
  for(const item of copies){
    item.parent=item.parent?targets.get(item.parent).id:wrapper?.id??null
    if(item.kind!=='macro')continue
    for(const t of item.triggers??[]){
      t.id=fresh()
      if(t.node)t.node.id=fresh()
    }
    walkSteps(item.steps,n=>{
      n.id=fresh()
      if(n.probe)n.probe.id=fresh()
      if(n.kind==='call')n.macroId=targets.get(n.macroId).id
    })
  }
  if(wrapper)copies.unshift(wrapper)
  const siblings=new Map([[null,new Map(items.filter(i=>!i.parent).map(i=>[i.name,2]))]])
  for(const item of copies){
    if(!siblings.has(item.parent))siblings.set(item.parent,new Map())
    const names=siblings.get(item.parent),from=item.name
    if(names.has(from)){
      let i=names.get(from)
      do item.name=from+' '+i++
      while(names.has(item.name))
      names.set(from,i)
      renames.push({kind:item.kind,from,to:item.name})
    }
    names.set(item.name,2)
  }
  const root=wrapper&&data.roots.length>1?wrapper:targets.get(data.roots[0])
  const sharedNames=isolate(copies,items,shared,renames)
  return {items:copies,root,renames,sharedNames}
}
