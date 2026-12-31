import {previewDefaults,stepDefaults} from './action-defaults.js'
import {h,icon} from '../../sdk/core.js'
import {captureForm,offlineForm,bindingIssue,offerDefinition,savedDefinition,toolIdentity as identity} from './tool-definition.js'
import {windowLabel} from './window.js'
import {tool,notify,confirmAction} from '../../sdk/workspace.js'
import {copySteps} from './expand.js'
import {batchEditor} from './batch.js'
import {groupViews} from './groups.js'
import {hasExecutable,stepTools,walkSteps} from './action-links.js'
import {conditionEditor,predicateIssue,predicateSummary} from './predicate.js'
import {defaults,fields,suggestions,validateArgs,numberIssue} from './fields.js'
import {macroSidebar} from './sidebar.js'
import {customActions} from './palette.js'
import {definitionIssue} from './action.js'
import {targetSpec,newTarget,targetIssue,targetSummary,targetEditor} from './target.js'
import {caughtError,failureEditor,failureIssue,failureSummary} from './failure.js'
import {
  variableSpec,variableEditor,variableIssue,variablePath,variableSummary,returnEditor,
  valueIssue,valueSummary,callEditor,callIssue,taskEditor,taskIssue,
} from './variables.js'

export const button=(role,label,action,glyph)=>{
  const b=h('button','',glyph?icon(glyph):null,label)
  b.type='button'
  if(role)b.dataset.role=role
  b.onclick=action
  return b
}
export function dialog(title,...contents){
  const d=document.querySelector('#macro-pop')
  const heading=h('h2','',title)
  heading.id='mc-heading'
  d.replaceChildren(h('div','dialog-title',heading,tool('close','关闭',()=>d.close())),...contents)
  d.showModal()
  return d
}
function editNote(node,save){
  const line=node.kind==='comment',text=h('textarea')
  text.dataset.role='note-text'
  text.ariaLabel=line?'注释内容':'备注内容'
  text.placeholder=line?'输入流程说明':'输入备注，留空可移除'
  text.value=node.note??''
  text.rows=4
  const ok=button('note-save','保存',()=>{
    const value=text.value.trim()
    if(line&&!value)return
    d.close()
    if(value===(node.note??''))return
    if(value)node.note=value
    else delete node.note
    save()
  })
  ok.className='primary'
  text.oninput=()=>{ok.disabled=line&&!text.value.trim()}
  text.oninput()
  text.onkeydown=e=>{
    if(!e.isComposing&&e.key==='Enter'&&(e.ctrlKey||e.metaKey)){
      e.preventDefault()
      e.stopPropagation()
      ok.click()
    }
  }
  const cancel=button('note-cancel','取消',()=>d.close())
  const d=dialog(line?'注释行':'步骤备注',h('div','ma-preview',text,h('div','ma-buttons',cancel,ok)))
  text.focus()
}
const lookup=new Map(),categories=new Map()
const definitions=new Map()
export const isLoop=step=>step.kind==='while'||get(step)?.flow?.loop===true
export const stepSchema=step=>get(step)?.parameters
export const replacementIssue=(step,targets)=>check(step,get(step),true,targets)
const controlSpecs=[
  {kind:'while',title:'变量条件循环',glyph:'refresh',description:'每轮先判断变量，条件成立就执行循环体。达到次数上限后仍成立则报错。'},
  {kind:'try',title:'异常处理',glyph:'branch',description:'「尝试」出错后转到「捕获异常」，捕获分支留空则继续向外抛出。可在「最终执行」中安排收尾动作。'},
  {kind:'call',title:'调用宏',glyph:'macro',description:'同步等待子宏返回，或异步启动子宏并保存任务 ID。'},
  {kind:'task',op:'wait',name:'task-wait',title:'等待任务',glyph:'clock',description:'等待异步子宏返回。超时、任务失败或任务被停止时会报错。'},
  {kind:'task',op:'query',name:'task-query',title:'查询任务',glyph:'search',description:'读取任务 ID、状态、返回值和错误信息，无需等待任务结束。',
    outputSchema:{properties:{id:{},status:{},result:{},error:{}}}},
  {kind:'task',op:'pause',name:'task-pause',title:'暂停任务',glyph:'pause',description:'请求在安全位置暂停指定异步子宏。正在执行的工具会先完成当前调用。首次请求返回 true。'},
  {kind:'task',op:'resume',name:'task-resume',title:'继续任务',glyph:'play',description:'继续已暂停的异步子宏，或撤回尚未生效的暂停请求。状态改变时返回 true。'},
  {kind:'task',op:'stop',name:'task-stop',title:'停止任务',glyph:'stop',description:'请求停止正在运行的异步子宏，返回是否发出了停止请求。'},
  {kind:'break',title:'跳出循环',glyph:'branch',loopOnly:true,description:'退出最内层循环，执行循环后的动作。'},
  {kind:'continue',title:'继续循环',glyph:'refresh',loopOnly:true,description:'跳过本轮剩余动作，进入最内层循环的下一轮。'},
  {kind:'return',title:'结束宏',glyph:'check',description:'结束当前宏，可向调用方返回固定值或变量。'},
  {kind:'group',title:'步骤分组',glyph:'folder',description:'添加可折叠的空分组。也可选中已有步骤后按 Ctrl+G。'},
  {kind:'comment',title:'注释行',glyph:'note',description:'为流程添加一行说明，运行时跳过。'},
]
export const macroTools=()=>[...categories.values()].flat().filter(s=>s.macro&&!s.flow)
export const bindingTools=()=>[...lookup.values()]
export const contributions=()=>bindingTools().filter(s=>s.macro||s.flow)
export const recordingTools=()=>contributions().filter(s=>!s.blocked&&s.macro?.trigger?.mode!=='event')
export function recordingNames(steps){
  const names=[]
  function visit(nodes){
    for(const n of nodes){
      if(n.kind==='variable')names.push(n.name)
      if(n.saveAs)names.push(n.saveAs)
      if(n.itemAs)names.push(n.itemAs)
      for(const b of branches(n))visit(b.steps)
    }
  }
  visit(steps)
  return names
}
export const canProbe=s=>s?.readOnly&&s.macro?.trigger?.mode==='poll'&&s.macro.condition&&!s.flow
export function toolNode(s,id){
  const node={id,kind:'tool',title:s.title||s.rawName,plugin:s.plugin,server:s.server,
    rawName:s.rawName,definition:savedDefinition(s),args:defaults(s)}
  captureForm(node,s)
  return node
}
function availableName(vars,base,prefix=''){
  let name=base,i=1
  while(vars.some(v=>v.name===prefix+name))name=base+(++i)
  return name
}
const groupNames={basic:'基础工具',input:'键鼠输入',vision:'图像识别',desktop:'窗口与取色',uia:'控件树',ocr:'文字识别',files:'文件',terminal:'终端'}
const symbols=new Set(['macro','folder','tools','code','scan','image-search','keyboard','screen','clock','layers','idea','pen','branch','search','clip'])
function symbol(s){
  if(s?.customId)return 'macro'
  if(s===targetSpec)return s.glyph
  if(s?.flow)return symbols.has(s.flow.icon)?s.flow.icon:'branch'
  if(controlSpecs.includes(s))return s.glyph
  if(s?.kind==='if')return 'branch'
  if(s?.kind==='variable')return 'code'
  if(symbols.has(s?.macro?.icon))return s.macro.icon
  return s?.rawName==='wait'?'clock':({input:'keyboard',desktop:'screen',uia:'screen',basic:'tools',vision:'image-search',ocr:'scan',files:'folder',terminal:'code'})[s?.group]||'layers'
}
export function setCatalog({tools,flows=[],plugins,targets}){
  lookup.clear()
  categories.clear()
  categories.set('流程控制',[{kind:'if',title:'条件判断',description:'根据变量值执行不同分支'},variableSpec,...flows,...controlSpecs])
  for(const spec of flows)lookup.set(identity(spec),spec)
  for(const label of Object.values(groupNames))categories.set(label,[])
  if(targets)categories.get(groupNames.input).push(targetSpec)
  const names=new Map(plugins.map(p=>[p.name,p.displayName]))
  for(const spec of tools){
    if(!spec.plugin || !spec.rawName || spec.group==='skill' || spec.group==='conversation') continue
    // Keep old steps editable. Only explicit contributions go into the picker.
    lookup.set(identity(spec),spec)
    // Event sources need a host-owned cursor and cannot be inserted as steps.
    if(!spec.macro||spec.macro.trigger?.mode==='event')continue
    const category=spec.macro.category
    const label=typeof category==='string'&&category.trim()?category:
      groupNames[spec.group]||names.get(spec.plugin)||spec.plugin
    if(!categories.has(label))categories.set(label,[])
    categories.get(label).push(spec)
  }
}
const inlineSpec={kind:'inline',glyph:'layers'}
function get(step){
  if(step.kind==='inline')return inlineSpec
  if(step.kind==='target')return targetSpec
  if(step.kind==='variable')return variableSpec
  if(step.kind==='task')return controlSpecs.find(s=>s.kind==='task'&&s.op===step.op)
  if(step.kind!=='tool'&&step.kind!=='flow')return controlSpecs.find(s=>s.kind===step.kind)
  const spec=lookup.get(identity(step))
  if(!!spec?.flow===(step.kind==='flow'))return spec
}
// Always traverse the saved tree, even when the plugin is offline or changed.
export function branches(n){
  if(n.kind==='while')return [{key:'body',label:'循环体',steps:n.body,suffix:'.A'}]
  if(n.kind==='group')return [{key:'body',label:n.title,steps:n.body,suffix:'.A'}]
  if(n.kind==='inline')return [{key:'body',label:n.mode==='async'?'异步步骤':'展开的步骤',steps:n.body,suffix:'.A'}]
  if(n.kind==='try')return [
    {key:'body',label:'尝试',steps:n.body,suffix:'.A'},
    {key:'catch',label:'捕获异常',steps:n.catch,suffix:'.B'},
    {key:'finally',label:'最终执行',steps:n.finally,suffix:'.C'},
  ]
  if(n.kind==='if')return [
    {key:'then',label:'满足条件',steps:n.then,suffix:'.A'},
    {key:'else',label:'否则',steps:n.else,suffix:'.B'}
  ]
  if(n.kind!=='flow')return []
  const labels=get(n)?.flow.branches
  return Object.entries(n.branches).map(([key,steps],i)=>({
    key,steps,label:labels&&Object.hasOwn(labels,key)?labels[key]:key,
    suffix:'.'+(i<26?String.fromCharCode(65+i):(i+1)+'.')
  }))
}
const condition=spec=>{
  const c=spec?.macro?.condition
  return typeof c?.field==='string' && c.field && ['string','boolean','number'].includes(typeof c.equals)?c:null
}
function check(step,spec,inLoop=false,targets){
  if(step.kind!=='tool'&&step.failure!=null)return '只有普通工具动作可以设置失败处理'
  if(step.kind==='target'){
    let issue=targetIssue(step,macroTools())
    if(!issue)stepTools(step,(tool,role)=>{
      if(issue||role!=='implicit')return
      const dep=lookup.get(identity(tool))
      if(!dep||dep.blocked)issue='定位需要「'+(dep?.title||tool.rawName)+'」，请检查插件和工具授权'
    })
    return issue
  }
  if(['try','group','comment'].includes(step.kind))return ''
  if(step.kind==='inline'){
    if(!hasExecutable(step.body))return '请添加并启用组内步骤'
    return callIssue(step,targets,step.action)
  }
  if(step.kind==='if'||step.kind==='while')return predicateIssue(step)
  if(step.kind==='variable')return variableIssue(step)
  if(step.kind==='return')return step.drafts?.value?numberIssue:valueIssue(step.value)
  if(step.kind==='task')return spec?taskIssue(step):'无法识别任务操作'
  if(spec?.loopOnly)return inLoop?'':'「'+spec.title+'」只能放在循环内'
  if(!spec)return '工具不可用，请检查插件是否已启用'
  if(spec.blocked)return '此工具已被禁止，请检查插件授权'
  if((step.kind==='tool'||step.kind==='flow')&&bindingIssue(step,spec))return '工具定义已变更，请核对参数'
  if([step.saveAs,step.itemAs].some(name=>name&&/[.\u0000-\u001f]/.test(name)))return '变量名不能包含点号或控制字符'
  if(step.kind==='call')return callIssue(step,targets,definitions.get(step.macroId)?.action)
  if(step.kind==='tool'){
    const issue=failureIssue(step.failure,condition(spec))
    if(issue)return issue
  }
  if(step.kind==='flow'){
    if(spec.flow.probe===true){
      const probe=step.probe
      if(!probe)return '请选择检测动作'
      if(probe.failure!=null)return '检测动作不支持失败处理，请重新选择'
      const detector=get(probe)
      if(!canProbe(detector))return '检测动作不可用，请检查插件或重新选择'
      if(bindingIssue(probe,detector,'probe'))return '检测动作定义已变更，请核对参数'
      const issue=check(probe,detector)
      if(issue)return '检测动作 · '+issue
    }else if(step.probe)return '流程已不再使用检测动作，请核对参数'
    if(spec.flow.each&&Object.values(step.feedback||{}).some(Boolean))return '逐项遍历不支持回传，请先清空分支回传'
    if(Object.values(step.feedback||{}).some(path=>typeof path!=='string'||(path&&path.split('.').some(s=>!s.trim()))))return '请检查分支回传的变量路径'
    if(Object.keys(step.branches).some(key=>!Object.hasOwn(spec.flow.branches,key))||
      Object.keys(spec.flow.branches).some(key=>!Object.hasOwn(step.branches,key)))return '流程分支已变更，请核对参数'
  }
  return validateArgs(step,spec)
}
export function validate(nodes,targets,inLoop=false){
  for(const n of nodes){
    if(n.disabled)continue
    const spec=get(n)
    const msg=check(n,spec,inLoop,targets)
    if(msg)return {node:n,msg}
    for(const {steps} of branches(n)){
      const bad=validate(steps,targets,n.kind!=='inline'&&(inLoop||isLoop(n)))
      if(bad)return bad
    }
  }
}
const summary=v=>windowLabel(v?.$window)|| (v?.$var?'$'+v.$var:typeof v==='object'?JSON.stringify(v):String(v))
export function describe(n,targets){
  if(n.kind==='group')return n.body.length+' 步'
  if(n.kind==='comment')return ''
  if(n.kind==='target')return targetSummary(n)
  if(n.kind==='inline')return [n.mode==='async'?(n.detached?'异步独立运行':'异步'):'已展开',n.body.length+' 步',n.saveAs].filter(Boolean).join(' · ')
  if(n.kind==='call'){
    const mode=n.mode==='async'?(n.detached?'异步 · 独立运行 · ':'异步 · '):''
    const action=definitions.get(n.macroId)?.action
    const label=action?.enabled?Object.entries(n.args).map(([key,v])=>key+' '+summary(v)).join(' · ').slice(0,100):targets.get(n.macroId)
    return mode+[label,n.saveAs].filter(Boolean).join(' → ')
  }
  if(n.kind==='task'){
    const id=n.taskId&&n.taskId.$var!==''?summary(n.taskId):''
    const timeout=n.op==='wait'&&n.timeoutMs?' · '+n.timeoutMs+' ms':''
    return [id+timeout,n.saveAs].filter(Boolean).join(' → ')
  }
  if(n.kind==='if')return predicateSummary(n,summary)
  if(n.kind==='while')return predicateSummary(n,summary)+' · 最多 '+(n.drafts?.maxIterations??n.maxIterations??'')+' 次'
  if(n.kind==='try')return hasExecutable(n.catch)?'出错时执行捕获分支':'捕获分支为空，异常继续向外抛出'
  if(n.kind==='variable')return variableSummary(n)
  if(n.kind==='return')return '返回 '+valueSummary(n.value??null).slice(0,120)
  if(n.kind==='break'||n.kind==='continue')return get(n).description
  const policy=n.kind==='tool'&&failureSummary(n.failure)
  return [actionSummary(n),policy].filter(Boolean).join(' · ')
}
export function actionSummary(n){
  const args=n.args
  if(n.kind==='flow'&&n.probe){
    const when=args.when==='matched'?'满足':args.when==='unmatched'?'不满足':args.when&&summary(args.when)
    return [get(n.probe)?.title||n.probe.title||n.probe.rawName,when,describe(n.probe)].filter(Boolean).join(' · ')
  }
  if(n.server==='basic'&&n.rawName==='wait'&&args.milliseconds!=null)return summary(args.milliseconds)+' ms'
  if(n.plugin==='rmt-uia'){
    const parent=args.parent_name||args.parent_id
    const control=[args.name,args.automation_id&&'#'+summary(args.automation_id)].filter(Boolean).map(summary).join(' ')
    const path=[parent&&summary(parent),control].filter(Boolean).join(' › ')
    return [path,args.window_id&&summary(args.window_id),n.saveAs&&'保存到 '+n.saveAs].filter(Boolean).join(' · ').slice(0,120)
  }
  if(n.plugin==='rmt-input'){
    if(['screen_track','input_track'].includes(n.rawName)&&Array.isArray(args.events)){
      return [n.rawName==='screen_track'?'屏幕轨迹':'前台轨迹',args.events.length+' 个事件',(args.events.at(-1)?.at_ms??0)+' ms',args.window_id&&summary(args.window_id)].filter(Boolean).join(' · ')
    }
    if(n.rawName==='screen_mouse'){
      const op={click:'点击',move:'移动',drag:'拖动',scroll:'滚轮'}[args.action]||'鼠标'
      const point=(x,y)=>'('+summary(x)+', '+summary(y)+')'
      return '屏幕'+op+' · '+point(args.x,args.y)+(args.action==='drag'?' → '+point(args.to_x,args.to_y):'')
    }
    const location=args.x!=null&&args.y!=null?'('+summary(args.x)+', '+summary(args.y)+')':''
    const mode=args.mode==='background'?'后台':args.mode==='foreground'?'前台':''
    const target=args.window_id?summary(args.window_id):args.mode==='foreground'?'当前窗口':''
    return [mode,args.key&&summary(args.key),args.text&&summary(args.text),location,target].filter(Boolean).join(' · ')
  }
  if(n.plugin==='rmt-vision'&&['find_image','find_scaled_image'].includes(n.rawName)){
    const file=typeof args.template_path==='string'?args.template_path.split(/[\\/]/).pop():''
    return [file,args.window_id&&summary(args.window_id),n.saveAs?'保存到 '+n.saveAs:''].filter(Boolean).join(' · ')
  }
  if(n.plugin==='rmt-basic'&&args.expression)return summary(args.expression)
  return Object.entries(args).filter(([,v])=>v!=null&&v!=='').slice(0,3).map(([,v])=>summary(v)).join(' · ').slice(0,120)
}
export function stepTitle(n){
  if(n.kind==='group')return n.title
  if(n.kind==='comment')return n.note
  const item=n.kind==='call'&&definitions.get(n.macroId)
  if(item&&item.action.enabled)return item.name
  return n.kind==='if'?'条件判断':get(n)?.title||n.title||n.rawName||'未知动作'
}
const stepAction=n=>n.kind==='task'?'task-'+n.op:n.rawName||n.kind

