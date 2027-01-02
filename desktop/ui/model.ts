export type Guard={kind:string;not?:boolean;children?:Guard[];value?:string;region?:string;tolerance?:number;similarity?:number}
export function guardSummary(n:Guard):string{
  const labels:Record<string,string>={front:'目标窗口在前台',key:'按住',findImage:'匹配图片',findColor:'匹配颜色',window:'窗口标题包含',expression:''}
  const body=n.children?'('+n.children.map(guardSummary).join(n.kind==='all'?' 且 ':' 或 ')+')':
    [labels[n.kind]??n.kind,n.kind==='findImage'&&!n.value?.startsWith('$')?'':n.value].filter(Boolean).join(' ')
  return (n.not?'非 ':'')+body
}
export type Alternate={guard?:Guard;id:string;kind:'elif'|'else';value:string;invert?:boolean;children:Step[]}
export type LoopMode='times'|'forever'|'while'|'until'
export type Variable={id?:string;name:string;value:string;type?:string;parameter?:boolean;output?:boolean;persistent?:boolean}
export type Context={doc:Library;edit:(action:(draft:Library)=>void)=>void}
export type Step = {
  instruction?:string;instructionName?:string;outputType?:string
  guard?:Guard;loopGuards?:Partial<Record<LoopMode,Guard>>
  target?:Target|null;fixed?:string;timeout?:string;ignoreTimeout?:boolean;operation?:string;pattern?:string;replacement?:string
  space?:string;offset?:string;source?:string;region?:string;similarity?:number;tolerance?:number
  keyMode?:"tap"|"down"|"up";foreground?:boolean;button?:string;duration?:string;end?:string;horizontal?:boolean;delta?:string
  callee?:string; bindings?:Record<string,string>; outputs?:Record<string,string>
  id:string; kind:'press'|'pad'|'wait'|'loop'|'group'|'set'|'if'|'break'|'continue'|'call'|'trigger'|'stop'|'return'|'click'|'move'|'drag'|'scroll'|'text'|'chord'|'capture'|'findImage'|'findColor'|'ocr'|'extension'|'time'|'keyState'|'windowInfo'|'windowExists'|'focusWindow'|'moveWindow'|'resizeWindow'|'readClipboard'|'writeClipboard'|'transform'|'textLength'|'openFile'|'launchApp'|'notify'|'waitCondition'|'waitWindow'|'waitScreen'|'waitClipboard'|'waitKey'
  value:string; children?:Step[]; breakpoint?:boolean; disabled?:boolean; note?:string
  variable?:string;mode?:LoopMode;loopValues?:Partial<Record<LoopMode,string>>;invert?:boolean;alternates?:Alternate[]
}
function bodies(step:Step):Step[][]{
  return [...(step.children?[step.children]:[]),...(step.alternates??[]).map(b=>b.children)]
}
export type Target = { process:string; class:string; title:string }
export type Settings={spread?:string;retryDelay?:string;retries?:string;target?:Target|null;delay?:string;times?:string;interval?:string;limit?:string;jitter?:string;restart?:boolean;focus?:string;onStart?:string;onEnd?:string;onStop?:string}
export type StrategyAction={kind:string;target?:string;release?:boolean;count?:number}
export type Rule={actions?:StrategyAction[];guard?:Guard;event?:string;value?:string;longMs?:number;repeatMs?:number;doubleMs?:number;distance?:number;id:string;front?:boolean;sequence?:string;kind:'gesture'|'string'|'device'|'startup'|'period'|'once'|'edge'|'event';enabled:boolean;action:string;button?:string;gesture?:string;interval?:number;at?:number}
export type Item = Settings & {quickGuards?:Record<string,Guard|undefined>; wheel?:string[];panel?:string[];mapping?:{from:string;to:string;enabled:boolean};origin?:string;requiresTarget?:boolean;enabled?:boolean;rules?:Rule[]; id:string; parent:string|null; kind:'macro'|'folder'; name:string; steps:Step[];  hotkey?:string; pins?:string[]; variables?:Variable[] }
export function locate(steps:Step[],id?:string):{list:Step[],index:number,step:Step}|undefined{
  for(const [index,step] of steps.entries()){
    if(step.id===id)return {list:steps,index,step}
    for(const body of bodies(step)){
      const found=locate(body,id)
      if(found)return found
    }
  }
}
export type Library = {
  recording?:{surface?:boolean;track?:boolean;spacing?:number}
  trash?:{id:string;items:Item[];roots:string[]}[]
  defaults?:Settings
  globals?:Variable[]
  version:1
  items:Item[]
  workspace:{
    tabs:string[]; active:string|null; selected?:string; folded?:string[]; left?:boolean; right?:boolean; selections?:Record<string,string>
    light?:boolean; leftWidth?:number;rightWidth?:number;showMacros?:boolean; recentlyOpened?:string[]
  }
}
export function open(doc:Library, id:string) {
  const ws=doc.workspace
  if (!ws.tabs.includes(id)) ws.tabs.push(id)
  if(ws.active&&ws.selected)(ws.selections??={})[ws.active]=ws.selected
  ws.active=id
  ws.recentlyOpened=[id,...(ws.recentlyOpened??[]).filter(k=>k!==id)].slice(0,12)
  ws.selected=ws.selections?.[id]
}
export function example(parent:string|null):Item{
  return {
    name:'补给测试',id:crypto.randomUUID(),kind:'macro',parent,delay:'200',
    variables:[{name:'基础延时',value:'250'}],
    steps:[{kind:'loop',value:'3',id:crypto.randomUUID(),children:[
      {kind:'press',value:'F',id:crypto.randomUUID()},
      {kind:'wait',value:'=$基础延时 * 2',id:crypto.randomUUID(),breakpoint:true}
    ]}]
  }
}
export function close(doc:Library, id:string) {
  const ws=doc.workspace
  const i=ws.tabs.indexOf(id)
  if(i<0) return
  ws.tabs.splice(i,1)
  if(ws.active===id) {
    ws.active=ws.tabs[Math.min(i,ws.tabs.length-1)]??null
    ws.selected=ws.active?ws.selections?.[ws.active]:undefined
  }
}
export function invalid(step:Step) {
  if(["time","keyState","windowInfo","windowExists","focusWindow","moveWindow","resizeWindow","readClipboard","writeClipboard","transform","textLength","openFile","launchApp","notify","waitCondition","waitWindow","waitScreen","waitClipboard","waitKey"].includes(step.kind))return false
  if(['capture','ocr','extension','findImage','findColor'].includes(step.kind))return !step.variable
  if(['click','move','scroll','drag','text','chord'].includes(step.kind))return !step.value
  if(['call','trigger','stop'].includes(step.kind))return !step.callee
  if(step.kind==='pad')return !step.value
  if(step.kind==='return')return false
  if(step.kind==='break'||step.kind==='continue'||(step.kind==='loop'&&step.mode==='forever'))return false
  if(step.guard&&(step.kind==='if'||step.kind==='loop'&&['while','until'].includes(step.mode??'')))return false
  if(step.kind==='set'||step.kind==='if'||(step.kind==='loop'&&step.mode&&step.mode!=='times'))return !step.value.trim()
  if(step.kind==='group')return !step.value.trim()
  if(step.kind!=='press') return !/^([=$].+|\d+)$/.test(step.value)||Number(step.value)>86400000
  return !/^(?:[A-Za-z0-9]|F(?:[1-9]|1\d|2[0-4])|Space|Enter|Escape|Tab)$/i.test(step.value)
}

