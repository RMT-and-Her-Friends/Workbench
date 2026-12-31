import {h,icon} from '../../sdk/core.js'
import {binding,numberIssue,parseLiteral} from './fields.js'
import {actionFields,actionIssue} from './action.js'

export const variableSpec={
  kind:'variable',name:'variable',title:'变量操作',
  description:'设置、读取、增加、减少、追加文本、删除、比较并设置或等待共享变量',
}
const scopes={local:'局部',macro:'宏',shared:'共享'}
const scopeHints={local:'当前分支或本轮循环内有效，写入不影响外层同名变量',macro:'本次宏运行内有效',shared:'多个宏可共同读写'}
const ops={set:'设置',read:'读取',add:'增加',subtract:'减少',append:'追加文本',delete:'删除',compareSet:'比较并设置',wait:'等待相等'}
const opHints={
  add:'未设置的变量从 0 开始',subtract:'未设置的变量从 0 开始',
  compareSet:'当前值等于期望值时写入新值，操作结果表示是否写入成功',
  delete:'操作结果表示是否删除了变量',
}
const numeric=op=>op==='add'||op==='subtract'
const usesValue=op=>op!=='read'&&op!=='delete'
const validName=name=>typeof name==='string'&&name.trim()===name&&!/[.\p{Cc}]/u.test(name)
export function variablePath(n){
  return Object.hasOwn(scopes,n.scope)&&n.name&&validName(n.name)?scopes[n.scope]+'.'+n.name:''
}
export function valueIssue(value,op){
  if(binding(value))return value.$var.split('.').some(part=>!part.trim())?'请填写变量名或字段路径':''
  if(numeric(op)&&!Number.isFinite(value))return '请输入有效数字'
  if(op==='append'&&typeof value!=='string')return '请输入要追加的文本'
  return ''
}
export function variableIssue(n){
  if(n.drafts?.value||n.drafts?.expected)return numberIssue
  if(!Object.hasOwn(scopes,n.scope))return '请选择变量范围'
  if(!Object.hasOwn(ops,n.op))return '请选择变量操作'
  if(!n.name)return '请填写变量名'
  if(!validName(n.name)||!validName(n.saveAs??''))return '变量名不能包含点号、控制字符或首尾空格'
  if(n.op==='wait'){
    if(n.scope!=='shared')return '仅共享变量支持等待'
    if(n.drafts?.timeoutMs)return parseLiteral(n.drafts.timeoutMs,'number').error
    const timeout=n.timeoutMs??10000
    if(!Number.isSafeInteger(timeout)||timeout<1)return '超时时间必须是正整数（毫秒）'
  }
  if(!usesValue(n.op))return ''
  for(const key of n.op==='compareSet'?['expected','value']:['value']){
    const v=n[key]
    if(v===undefined)return key==='expected'?'请填写期望值':'请填写变量值'
    const issue=valueIssue(v,n.op)
    if(issue)return issue
  }
  return ''
}
export const valueSummary=v=>binding(v)?'$'+v.$var:JSON.stringify(v)
export function variableSummary(n){
  const parts=[variablePath(n),ops[n.op]]
  if(n.op==='compareSet')parts.push(valueSummary(n.expected),'→')
  if(usesValue(n.op))parts.push(valueSummary(n.value))
  if(n.op==='wait')parts.push('·',(n.timeoutMs??10000)+' ms')
  if(n.saveAs)parts.push('→',n.saveAs)
  return parts.join(' ').slice(0,120)
}