function previewCall(targets,lookup,select){
  const choice=h('select'),steps=h('ol','mc-call-preview'),info=h('p'),identity=h('code')
  choice.dataset.role='call-preview-choice'
  choice.ariaLabel='预览目标宏'
  for(const [id,label] of targets)choice.add(new Option(label,id))
  if(targets.has(select.value))choice.value=select.value
  const use=button('call-preview-use','使用此宏',()=>{
    if(!select.isConnected||!lookup(choice.value))return notify('目标已变化，请重新打开预览。')
    d.close()
    select.value=choice.value
    select.dispatchEvent(new Event('change',{bubbles:true}))
  })
  use.className='primary'
  function render(){
    const item=lookup(choice.value)
    identity.textContent='ID · '+choice.value
    use.disabled=!item||!select.isConnected
    steps.replaceChildren()
    if(!item){info.textContent='目标宏已不存在。';return}
    const rows=[]
    walkSteps(item.steps,(node,order,disabled)=>{
      rows.push({node,order,disabled})
    })
    let start=0
    function more(){
      const end=Math.min(rows.length,start+50)
      for(;start<end;start++){
        const {node,order,disabled}=rows[start]
        const text=node.kind==='call'?('调用宏 · '+(targets.get(node.macroId)||lookup(node.macroId)?.name||node.macroId)):
          node.kind==='variable'?'变量操作 · '+node.name:stepTitle(node)
        steps.append(h('li','',h('span','',order),h('bdi','',text),disabled?h('small','','已禁用'):null))
      }
      if(start<rows.length){
        const next=button('call-preview-more','显示更多（剩余 '+(rows.length-start)+' 步）',()=>{next.remove();more()})
        steps.append(next)
      }
    }
    more()
    steps.scrollTop=0
    info.textContent=[rows.length+' 个步骤',item.action?.description].filter(Boolean).join(' · ')
  }
  choice.onchange=render
  render()
  const cancel=button('call-preview-close','取消',()=>d.close())
  const d=dialog('预览目标宏',h('div','ma-preview',choice,identity,info,steps,h('div','ma-buttons',cancel,use)))
  d.addEventListener('close',()=>steps.replaceChildren(),{once:true})
  choice.focus()
}