export type Place={id?:string;position:'before'|'after'|'inside';branch?:string}
export function flatten(steps:Step[]):Step[]{
  return steps.flatMap(s=>[s,...bodies(s).flatMap(flatten)])
}
export function selectedRoots(steps:Step[],ids:Set<string>):Step[]{
  return steps.flatMap(s=>ids.has(s.id)?[s]:bodies(s).flatMap(body=>selectedRoots(body,ids)))
}
export function duplicate(steps:Step[]):Step[]{
  const copy=structuredClone(steps)
  for(const node of flatten(copy)){
    node.id=crypto.randomUUID()
    for(const b of node.alternates??[])b.id=crypto.randomUUID()
  }
  return copy
}
export function removeSteps(tree:Step[],ids:Set<string>){
  for(let i=tree.length-1;i>=0;i--){
    const s=tree[i]
    if(ids.has(s.id))tree.splice(i,1)
    else for(const body of bodies(s))removeSteps(body,ids)
  }
}
export function put(tree:Step[],place:Place,items:Step[]){
  const found=locate(tree,place.id)
  if(!found){
    if(place.id)throw new Error('插入位置已变化')
    tree.push(...items)
  }else if(place.position==='inside'){
    const target=place.branch?found.step.alternates?.find(b=>b.id===place.branch)?.children:found.step.children
    if(!target)throw new Error('此指令没有子步骤')
    target.push(...items)
  }else found.list.splice(found.index+Number(place.position==='after'),0,...items)
}
export function moveSteps(steps:Step[],ids:Set<string>,place:Place):Step[]|undefined{
  const tree=structuredClone(steps)
  const items=selectedRoots(tree,ids)
  if(!items.length||locate(items,place.id))return
  removeSteps(tree,ids)
  put(tree,place,items)
  return tree
}
export function groupSteps(steps:Step[],ids:Set<string>){
  const tree=structuredClone(steps)
  const group=selectedRoots(tree,ids)
  if(!group.length)return
  const found=locate(tree,group[0].id)!
  if(group.some((s,i)=>found.list[found.index+i]!==s))return
  const id=crypto.randomUUID()
  found.list.splice(found.index,group.length,{id,kind:'group',value:'分组',children:group})
  return {tree,id}
}
const expressionSettings=['delay','times','interval','limit','jitter','retries','retryDelay','spread'] as const
const variableFields=[...expressionSettings,'steps','variables','pins','rules','quickGuards'] as const