let serial=0
function field(key,title,input,hint,kind='variable'){
  input.dataset.role=kind+'-'+key
  input.id='mc-variable-'+(++serial)
  const head=h('label','mf-heading',h('span','mf-label',title))
  head.htmlFor=input.id
  if(hint){
    const help=h('span','mf-hint','?')
    help.title=hint
    head.append(help)
  }
  return h('div','mf-field',head,h('span','mf-control',input))
}
function clearDraft(n,key){
  if(!n.drafts)return
  delete n.drafts[key]
  if(!Object.keys(n.drafts).length)delete n.drafts
}
export function writeLiteral(n,key,text,mode){
  const {value,error}=parseLiteral(text,mode)
  if(error)n.drafts={...n.drafts,[key]:text}
  else{
    clearDraft(n,key)
    n[key]=value
  }
}
function valueField(n,key,title,edit,list,kind=n.kind){
  const input=h('input'),toggle=h('button','mf-bind',icon('code'))
  const returning=n.kind==='return'
  const task=kind==='task'
  const text=task||n.op==='append'
  const hint=task?'绑定异步调用保存的任务 ID，或切换到固定值粘贴 ID。':
    text?'按原文追加':numeric(n.op)?'输入数字或绑定数值变量':'可输入数字、true、false、null、JSON 或普通文本。用双引号保留数字形式的文本。'
  const row=field(task?'id':key,title,input,hint,kind)
  toggle.type='button'
  toggle.dataset.role=key==='expected'?'variable-expected-bind':kind+'-bind'
  toggle.dataset.bind=key
  row.append(toggle)
  let bound=!n.drafts?.[key]&&binding(n[key])
  let fixed=bound?(returning||kind==='call'?null:text?'':0):n[key]
  let reference=bound?n[key].$var:''
  function render(){
    toggle.ariaPressed=String(bound)
    toggle.title=bound?'改用固定值':'绑定变量'
    toggle.ariaLabel=title+' · '+toggle.title
    if(bound){
      input.setAttribute('list',list.id)
      input.placeholder=task?'变量路径，如 任务':'变量路径，如 参数.次数'
      input.value=reference
    }else{
      input.removeAttribute('list')
      input.placeholder=task?'输入任务 ID':returning?'留空返回 null':text?'输入文本':numeric(n.op)?'输入数字':'文本、数字或 JSON'
      input.value=text?fixed??'':n.drafts?.[key]??JSON.stringify(fixed)??''
    }
  }
  input.oninput=()=>{
    if(bound){
      reference=input.value.trim()
      n[key]={$var:reference}
    }else{
      if(text)n[key]=task?input.value.trim():input.value
      else writeLiteral(n,key,returning&&input.value===''?'null':input.value)
      fixed=n[key]
    }
    edit()
  }
  toggle.onclick=()=>{
    bound=!bound
    clearDraft(n,key)
    n[key]=bound?{$var:reference}:fixed
    render()
    edit()
    input.focus()
  }
  render()
  return row
}

export function returnEditor(n,edit){
  const list=h('datalist')
  list.id='mc-vars-'+n.id
  return h('div','mf-grid',list,valueField(n,'value','返回值',edit,list))
}

export function taskIssue(n){
  if(!validName(n.saveAs??''))return '请检查任务结果的变量名'
  if(binding(n.taskId)){
    if(valueIssue(n.taskId))return '请填写任务 ID 的变量路径'
  }else if(typeof n.taskId!=='string'||!n.taskId.trim())return '请填写任务 ID'
  if(n.drafts?.timeoutMs)return parseLiteral(n.drafts.timeoutMs,'number').error
  if(n.op==='wait'&&n.timeoutMs!==undefined&&(!Number.isSafeInteger(n.timeoutMs)||n.timeoutMs<0)){
    return '超时时间必须是非负整数（毫秒）'
  }
  return ''
}

function timeoutField(n,edit){
  const timeout=h('input'),task=n.kind==='task'
  timeout.inputMode='numeric'
  timeout.value=n.drafts?.timeoutMs??n.timeoutMs??(task?0:10000)
  if(task)timeout.placeholder='0 表示不限时'
  timeout.oninput=()=>{
    writeLiteral(n,'timeoutMs',timeout.value.trim()||'0','number')
    edit()
  }
  return field('timeout','超时 (ms)',timeout,task?'0 或留空表示不限时':'共享变量等于等待值后继续，超时报错',n.kind)
}

export function taskEditor(n,spec,edit){
  const list=h('datalist')
  list.id='mc-vars-'+n.id
  const grid=h('div','mf-grid',list,valueField(n,'taskId','任务 ID',edit,list))
  if(n.op==='wait')grid.append(timeoutField(n,edit))
  const hint=n.op==='query'?'可引用 id、status、result、error。status 为 running（运行中）、pausing（暂停中）、paused（已暂停）、success（成功）、error（失败）或 stopped（已停止）。':
    n.op==='wait'?'超时填 0 表示不限时。'+spec.description:spec.description
  return h('div','mc-task',grid,h('small','',hint))
}