// Child editors remain independent during a run. Keep just the display
// information for reachable steps, indexed by both macro ID and node ID.
export function findStep(list,id){
  for(const n of list){
    if(n.id===id)return n
    for(const branch of branches(n)){
      const found=findStep(branch.steps,id)
      if(found)return found
    }
  }
}
export function callSnapshot(root,lookupMacro,targets){
  const children=new Map()
  function visit(list,steps,owner,prefix=''){
    for(const [i,n] of list.entries()){
      if(n.disabled)continue
      const order=prefix+(i+1)
      if(steps)steps.set(n.id,{order,kind:n.kind,title:stepTitle(n),summary:describe(n,targets),
        snapshot:n.kind==='target'||['invoke_control','click_window','screen_mouse'].includes(n.rawName)?JSON.stringify(n):undefined,
        mode:['call','inline'].includes(n.kind)?n.mode??'sync':undefined,
        action:stepAction(n),probeName:getProbeName(n),probeTitle:n.probe&&get(n.probe)?.title})
      if(n.kind==='call'&&n.macroId!==root.id&&!children.has(n.macroId)){
        const child=lookupMacro(n.macroId)
        if(child?.kind==='macro')children.set(child.id,new Map())
      }
      if(n.kind==='inline'){
        const inner=new Map()
        children.set(owner+':'+n.id,inner)
        visit(n.body,inner,owner,order+'.A')
      }else for(const branch of branches(n))visit(branch.steps,steps,owner,order+branch.suffix)
    }
  }
  visit(root.steps,null,root.id)
  // Map iteration includes new calls discovered while visiting each child.
  for(const [id,steps] of children)if(!id.includes(':'))visit(lookupMacro(id).steps,steps,id)
  return children
}
const getProbeName=n=>n.probe&&(get(n.probe)?.name||n.probe.rawName)
function output(n,item=false){
  if(n.kind==='variable')return {name:variablePath(n),scope:n.scope,literal:n.value}
  if(['call','inline'].includes(n.kind)&&n.mode==='async')return {name:n.saveAs,taskId:true}
  const spec=get(n)
  if(n.kind==='task'&&n.op==='query')return {name:n.saveAs,schema:spec.outputSchema,condition:{field:'status',equals:'success'}}
  if(n.kind==='flow'){
    const name=item?n.itemAs:n.saveAs
    if(n.probe)return {...output(n.probe),name}
    if(spec?.flow?.each)return {name,schema:item?{properties:{
      item:spec.outputSchema?.properties?.items?.items??{},index:{type:'integer'},count:{type:'integer'}
    }}:{type:'integer'}}
    return {name,schema:spec?.outputSchema?.properties?.value}
  }
  return {name:n.saveAs,schema:spec?.outputSchema,condition:condition(spec)}
}
function variables(sources){
  return [...collectOutputs(sources).vars.values()]
}
function collectOutputs(sources,vars=new Map()){
  for(const {node,item,branch} of sources){
    if(node.disabled||node.kind==='comment')continue
    if(node.kind==='group'){
      const result=collectOutputs(node.body.map(node=>({node})),vars)
      if(!result.fallsThrough)return result
      continue
    }
    if(['break','continue','return'].includes(node.kind))return {vars,fallsThrough:false}
    if(!item&&['if','while','flow','try'].includes(node.kind)){
      const children=branches(node)
      // Inside a handler, only earlier branches can have written to macro or shared scope.
      const previous=branch?children.slice(0,children.findIndex(child=>child.key===branch)):children
      const paths=previous.map(({steps})=>collectOutputs(steps.map(node=>({node}))))
      // Local writes stay in their branch. Macro and shared writes can be
      // referenced after a branch, while ordinary results must be definite.
      for(const path of paths)for(const v of path.vars.values()){
        if(v.scope==='macro'||v.scope==='shared')vars.set(v.name,v)
      }
      if(node.kind==='try'){
        if(branch==='catch')vars.set(caughtError.name,caughtError)
        if(!branch){
          const [body,handler,final]=paths
          const recovered=hasExecutable(node.catch)&&handler.fallsThrough
          if(!final.fallsThrough||!body.fallsThrough&&!recovered)return {vars,fallsThrough:false}
        }
        continue
      }
      if(node.kind==='if'){
        const reachable=paths.filter(path=>path.fallsThrough)
        if(!reachable.length)return {vars,fallsThrough:false}
        for(const v of reachable[0].vars.values()){
          if(!v.scope&&reachable.every(path=>path.vars.has(v.name)))vars.set(v.name,v)
        }
        continue
      }
    }
    const v=output(node,item)
    if(v.name){
      if(node.kind==='variable'&&node.op==='delete')vars.delete(v.name)
      else vars.set(v.name,v)
    }
    if(node.kind==='variable'&&node.saveAs)vars.set(node.saveAs,{name:node.saveAs})
  }
  return {vars,fallsThrough:true}
}
function flowOptions(n,result,edit,refresh){
  const detection=n.plugin==='rmt-basic'&&['wait_condition','while_condition'].includes(n.rawName)
  const each=get(n)?.flow?.each
  const summary=h('summary','',icon('down'),each?'遍历变量':detection?'检测结果变量':'变量与回传')
  summary.dataset.role='macro-flow-advanced'
  const item=h('input')
  item.dataset.role='macro-item-as'
  item.placeholder='仅在本轮分支内可用'
  item.value=n.itemAs||''
  item.oninput=()=>{n.itemAs=item.value.trim();edit();refresh()}
  const options=h('details','mc-flow-options',summary,h('label','mc-output','本轮变量',item),result)
  options.open=!!(n.itemAs||n.saveAs||Object.values(n.feedback||{}).some(Boolean))
  if(each){
    const hint=h('div','mf-none')
    const explain=()=>{
      const name=n.itemAs
      if(!name){hint.textContent='填写本轮变量名后，可在循环体内引用元素、位置和总数。';return}
      hint.textContent=name+'.item 是当前元素，'+name+'.index 是位置（从 1 开始），'+name+'.count 是总数。遍历完成后返回总数。'
    }
    item.addEventListener('input',explain)
    explain()
    options.append(hint)
  }
  if(detection)return options
  for(const [i,{key,label}] of branches(n).entries()){
    // A plugin upgrade can replace an ordinary loop with a finite traversal.
    // Let users clear obsolete feedback without deleting the branch contents.
    if(each&&!n.feedback?.[key])continue
    const path=h('input'),list=h('datalist')
    list.id='mc-feedback-'+n.id+'-'+i
    path.setAttribute('list',list.id)
    path.dataset.feedback=key
    path.placeholder='变量名.字段，留空不回传'
    path.value=Object.hasOwn(n.feedback||{},key)?n.feedback[key]:''
    path.oninput=()=>{
      const value=path.value.trim()
      if(value)n.feedback={...n.feedback,[key]:value}
      else if(n.feedback)delete n.feedback[key]
      edit()
    }
    options.append(h('label','mc-output',h('span','',label+'回传'),path),list)
  }
  return options
}
function reviewDefinition(n,spec,accept){
  const removeProbe=n.probe&&spec.flow?.probe!==true
  return button('macro-adopt-definition',removeProbe?'移除检测动作并采用新定义':'已核对参数，采用新定义',()=>{
    if(n.kind==='flow'){
      const keys=Object.keys(spec.flow.branches)
      for(const [key,steps] of Object.entries(n.branches)){
        if(!keys.includes(key)&&(steps.length||Object.hasOwn(n.feedback||{},key)&&n.feedback[key])){
          return notify('插件已移除分支「'+key+'」，请先移出其中的动作并清空回传。')
        }
      }
      n.branches=Object.fromEntries(keys.map(key=>[key,Object.hasOwn(n.branches,key)?n.branches[key]:[]]))
      n.feedback=Object.fromEntries(Object.entries(n.feedback||{}).filter(([key])=>keys.includes(key)))
      if(removeProbe)delete n.probe
    }
    n.definition=savedDefinition(spec)
    delete n.actionForm
    captureForm(n,spec)
    accept()
  })
}
export function editor({uuid,change,render,current,pickers,openMacro,lookupMacro,getBindings,extract,links,expansions,evidenceAware}){
  const opened=new Set()
  const groups=groupViews()
  let callTargets
  const batch=batchEditor({uuid,change,render,extract,isLoop,lookupMacro,getBindings,dialog,button,targets:()=>callTargets})
  const sidebar=macroSidebar({categories,symbol,output,branches,stepTitle,links})
  function custom(items,active){
    definitions.clear()
    for(const item of items){
      if(item.kind!=='macro'||!item.action||definitionIssue(item.action))continue
      definitions.set(item.id,item)
    }
    sidebar.custom(customActions(items,definitions,active),definitions.get(active?.id)?.action.inputs||[])
  }
  function reveal(n){
    if(n.kind!=='group'&&n.kind!=='comment')opened.add(n.id)
    render()
    const card=document.querySelector('[data-node-id="'+n.id+'"]')
    groups.expose(card)
    card?.scrollIntoView({block:'nearest'})
  }
  function probeEditor(n,data,edit){
    const tools=macroTools().filter(canProbe)
    const selected=n.probe&&tools.find(s=>identity(s)===identity(n.probe))
    const choice=h('select')
    choice.dataset.role='flow-probe'
    if(!selected){
      const hint=n.probe?(n.probe.title||n.probe.rawName)+'（不可用）':tools.length?'请选择检测动作':'暂无可用检测动作'
      choice.add(new Option(hint,''))
      choice.options[0].disabled=true
    }
    for(const s of tools)choice.add(new Option(s.title||s.rawName,s.name))
    choice.value=selected?.name||''
    choice.disabled=!tools.length
    choice.oninput=choice.onchange=()=>{
      const next=tools.find(s=>s.name===choice.value)
      if(!next||next===selected||!choice.isConnected)return
      n.probe=toolNode(next,uuid())
      change();render()
    }
    data.prepend(h('label','mf-field',h('span','mf-heading',h('span','mf-label','检测动作'),
      h('span','mf-required','*')),h('span','mf-control',choice)))
    if(!n.probe)return
    const panel=h('div','mc-probe')
    panel.dataset.role='flow-probe-fields'
    if(selected){
      if(offerDefinition(n.probe,selected))panel.append(reviewDefinition(n.probe,selected,()=>{change();render()}))
      panel.append(fields(n.probe,selected,edit,pickers))
    }else panel.append(unavailable(n.probe,edit))
    return panel
  }
  function unavailable(n,edit,replace=false){
    const spec=offlineForm(n)
    const panel=h('div','',h('p','',n.plugin+' / '+n.rawName+' · '+(spec?'离线声明，仅供参考':'无可核实的声明')+' · 参数未校验'))
    if(spec){
      const {properties,required}=spec.parameters
      for(const [key,rule] of Object.entries(properties)){
        panel.append(h('div','',key+(required.includes(key)?'（必填）':'')+' '+JSON.stringify(rule)))
      }
    }
    const raw=h('textarea')
    raw.rows=8
    raw.ariaLabel='高级编辑原始参数'
    raw.value=JSON.stringify(n.args,null,2)
    panel.append(raw,button('apply-offline-args','应用未校验的参数',()=>{
      let args
      try{args=JSON.parse(raw.value)}catch{return notify('参数不是有效的 JSON。')}
      if(!args||typeof args!=='object'||Array.isArray(args))return notify('参数需要是 JSON 对象。')
      n.args=args
      edit()
      render()
    }))
    if(spec&&replace&&n.kind==='tool'){
      panel.append(stepDefaults({node:n,spec,tools:macroTools(),button,validate:validateArgs,commit(){change();render()}}))
    }
    return panel
  }
  function create(list,vars,s){
    let n
    const id=uuid()
    if(s.customId)n={id,kind:'call',macroId:s.customId,mode:'sync',args:{},saveAs:''}
    else if(s===targetSpec)n=newTarget(id)
    else if(s.kind==='if'||s.kind==='while'){
      const v=vars.at(-1)
      n={id,kind:s.kind,disabled:false,left:v?v.name+(v.condition?'.'+v.condition.field:''):'',op:'eq',right:v?.condition?.equals??true}
      Object.assign(n,s.kind==='while'?{body:[],maxIterations:1000}:{then:[],else:[]})
    }else if(s.kind==='variable'){
      const name=availableName(vars,'计数','宏.')
      n={id,kind:'variable',scope:'macro',name,op:'set',value:0,saveAs:''}
    }else if(controlSpecs.includes(s)){
      n={id,kind:s.kind}
      if(s.kind==='group')Object.assign(n,{title:'分组',body:[]})
      if(s.kind==='comment')return editNote(n,()=>{
        list.push(n)
        change()
        reveal(n)
      })
      if(s.kind==='try')Object.assign(n,{body:[],catch:[],finally:[]})
      if(s.kind==='return')n.value=null
      if(s.kind==='call')Object.assign(n,{macroId:'',mode:'sync',args:{},saveAs:''})
      if(s.kind==='task'){
        const name=vars.findLast(v=>v.taskId)?.name||''
        Object.assign(n,{op:s.op,taskId:{$var:name},saveAs:s.op==='query'?availableName(vars,'任务信息'):''})
        if(s.op==='wait')n.timeoutMs=0
      }
    }else{
      n={...toolNode(s,id),disabled:false,saveAs:condition(s)?availableName(vars,'匹配'):''}
      if(s.flow){
        n.kind='flow'
        n.branches=Object.fromEntries(Object.keys(s.flow.branches).map(key=>[key,[]]))
        n.itemAs=s.flow.each===true?availableName(vars,'本轮'):s.flow.probe===true?availableName(vars,'检测结果'):''
        n.feedback={}
      }
    }
    list.push(n)
    change()
    reveal(n)
  }
  function section(list,targets,prior=[],prefix='',target='',inLoop=false,positions=new Map()){
    if(!prefix)callTargets=targets
    const area=h('div','mc-list')
    const sources=prior.slice()
    const insert=spec=>create(list,variables(sources),spec)
    positions.set(list,{insert,label:target,inLoop})
    const add=button(prefix?'macro-branch-add':'macro-add','添加动作',()=>sidebar.pick(list),'plus')
    if(!prefix&&!list.length)area.append(h('div','mc-empty',icon('layers'),h('h3','','添加第一个动作'),h('p','','从已启用的工具中选择，按步骤顺序执行。')))
    for(const [index,n] of list.entries()){
      const group=h('div','mc-group'),spec=get(n),isIf=n.kind==='if'
      const folder=n.kind==='group',comment=n.kind==='comment'
      const note=()=>editNote(n,()=>{change();render()})
      const title=stepTitle(n)
      const head=h('div','mc-head')
      const tag=h('span','mc-summary'),warning=h('span','mc-warning')
      const toggle=button('macro-expand',h('strong','',title),()=>{
        if(comment)return note()
        if(opened.has(n.id))opened.delete(n.id)
        else opened.add(n.id)
        render()
      },symbol(isIf?n:spec))
      if(comment)toggle.title='编辑注释'
      else toggle.ariaExpanded=String(opened.has(n.id))
      const order=prefix+(index+1)
      const seq=h('button','mc-seq',order)
      const breakpoint=button('macro-breakpoint',null,()=>{
        if(breakpoint.closest('[inert]'))return
        if(n.breakpoint)delete n.breakpoint
        else n.breakpoint=true
        updateBreakpoint()
        change()
      })
      function updateBreakpoint(){
        breakpoint.ariaPressed=String(!!n.breakpoint)
        breakpoint.title=n.breakpoint?'移除断点':'设置断点，调试时在此步骤前暂停'
        breakpoint.ariaLabel='步骤 '+order+' · '+breakpoint.title
      }
      updateBreakpoint()
      const card=h('div','mc-card',head)
      card.dataset.nodeId=n.id
      card.dataset.kind=n.kind
      card.dataset.action=stepAction(n)
      if(n.kind==='call'&&definitions.get(n.macroId)?.action.enabled)card.dataset.customAction=n.macroId
      if(n.kind==='call'||n.kind==='inline')card.dataset.mode=n.mode??'sync'
      if(n.probe){
        const detector=get(n.probe)
        card.dataset.probeName=getProbeName(n)
        card.dataset.probeTitle=detector?.title||n.probe.title||n.probe.rawName
      }
      card.classList.toggle('mc-disabled',!!n.disabled)
      const update=()=>{
        const error=check(n,spec,inLoop,targets)
        tag.textContent=n.disabled?'已禁用':describe(n,targets)
        tag.title=tag.textContent
        warning.textContent=error&&!n.disabled?error:''
        warning.title=warning.textContent
        card.classList.toggle('has-issue',!!warning.textContent)
      }
      let previousArgs=n.inheritFields?structuredClone(n.args):null
      const edit=()=>{
        if((n.kind==='tool'||n.kind==='flow')&&!n.actionForm)captureForm(n,spec)
        if(previousArgs&&n.inheritFields){
          n.inheritFields=n.inheritFields.filter(k=>JSON.stringify(n.args[k])===JSON.stringify(previousArgs[k]))
          if(!n.inheritFields.length)delete n.inheritFields
          previousArgs=structuredClone(n.args)
        }
        update();change()
      }
      update()
      if(!comment)toggle.append(tag,warning,icon('down'))
      const move=(list2,to)=>{
        if(list===list2 && index===to)return
        list.splice(index,1)
        list2.splice(to,0,n)
        change()
        render()
      }
      const controls=h('div','mc-actions')
      const action=(name,text,run,disabled=false,role)=>{
        const b=tool(name,text,run)
        b.disabled=disabled
        if(role)b.dataset.role=role
        controls.append(b)
      }
      if(folder){
        action('pen','重命名分组',()=>{
          confirmAction({title:'重命名分组',value:n.title,label:'保存',action:'macro-group-rename-ok',accept:value=>{
            if(value!==n.title){n.title=value;change();render()}
          }})
          document.querySelector('#action input').ariaLabel='分组名称'
        },false,'group-rename')
        action('layers','封装为自定义动作',()=>extract({list,start:index,end:index}),false,'group-extract')
        action('ungroup','取消分组 (Ctrl+Shift+G)',()=>batch.ungroup([{node:n,list,index}]),false,'group-ungroup')
      }
      if(!comment)action('note',n.note?'编辑备注':'添加备注',note,false,'step-note')
      action('up','上移',()=>move(list,index-1),index===0)
      action('down','下移',()=>move(list,index+1),index===list.length-1)
      action('copy','复制步骤',()=>{
        const [clone]=copySteps([n],uuid)
        list.splice(index+1,0,clone)
        change();render()
      })
      if(!comment)action(n.disabled?'check':'disable',n.disabled?'启用步骤':'禁用步骤',()=>{n.disabled=!n.disabled;change();render()})
      action('trash','删除步骤',()=>{list.splice(index,1);change();render()})
      const grip=h('span','mc-grip',icon('grip'))
      grip.title='拖动调整顺序'
      grip.draggable=true
      batch.register(n,card,head,seq,grip)
      batch.dropTarget(card,list,index)
      if(!folder&&!comment)head.append(breakpoint)
      head.append(grip,seq,toggle,controls)
      if(n.note&&!comment)card.append(button('step-note-view',n.note,note,'note'))
      group.append(card)
      if(!folder&&!comment&&opened.has(n.id)){
        const body=h('div','mc-body')
        card.append(body)
        // The user may rename an earlier output while this card stays open.
        const before=sources.length
        body.addEventListener('focusin',e=>{
          const list=e.target.list
          if(!list)return
          const available=sources.slice(0,before)
          const key=e.target.dataset.feedback
          if(key!==undefined){
            available.push({node:n,item:true})
            for(const node of n.branches[key])available.push({node})
          }
          list.replaceChildren()
          const vars=variables(available)
          if(e.target.dataset.role==='task-id')vars.sort((a,b)=>Number(!!b.taskId)-Number(!!a.taskId))
          for(const path of suggestions(vars))list.append(new Option(path,path))
        })
        if(isIf||n.kind==='while')body.append(conditionEditor(n,edit))
        else if(n.kind==='target')body.append(targetEditor(n,macroTools(),edit,pickers))
        else if(n.kind==='try')body.append(h('div','mf-none',spec.description,
          h('br'),'仅在捕获分支内可引用 错误.message、错误.nodeId、错误.timeout、错误.attempts 和 错误.effect。'))
        else if(n.kind==='return')body.append(returnEditor(n,edit))
        else if(spec?.loopOnly)body.append(h('div','mf-none',spec.description))
        else if(spec){
          const variable=n.kind==='variable'
          const call=n.kind==='call'||n.kind==='inline'
          const task=n.kind==='task'
          let data
          if(call)data=callEditor(n,targets,edit,()=>{
            if(n.mode==='async'&&!n.saveAs)n.saveAs=availableName(variables(sources.slice(0,before)),'任务')
            change();render()
          },definitions,pickers)
          else if(task)data=taskEditor(n,spec,edit)
          else if(variable)data=variableEditor(n,edit,sidebar.refreshVariables)
          else data=fields(n,spec,edit,pickers)
          const save=h('input')
          save.dataset.role='macro-variable'
          save.placeholder='可选，填写变量名'
          save.value=n.saveAs||''
          save.oninput=()=>{n.saveAs=save.value.trim();edit();sidebar.refreshVariables()}
          const label=call?(n.mode==='async'?'保存任务 ID 到':'保存返回值到'):task&&n.op==='wait'?'保存返回值到':'保存结果到'
          const row=h('label','mc-output',label,save,variable||call||task?null:h('small','',spec.plugin+' / '+spec.rawName))
          if(n.kind==='call'){
            const jump=button('call-open','打开原宏',()=>openMacro(n.macroId),'macro')
            function insertCopy(source,options){
              let first
              try{first=expansions.expand(list,n,source,uuid,options)}
              catch(error){return notify(error.message)}
              opened.delete(n.id)
              change()
              reveal(first)
            }
            const expand=button('call-expand','展开为步骤',()=>insertCopy(lookupMacro(n.macroId)),'layers')
            expand.title='固定原步骤已保存的有效值，解除这次调用与原宏的关联。'
            const follow=button('call-expand-follow','展开并跟随本宏设置',()=>{
              const {library,item}=current()
              const preview=()=>{
                const source=lookupMacro(n.macroId)
                if(!source)throw Error('找不到原宏。')
                const copy={...item,steps:source.steps}
                const draft={...library,items:library.items.map(m=>m===item?copy:m)}
                const changes=previewDefaults(draft,macroTools().filter(t=>!t.blocked),walkSteps,validateArgs,new Set([item.id]))
                return {source:{...source,steps:copy.steps},changes}
              }
              try{
                const before=preview()
                const d=dialog('展开并跟随本宏设置',h('p','','保留继承选择。无法核验的提供方保留原值，运行前仍须核对。'),
                  ...before.changes.map(line=>h('p','',line)),button('call-follow-confirm','确认展开',()=>{
                    try{
                      const next=preview()
                      if(JSON.stringify(next)!==JSON.stringify(before))throw Error('原宏或设置已变化，请重新预览。')
                      d.close()
                      insertCopy(next.source,{follow:true})
                    }catch(error){notify(error.message)}
                  }))
              }catch(error){notify(error.message)}
            },'layers')
            const updateTarget=()=>{
              jump.hidden=expand.hidden=!targets.has(n.macroId)
              let linked=false
              if(current&&!jump.hidden)walkSteps(lookupMacro(n.macroId)?.steps??[],step=>{if(step.inheritFields?.length)linked=true})
              follow.hidden=!linked
              jump.title=targets.get(n.macroId)||''
            }
            data.addEventListener('input',updateTarget)
            data.addEventListener('change',updateTarget)
            updateTarget()
            const preview=button('call-preview','预览目标',()=>previewCall(targets,lookupMacro,data.querySelector('[data-role=call-target]')),'layers')
            preview.disabled=!targets.size
            data.append(h('div','mc-call-links',preview,jump,expand,follow))
          }
          const removed=n.probe&&spec.flow?.probe!==true
          if(removed||((n.kind==='tool'||n.kind==='flow')&&offerDefinition(n,spec)))body.append(reviewDefinition(n,spec,()=>{change();render()}))
          body.append(data)
          if(n.kind==='tool'&&current){
            const {library,item}=current()
            body.append(stepDefaults({node:n,spec,library,item,tools:macroTools(),button,validate:validateArgs,commit(){change();render()}}))
          }
          if(spec.flow?.probe===true){
            const panel=probeEditor(n,data,edit)
            if(panel)body.append(panel)
          }else if(removed)body.append(unavailable(n.probe,edit))
          body.append(n.kind==='flow'?flowOptions(n,row,edit,sidebar.refreshVariables):row)
          if(n.kind==='tool')body.append(failureEditor(n,condition(spec),edit,evidenceAware?.()))
        }else{
          body.append(unavailable(n,edit,true))
          if(n.probe)body.append(unavailable(n.probe,edit))
        }
      }
      const undoHost=folder||comment?card:card.querySelector('.mc-body')
      if(undoHost){
        const undo=expansions.undoFor(list,n)
        if(undo)undoHost.append(button('inline-undo','撤销展开',()=>{
          if(!targets.has(undo.original.macroId))return notify('原宏已不存在，无法恢复调用。')
          const restore=()=>{
            if(!undo.restore())return notify('展开的步骤或原调用已变化，无法撤销展开。')
            opened.delete(n.id)
            change()
            reveal(undo.original)
          }
          if(!undo.edited())return restore()
          confirmAction({title:'撤销展开？',description:'展开后对这些步骤的修改会丢失，恢复后将调用宏库中的原宏。',label:'撤销展开',action:'macro-undo-expand',accept:restore})
        },'refresh'))
      }
      for(const {key,label,steps,suffix} of branches(n)){
        const prior=n.kind==='inline'?[]:n.kind==='flow'?[...sources,{node:n,item:true}]:
          n.kind==='try'?[...sources,{node:n,branch:key}]:sources
        const sub=section(steps,targets,prior,order+suffix,order+' · '+label,n.kind!=='inline'&&(inLoop||isLoop(n)),positions)
        const branch=h('div','mc-branch',folder?null:h('div','mc-caption',label,batch.appendButton(steps)),sub)
        branch.dataset.branch=key
        if(folder){
          branch.classList.add('mc-folder')
          sub.append(batch.appendButton(steps))
          groups.bind(n,branch,toggle)
        }
        if(n.kind==='inline')sidebar.isolate(branch,n)
        group.append(branch)
      }
      sources.push({node:n})
      area.append(group)
    }
    area.append(add)
    if(!prefix){
      area.append(batch.appendButton(list))
      sidebar.bind(list,positions)
    }
    batch.dropTarget(add,list,list.length)
    return area
  }
  return {section,reveal,expose:groups.expose,sidebar,custom,batch,reset:()=>{opened.clear();sidebar.reset()}}
}