export function variableSnapshot(doc:Library,next:Library,owner:string|null){
  const items=new Map<string,Partial<Item>>()
  for(const [index,item] of doc.items.entries()){
    if(owner&&item.id!==owner)continue
    const after=next.items[index]
    const changed=variableFields.filter(key=>JSON.stringify(item[key])!==JSON.stringify(after[key]))
    if(changed.length)items.set(item.id,Object.fromEntries(changed.map(key=>[key,item[key]])))
  }
  const defaults=expressionSettings.filter(key=>doc.defaults?.[key]!==next.defaults?.[key])
  return {owner,globals:doc.globals,items,defaults:Object.fromEntries(defaults.map(key=>[key,doc.defaults?.[key]]))}
}

export function restoreVariables(doc:Library,snapshot:ReturnType<typeof variableSnapshot>){
  if(!snapshot.owner)doc.globals=snapshot.globals
  if(Object.keys(snapshot.defaults).length)Object.assign(doc.defaults??={},snapshot.defaults)
  for(const item of doc.items){
    const fields=snapshot.items.get(item.id)
    if(fields)Object.assign(item,fields)
  }
}

export function renameReferences(doc:Library,owner:string|null,v:Variable,next?:string,definitions:Pick<Library,'items'|'globals'>=doc){
  const prefix=owner?'':'全局.'
  const old=prefix+v.name
  const replacement=prefix+(next??v.name)
  const refs=new Set<string>()
  function replaceToken(value:string,label:string){
    return value.replace(/\$(?:全局\.)?[\p{L}\p{N}_]+/gu,token=>{
      if(token!=='$'+old)return token
      refs.add(label)
      return '$'+replacement
    })
  }
  function settings(item:Settings,label:string){
    for(const key of expressionSettings){
      const value=item[key]
      if(typeof value==='string')item[key]=replaceToken(value,label)
    }
  }
  if(!owner&&doc.defaults)settings(doc.defaults,'默认设置')
  for(const it of doc.items){
    const mark=()=>refs.add(it.name)
    const rewrite=(value:string)=>replaceToken(value,it.name)
    function rewriteValue(value:string,type?:string){
      if(value==='$'+old)return rewrite(value)
      if(type==='text'||(!type&&v.type==='text'))return value
      return value.trimStart().startsWith('=')||value.startsWith('$')?rewrite(value):value
    }
    function updateGuard(n?:Guard){
      if(!n)return
      if(n.value&&['expression','findColor','findImage'].includes(n.kind))n.value=rewrite(n.value)
      if(n.region)n.region=rewrite(n.region)
      n.children?.forEach(updateGuard)
    }
    if(!owner||it.id===owner){
      settings(it,it.name)
      for(const rule of it.rules??[])updateGuard(rule.guard)
      Object.values(it.quickGuards??{}).forEach(updateGuard)
    }
    for(const s of flatten(it.steps??[])){
      const id=v.id??v.name
      if(owner&&s.callee===owner&&(Object.hasOwn(s.bindings??{},id)||Object.hasOwn(s.outputs??{},id)))mark()
      if(owner&&it.id!==owner)continue
      updateGuard(s.guard)
      Object.values(s.loopGuards??{}).forEach(updateGuard)
      for(const branch of s.alternates??[])updateGuard(branch.guard)
      if(s.kind==='set'){
        const target=s.variable?.startsWith('全局.')
          ?definitions.globals?.find(row=>row.name===s.variable?.slice(3))
          :it.variables?.find(row=>row.name===s.variable)
        s.value=rewriteValue(s.value,target?.type)
      }else if(['text','transform','textLength','notify','writeClipboard'].includes(s.kind)){
        s.value=rewriteValue(s.value,'text')
      }else if(['loop','if','wait','click','move','scroll','drag','findColor','findImage','waitCondition','moveWindow','resizeWindow'].includes(s.kind)){
        s.value=rewrite(s.value)
      }
      if(s.variable===old){mark();s.variable=replacement}
      if(s.source)s.source=rewrite(s.source)
      if(s.duration)s.duration=rewrite(s.duration)
      if(s.timeout)s.timeout=rewrite(s.timeout)
      if(s.offset)s.offset=rewrite(s.offset)
      if(s.region)s.region=rewrite(s.region)
      if(s.end)s.end=rewrite(s.end)
      if(s.delta)s.delta=rewrite(s.delta)
      for(const b of s.alternates??[])b.value=rewrite(b.value)
      if(s.bindings){
        const parameters=definitions.items.find(row=>row.id===s.callee)?.variables
        for(const key of Object.keys(s.bindings)){
          const parameter=parameters?.find(row=>(row.id??row.name)===key)
          s.bindings[key]=rewriteValue(s.bindings[key],parameter?.type)
        }
      }
      const values=s.loopValues
      if(values)for(const key of Object.keys(values) as LoopMode[])values[key]=rewrite(values[key]!)
      if(s.outputs)for(const key of Object.keys(s.outputs)){
        if(s.outputs[key]===old){mark();s.outputs[key]=replacement}
      }
    }
    if((!owner||it.id===owner)&&it.pins)it.pins=it.pins.map(x=>x===old?replacement:x)
  }
  return [...refs]
}
export function preparePaste(steps:Step[],source:Variable[],destination:Variable[],definitions?:Library){
  const nodes=duplicate(steps)
  const owner:Item={id:'paste',parent:null,name:'粘贴',kind:'macro',steps:nodes,variables:source}
  const doc:Library={version:1,items:[owner],workspace:{active:null,tabs:[]}}
  const names=new Set([...source,...destination].map(v=>v.name))
  const added:Variable[]=[]
  const reused:string[]=[]
  for(const v of source){
    if(!renameReferences(doc,owner.id,v,undefined,definitions).length)continue
    const local=destination.find(existing=>existing.name===v.name)
    if(local&&(local.type??'number')===(v.type??'number')){
      reused.push(v.name)
      continue
    }
    let name=v.name
    if(local){
      let suffix=2
      while(names.has(name))name=v.name+'_'+suffix++
      renameReferences(doc,owner.id,v,name,definitions)
      names.add(name)
    }
    added.push({id:crypto.randomUUID(),name,type:v.type,value:v.value})
  }
  return {nodes,added,reused}
}