// Duplicate or empty keys cannot be represented in a JSON object. Keep the
// in-progress rows across editor redraws and only commit unambiguous names.
function callRows(n){
  if(Array.isArray(n.drafts?.call))return n.drafts.call
  return Object.entries(n.args).map(([name,value])=>({name,value}))
}
function argumentIssue(rows){
  const seen=new Set()
  for(const {name,drafts} of rows){
    if(drafts?.value)return numberIssue
    if(!name)return '请填写参数名'
    if(!validName(name))return '参数名不能包含点号、控制字符或首尾空格'
    if(seen.has(name))return '参数名重复 · '+name
    seen.add(name)
  }
  return ''
}
export function callIssue(n,targets,action){
  if(n.mode!==undefined&&!['sync','async'].includes(n.mode))return '请选择调用方式'
  if(n.detached!==undefined&&typeof n.detached!=='boolean')return '请检查独立运行选项'
  if(!validName(n.saveAs??''))return '请检查调用结果的变量名'
  if(n.kind!=='inline'){
    if(!n.macroId)return targets.size?'请选择要调用的宏':'请先创建另一个宏'
    if(!targets.has(n.macroId))return '目标宏不可用，请重新选择'
  }
  if(Object.keys(n.drafts?.action??{}).length)return '请修正动作参数格式'
  const rows=callRows(n)
  const error=argumentIssue(rows)
  if(error)return error
  for(const {name,value} of rows){
    const issue=valueIssue(value)
    if(issue)return name+' · '+issue
  }
  return actionIssue(action,n.args,true,n.linkedPresetId)
}

export function callEditor(n,targets,edit,changeMode,definitions,pickers){
  const target=h('select'),list=h('datalist'),args=h('div','mc-call-args')
  const inline=n.kind==='inline'
  const action=inline?n.action:definitions.get(n.macroId)?.action
  const add=h('button','',icon('plus'),'添加参数'),error=h('div','mf-error')
  list.id='mc-vars-'+n.id
  if(!inline&&!targets.has(n.macroId)){
    const hint=n.macroId?'目标宏不可用':targets.size?'请选择要调用的宏':'请先创建另一个宏'
    target.add(new Option(hint,''))
    target.options[0].disabled=true
  }
  if(!inline)for(const [id,path] of targets)target.add(new Option(path,id))
  target.value=targets.has(n.macroId)?n.macroId:''
  target.disabled=!targets.size
  target.title=targets.get(n.macroId)||n.macroId
  target.oninput=target.onchange=()=>{
    if(!target.value||target.value===n.macroId)return
    delete n.linkedPresetId
    n.macroId=target.value
    target.title=targets.get(n.macroId)
    if(action||definitions.has(n.macroId)){
      if(!definitions.has(n.macroId))clearDraft(n,'action')
      changeMode()
    }else edit()
  }
  const mode=h('select')
  mode.add(new Option(inline?'同步 · 等待组内步骤结束':'同步 · 等待子宏结束','sync'))
  mode.add(new Option('异步 · 启动后继续','async'))
  mode.value=n.mode??'sync'
  mode.oninput=mode.onchange=()=>{
    if(mode.value===n.mode)return
    n.mode=mode.value
    if(n.mode==='async')n.detached=false
    else delete n.detached
    changeMode()
  }
  let independent
  if(n.mode==='async'){
    const detached=h('input')
    detached.type='checkbox'
    detached.dataset.role='call-detached'
    detached.checked=!!n.detached
    detached.onchange=()=>{n.detached=detached.checked;edit()}
    independent=h('div','mc-independent',h('label','',detached,'独立运行'),
      h('small','',inline?'当前宏正常结束后，本组仍可继续运行。勾选后，当前宏停止或失败时本组也会继续运行。':'父宏正常结束后，子宏可继续运行。父宏停止或失败时，只有勾选此项的子宏会继续。'))
  }
  const destination=inline?null:field('target','目标宏',target,null,'call')
  const modeField=field('mode','调用方式',mode,null,'call')
  if(action&&!n.drafts?.call){
    const options=h('details','mc-flow-options ma-call-options',
      h('summary','',icon('down'),inline?'步骤组设置':n.mode==='async'?'异步调用设置':'调用设置'),destination,modeField,independent)
    options.open=n.mode==='async'||!action.enabled
    if(inline){
      const output=h('input')
      output.value=action.output??''
      output.placeholder='可选，如 宏.金额'
      output.oninput=()=>{action.output=output.value.trim();edit()}
      options.append(field('output','组内返回值',output,'执行到组末尾时读取的变量路径。「结束宏」步骤指定的返回值优先。','inline'))
    }
    const fields=actionFields({action,node:n,edit,pickers,list,linkable:true})
    return h('div','mc-call',list,action.description?h('small','',action.description):null,fields,options)
  }
  const rows=callRows(n)
  function update(){
    error.textContent=argumentIssue(rows)
    if(error.textContent)n.drafts={...n.drafts,call:rows}
    else{
      clearDraft(n,'call')
      n.args=Object.fromEntries(rows.map(row=>[row.name,row.value]))
    }
    edit()
  }
  function append(row){
    const name=h('input'),remove=h('button','',icon('trash'))
    name.value=row.name
    name.placeholder='如 次数'
    name.oninput=()=>{row.name=name.value.trim();update()}
    remove.type='button'
    remove.dataset.role='call-remove'
    remove.ariaLabel=remove.title='删除参数'
    const line=h('div','mc-call-row',field('name','参数名',name,null,'call'),
      valueField(row,'value','值',update,list,'call'),remove)
    remove.onclick=()=>{
      rows.splice(rows.indexOf(row),1)
      line.remove()
      update()
    }
    args.append(line)
    return name
  }
  rows.forEach(append)
  error.textContent=argumentIssue(rows)
  add.type='button'
  add.dataset.role='call-add'
  add.onclick=()=>{
    let i=1
    while(rows.some(row=>row.name==='参数'+i))i++
    const row={name:'参数'+i,value:null}
    rows.push(row)
    append(row).select()
    update()
  }
  const hint=h('small','','传入「次数」时，在子宏中绑定「参数.次数」即可读取。')
  return h('div','mc-call',destination,modeField,
    independent,list,args,error,add,hint)
}