export function inherited(doc:Library,item:Item,key:keyof Settings){
  const seen=new Set<string>()
  let current:Item|undefined=item
  while(current&&!seen.has(current.id)){
    if(current[key]!==undefined)return {value:current[key],source:current.id===item.id?'本级':current.name}
    seen.add(current.id)
    const parent:string|null=current.parent
    current=doc.items.find(it=>it.kind==='folder'&&it.id===parent)
  }
  return {value:doc.defaults?.[key],source:'默认设置'}
}
export function inputType(step:Step,vars:Variable[]){
  if(step.kind==='set'){
    const v=vars.find(v=>v.name===step.variable)
    return v?v.type??'number':undefined
  }
  if(['loop','wait','if','waitCondition'].includes(step.kind))return 'number'
  if(['move','drag','scroll','click','moveWindow','resizeWindow'].includes(step.kind))return 'point'
  if(['text','transform','textLength','notify','writeClipboard'].includes(step.kind))return 'text'
}
export function setParameter(step:Step,next:string){
  if(next.startsWith('$')&&!step.value.startsWith('$')&&!step.value.startsWith('='))step.fixed=step.value
  step.value=next===''&&step.value.startsWith('$')?(step.fixed??''):next
}
export function complete(text:string,type:string|undefined,vars:Variable[]){
  if(!type||!text.startsWith('$')&&!text.startsWith('='))return []
  const token=text.match(/(?:\$[\p{L}\p{N}_.]*|[a-z]+)$/u)?.[0]??''
  const choices=vars.filter(v=>(v.type??'number')===type).map(v=>'$'+v.name)
  if(!text.startsWith('='))return choices.filter(c=>c.startsWith(text)&&c!==text)
  if(type!=='number')return []
  if(!token&&/[\d)]\s*$/.test(text))return ['+','-','*','/','%'].map(c=>text.trimEnd()+' '+c+' ')
  const prefix=text.slice(0,text.length-token.length)
  if(!token&&!/[=+*/%(,\-]\s*$/.test(prefix))return []
  return [...choices,'min(','max(','abs('].filter(c=>c.startsWith(token)&&c!==token).map(c=>prefix+c)
}