export function variableEditor(n,edit,refresh){
  const grid=h('div','mf-grid'),name=h('input'),scope=h('select'),op=h('select'),list=h('datalist')
  list.id='mc-vars-'+n.id
  for(const [key,label] of Object.entries(scopes))scope.add(new Option(label,key))
  for(const [key,label] of Object.entries(ops))op.add(new Option(label,key))
  scope.value=n.scope
  op.value=n.op
  name.value=n.name??''
  name.placeholder='如 计数'
  name.oninput=()=>{n.name=name.value.trim();edit();refresh()}
  function render(){
    const wait=op.querySelector('[value=wait]')
    wait.disabled=n.scope!=='shared'
    wait.textContent=wait.disabled?'等待相等（仅共享）':ops.wait
    grid.replaceChildren(list,field('scope','作用范围',scope,scopeHints[n.scope]),
      field('name','变量名',name),field('op','操作',op,opHints[n.op]))
    if(n.op==='compareSet')grid.append(valueField(n,'expected','期望值',edit,list))
    if(usesValue(n.op)){
      const label={compareSet:'新值',wait:'等待值',append:'追加文本',add:'增加量',subtract:'减少量'}[n.op]||'值'
      grid.append(valueField(n,'value',label,edit,list))
    }
    if(n.op==='wait')grid.append(timeoutField(n,edit))
  }
  scope.oninput=scope.onchange=op.oninput=op.onchange=()=>{
    if(scope.value===n.scope&&op.value===n.op)return
    n.scope=scope.value
    if(n.op!==op.value){
      n.op=op.value
      clearDraft(n,'expected')
      clearDraft(n,'timeoutMs')
      if(!usesValue(n.op)||n.op==='append')clearDraft(n,'value')
      if(!usesValue(n.op))delete n.value
      else if(!binding(n.value)){
        if(n.op==='append'&&typeof n.value!=='string')n.value=''
        else if(numeric(n.op)&&(!Number.isFinite(n.value)||n.value===0))n.value=1
        else if(n.value===undefined)n.value=0
      }
      if(n.op==='compareSet')n.expected=0
      else delete n.expected
      if(n.op==='wait')n.timeoutMs=10000
      else delete n.timeoutMs
    }
    render()
    edit()
    refresh()
  }
  render()
  return grid
}
