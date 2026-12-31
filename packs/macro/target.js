import {h,icon} from '../../sdk/core.js'
import {targetAction} from './tool-dependencies.js'
import {sameContract} from './action-defaults.js'
import {currentDefinition,savedDefinition,captureForm,offlineForm} from './tool-definition.js'
import {windowFields,windowIssue,windowLabel} from './window.js'
import {controlPathIssue,controlPathLabel,defaults,fields,parseLiteral,scaleIssue,validateArgs} from './fields.js'

export const targetSpec={
  kind:'target',title:'定位点击',glyph:'scan',
  description:'按顺序尝试文字、图片、颜色、控件等定位方式，找到目标后点击一次。',
}
const scopes={desktop:'整个桌面',foreground:'当前前台窗口',window:'指定窗口'}
const methods={text:'文字',image:'图片',color:'颜色',control:'控件',point:'固定坐标',relative:'相对坐标',plugin:'插件'}
const coordinate=l=>l.type==='point'||l.type==='relative'
const filled=value=>typeof value==='string'&&!!value.trim()
const textLocator=()=>({type:'text',args:{text:''}})
const plugins=(tools,scope)=>tools.filter(s=>s.group==='external'&&s.readOnly&&s.localOnly&&!s.blocked&&
  s.macro?.locator?.space===(scope==='desktop'?'screen':'client'))
const matches=(s,l)=>s.plugin===l.plugin&&s.server===l.server&&s.rawName===l.rawName

// Only expose matching options. The host chooses the capture source, result
// count and color anchor, regardless of the tool's other available fields.
const searches=new Map([
  ['image',{server:'vision',tool:'find_image',key:'template_path',options:['tolerance','similarity','grayscale','scales']}],
  ['color',{server:'vision',tool:'find_color_pattern',key:'color',options:['tolerance']}],
  ['text',{server:'ocr',tool:'find_text',key:'text',options:['language','case_sensitive','regex']}],
])
const axes={x:'起点 X',y:'起点 Y',width:'宽度',height:'高度'}

function searchIssue({type,args}){
  const {key,options}=searches.get(type)
  if(Object.keys(args).some(k=>k!==key&&k!=='region'&&!options.includes(k)))return '含有不支持的定位参数'
  const {region,tolerance,similarity,language}=args
  if(region!==undefined&&(!region||typeof region!=='object'||Array.isArray(region)||
    Object.keys(region).length!==4||Object.keys(axes).some(k=>!Number.isInteger(region[k])||
      region[k]<(k==='x'||k==='y'?0:1)||region[k]>4294967295)))
    return '搜索区域需要非负整数起点和正整数宽高'
  if(tolerance!==undefined&&(!Number.isInteger(tolerance)||tolerance<0||tolerance>255))return '色差容许值应为 0 到 255 的整数'
  if(similarity!==undefined&&(!Number.isFinite(similarity)||similarity<=0||similarity>1))return '最低匹配比例应大于 0 且不超过 1'
  if(language!==undefined&&(!filled(language)||[...language].length>64))return '请填写有效的 OCR 语言标记，或留空使用默认语言'
  for(const k of ['grayscale','case_sensitive','regex']){
    if(args[k]!==undefined&&typeof args[k]!=='boolean')return '请检查定位开关'
  }
  return scaleIssue(args.scales)
}

function searchOptions(l,scope,tools,changed){
  const {server,tool,options}=searches.get(l.type)
  const lookup=name=>tools.find(s=>s.plugin==='rmt-'+server&&s.server===server&&s.group===server&&
    s.rawName===name&&s.readOnly&&!s.flow&&!s.blocked)?.parameters?.properties
  const scaled=l.type==='image'&&lookup('find_scaled_image')
  const source=lookup(tool)||scaled
  if(!source)return h('small','mt-info','定位工具不可用，请检查插件和授权。')
  // Flatten the optional rectangle for the standard parameter editor. Leave
  // it out entirely until a field is set, and persist incomplete numeric drafts.
  const properties={},args={}
  for(const key of options){
    const rule=key==='scales'?scaled?.scales:source[key]
    if(!rule)continue
    properties[key]=rule
    if(Object.hasOwn(l.args,key))args[key]=l.args[key]
  }
  for(const [key,label] of Object.entries(axes)){
    const rule=source.region?.properties?.[key]
    if(!rule)continue
    properties[key]={...rule,title:label+' (px)'}
    if(l.args.region?.[key]!==undefined)args[key]=l.args.region[key]
  }
  const draft={args,drafts:l.drafts}
  const spec={group:server,parameters:{properties,additionalProperties:false}}
  const editor=fields(draft,spec,()=>{
    for(const key of options)if(properties[key]){
      if(args[key]===undefined)delete l.args[key]
      else l.args[key]=args[key]
    }
    const region=Object.fromEntries(Object.keys(axes).filter(k=>args[k]!==undefined).map(k=>[k,args[k]]))
    if(Object.keys(region).length)l.args.region=region
    else delete l.args.region
    if(draft.drafts)l.drafts=draft.drafts
    else delete l.drafts
    changed()
  },{noBindings:true})
  const origin=scope==='desktop'?'虚拟桌面':'窗口客户区'
  const hint='搜索区域从'+origin+'左上角计算，四项留空时搜索全部。'+
    (l.type==='color'?'色差留空时精确匹配。':'')+
    (scaled?'倍率留空时只查原图，填写 [0.75,1,1.25] 可按顺序尝试多种尺寸。':'')
  const panel=h('details','mc-flow-options',h('summary','',icon('down'),'匹配选项与搜索区域'),
    h('small','mt-info',hint),editor)
  panel.dataset.role='target-search'
  panel.open=!!l.drafts||!!l.args.region||Object.keys(args).length>0
  return panel
}

export function newTarget(id){
  return {id,kind:'target',scope:'desktop',locators:[textLocator()]}
}

export function targetSummary(n){
  const list=n.locators||[]
  const {type,args={},rawName}=list[0]||{}
  let value=args[type]
  if(type==='control')value=args.name||args.automation_id
  if(type==='plugin')value=rawName
  if(type==='image')value=String(args.template_path||'').split(/[\\/]/).pop()
  if(coordinate({type})){
    const suffix=type==='relative'?'%':''
    value='('+(args.x??'')+suffix+', '+(args.y??'')+suffix+')'
  }
  return [n.scope==='window'?windowLabel(n.windowTitle):scopes[n.scope],methods[type],value,
    n.targetAction==='click'&&'按坐标点击',list.length>1&&'备用 '+(list.length-1)+' 项'].filter(Boolean).join(' · ').slice(0,120)
}

function locatorIssue(l,scope,tools){
  const a=l.args
  if(!a||typeof a!=='object'||Array.isArray(a))return '请检查定位参数'
  if(Object.keys(l.drafts??{}).length)return '请修正未完成的定位参数'
  if(searches.has(l.type)){
    const issue=searchIssue(l)
    if(issue)return issue
  }
  switch(l.type){
    case 'text':return filled(a.text)&&[...a.text].length<=256?'':'请填写 1 到 256 个字符的查找文字'
    case 'image':return filled(a.template_path)&&/^(?:[a-z]:[\\/]|\\\\|\/)/i.test(a.template_path)?'':'请填写图片的绝对路径'
    case 'color':return filled(a.color)&&/^#[\da-f]{6}$/i.test(a.color)?'':'请填写颜色，例如 #3366FF'
    case 'control':
      if(scope==='desktop')return '控件需要指定窗口或当前前台窗口'
      return filled(a.name)||filled(a.automation_id)?controlPathIssue(a.ancestors):'请选择控件或填写控件名称'
    case 'relative':return [a.x,a.y].every(v=>Number.isFinite(v)&&v>=0&&v<=100)?'':'相对坐标应在 0 到 100 之间'
    case 'point':
      if(![a.x,a.y].every(Number.isSafeInteger))return '请填写整数坐标'
      return scope!=='desktop'&&(a.x<0||a.y<0)?'窗口坐标不能为负数':''
    case 'plugin':{
      if(!l.rawName)return '请选择定位插件'
      // Portable actions must remain importable without installed plugins.
      if(tools===null)return [l.plugin,l.server,l.rawName,l.definition].every(filled)?'':'定位插件信息不完整'
      const spec=plugins(tools,scope).find(s=>matches(s,l))
      if(!spec)return '定位插件不可用，请检查范围或插件授权'
      if(!currentDefinition(l,spec))return '定位插件定义已变更，请核对参数'
      return validateArgs(l,spec)
    }
    default:return '请选择定位方式'
  }
}

export function targetIssue(n,tools=[]){
  if(!Object.hasOwn(scopes,n.scope))return '请选择定位范围'
  if(n.scope==='window'){
    const issue=windowIssue(n.windowTitle)
    if(issue)return issue
  }
  if(!Array.isArray(n.locators)||!n.locators.length)return '请添加定位方式'
  for(const [i,l] of n.locators.entries()){
    if(coordinate(l)&&i!==n.locators.length-1)return '坐标只能作为最后一种定位方式'
    const issue=locatorIssue(l,n.scope,tools)
    if(issue)return n.locators.length>1?'定位 '+(i+1)+' · '+issue:issue
  }
  if(!targetAction(n)&&(tools!==null||n.targetAction!==undefined))
    return '备用定位必须共用一种执行方式，请选择按坐标点击或仅使用控件定位'
  if(invalidTimeout(n))return '等待时间应为 0 到 60000 毫秒的整数'
  return ''
}

function invalidTimeout(n){
  return n.drafts?.timeoutMs!==undefined||n.timeoutMs!==undefined&&
    (!Number.isInteger(n.timeoutMs)||n.timeoutMs<0||n.timeoutMs>60000)
}

function action(role,title,run,glyph){
  const b=h('button','',glyph?icon(glyph):title)
  b.type='button'
  b.dataset.role='target-'+role
  b.onclick=run
  if(glyph)b.ariaLabel=b.title=title
  return b
}
function field(title,control,...buttons){
  control.ariaLabel=title
  return h('div','mt-field',h('span','mf-label',title),h('div','mf-control',control,...buttons))
}
function select(role,options,value,change){
  const el=h('select')
  el.dataset.role='target-'+role
  for(const [key,label] of Object.entries(options))el.add(new Option(label,key))
  el.value=value
  el.onchange=el.oninput=()=>{
    if(el.value!==String(value)&&el.isConnected)change(el.value)
  }
  return el
}

// 仅替换选中的定位槽。动作、坐标范围、备用顺序和执行输入不参与本次迁移。
export function locatorReplacement(locator,source,target){
  const prior=offlineForm(locator)??(source&&currentDefinition(locator,source)?source:null)
  const declared=!!prior&&sameContract(prior,target)
  const fields=target.parameters?.properties??{}
  const unknown=Object.keys(locator.args??{}).filter(k=>!Object.hasOwn(fields,k))
  const issue=declared?(unknown.length?'新定义未声明 '+unknown.join('、'):validateArgs(locator,target)):'契约或主版本不同，或原声明无法核实'
  const preserve=declared&&!issue
  const {plugin,server,rawName}=target
  const next={type:'plugin',plugin,server,rawName,definition:savedDefinition(target),
    args:preserve?structuredClone(locator.args):defaults(target)}
  captureForm(next,target)
  return {next,preserve,issue}
}

export function targetEditor(n,tools,edit,pickers={}){
  const root=h('div','mt-editor'),rows=h('div','mt-rows')
  const list=n.locators??=[]
  const result=h('div','mt-result')
  result.dataset.role='target-result'
  result.setAttribute('role','status')
  let revision=0
  function changed(){
    revision++
    result.textContent=''
    edit()
  }
  function refresh(){
    draw()
    changed()
  }
  function input(role,value,hint,put){
    const el=h('input')
    el.dataset.role='target-'+role
    el.value=value??''
    el.placeholder=hint
    el.autocomplete='off'
    el.spellcheck=false
    el.oninput=()=>{put(el.value);changed()}
    return el
  }
  function number(role,owner,key,values,hint){
    const el=input(role,owner.drafts?.[key]??values[key],hint,text=>{
      const {value,error}=parseLiteral(text,'number')
      if(error)owner.drafts={...owner.drafts,[key]:text}
      else{
        if(owner.drafts){
          delete owner.drafts[key]
          if(!Object.keys(owner.drafts).length)delete owner.drafts
        }
        if(value===undefined)delete values[key]
        else values[key]=value
      }
    })
    el.inputMode='decimal'
    return el
  }
  function pick(role,title,get,apply){
    if(!get)return null
    const b=action('pick-'+role,title,async()=>{
      b.disabled=true
      try{
        const value=await get()
        if(value&&b.isConnected){apply(value);refresh()}
      }catch(e){
        if(b.isConnected)result.textContent=e?.detail||e?.message||'无法选择，请手动输入'
      }finally{b.disabled=false}
    })
    b.className='mf-pick'
    return b
  }
  function pluginFields(row,l,index,available){
    const spec=available.find(s=>matches(s,l))
    const options={'':l.rawName?l.rawName+'（不可用）':'请选择定位插件'}
    for(const s of available)options[s.name]=(s.title||s.rawName)+' · '+s.plugin
    const preview=h('div','mt-provider-preview')
    const choice=select('plugin',options,spec?.name||'',name=>{
      const s=available.find(item=>item.name===name)
      choice.value=spec?.name||''
      if(!s)return
      const plan=locatorReplacement(l,spec,s)
      if(!l.rawName){
        list[index]=plan.next
        return refresh()
      }
      const reviewed=JSON.stringify([l,s,n.scope,plan])
      preview.replaceChildren(h('p','',l.plugin+' / '+l.rawName+' → '+s.plugin+' / '+s.rawName),
        h('p','',plan.preserve?'同一契约，参数核对通过，行为尚未验证。':plan.issue+'。确认后改用新定位默认参数。'),
        h('pre','',JSON.stringify({原参数:l.args,新参数:plan.next.args},null,2)),
        action('confirm-provider','确认切换此定位',()=>{
          const next=locatorReplacement(l,spec,s)
          if(list[index]!==l||!plugins(tools,n.scope).includes(s)||JSON.stringify([l,s,n.scope,next])!==reviewed){
            preview.textContent='定位或参数已变化，请重新选择。'
            return
          }
          list[index]=next.next
          refresh()
        }),action('cancel-provider','取消',()=>preview.replaceChildren()))
    })
    choice.options[0].disabled=true
    choice.disabled=!available.length
    row.append(field('定位插件',choice),preview)
    if(!spec){
      if(l.rawName)row.append(h('pre','',JSON.stringify(l.args,null,2)))
      return
    }
    row.append(fields(l,spec,changed,{...pickers,noBindings:true}))
    if(!currentDefinition(l,spec))row.append(action('accept','已核对参数，采用新定义',()=>{
      l.definition=savedDefinition(spec)
      captureForm(l,spec)
      refresh()
    }))
  }
  function parameters(row,l,index,available){
    const a=l.args??={}
    if(l.type==='plugin')return pluginFields(row,l,index,available)
    if(coordinate(l)){
      const relative=l.type==='relative'
      const label=relative?' (%)':n.scope==='desktop'?' (px)':' 客户区 (px)'
      const axes=h('div','mt-axes')
      for(const key of ['x','y'])axes.append(field(key.toUpperCase()+label,number(key,l,key,a,relative?'0 到 100':'整数')))
      row.append(axes)
    }else if(l.type==='image'){
      row.append(field('模板图片',input('image',a.template_path,'图片绝对路径',v=>{a.template_path=v}),
        pick('image','选择',pickers.pickImage,path=>{a.template_path=path})))
    }else if(l.type==='control'){
      const scoped=a.ancestors!==undefined
      const info=h('small','mt-info',[a.automation_id&&'ID '+a.automation_id,a.control_type,
        scoped?'完整层级 '+(controlPathLabel(a.ancestors)||'无效'):a.parent_name||a.parent_id].filter(Boolean).join(' · '))
      const name=input('control',a.name,'完整控件名称',v=>{
        // Keep an explicit path until it is removed or a new control is picked.
        if(scoped){
          if(v)a.name=v
          else delete a.name
          return
        }
        l.args={name:v}
        info.textContent=''
      })
      if(!a.name&&a.automation_id)name.placeholder='使用已选控件 ID'
      const choose=n.scope==='window'&&pickers.pickControl?async()=>{
        const title=!windowIssue(n.windowTitle)?n.windowTitle:await pickers.pickWindow?.({precise:false})
        if(!title||!name.isConnected)return
        const selector=await pickers.pickControl(title,'invoke_control')
        if(selector)return {title,selector}
      }:null
      row.append(field('控件名称',name,pick('control','选择控件',choose,({title,selector})=>{
        n.windowTitle=title
        l.args=selector
      })),info)
      if(scoped)row.append(action('clear-path','移除完整层级限制',()=>{
        delete a.ancestors
        refresh()
      }))
    }else if(l.type==='color'){
      row.append(field('目标颜色',input('color',a.color,'例如 #3366FF',v=>{a.color=v.trim()})))
    }else if(l.type==='text'){
      row.append(field('查找文字',input('text',a.text,'例如 确定',v=>{a.text=v})))
    }
    if(searches.has(l.type))row.append(searchOptions(l,n.scope,tools,changed))
  }
  function draw(){
    const scope=select('scope',scopes,n.scope,value=>{
      n.scope=value
      if(value!=='window')delete n.windowTitle
      refresh()
    })
    rows.replaceChildren(field('定位范围',scope))
    const mode=targetAction(n)
    if(n.scope!=='desktop'||!mode){
      const choices={click:'按坐标点击'}
      if(n.scope!=='desktop'&&list.every(l=>l.type==='control'))choices.invoke='调用控件'
      if(!mode)choices['']='请选择统一的执行方式'
      const execution=select('execution',choices,mode??'',value=>{
        if(!value)return
        n.targetAction=value
        refresh()
      })
      rows.append(field('命中后',execution))
    }
    if(n.scope==='window')rows.append(field('目标窗口',windowFields(n.windowTitle,value=>{
      n.windowTitle=value
      changed()
    },{role:'target-window',pickRole:'target-pick-window',pick:pickers.pickWindow})))
    const available=plugins(tools,n.scope)
    if(list.length>1)rows.append(h('small','mt-info','按顺序查找，找到后停止。坐标始终排在最后。'))
    for(const [i,l] of list.entries()){
      const row=h('div','mt-locator')
      row.dataset.role='target-locator'
      const options={...methods}
      if(n.scope==='desktop')options.control='控件（需选择窗口）'
      if(!available.length&&l.type!=='plugin')delete options.plugin
      const type=select('type',options,l.type,value=>{
        const next={type:value,args:{}}
        list.splice(i,1)
        list.splice(coordinate(next)?list.length:i,0,next)
        refresh()
      })
      for(const option of type.options){
        if(option.value==='control'&&n.scope==='desktop')option.disabled=true
        if(coordinate({type:option.value})&&list.some(other=>other!==l&&coordinate(other)))option.disabled=true
      }
      const heading=field(list.length===1?'定位方式':i?'备用 '+i:'优先定位',type)
      if(list.length>1){
        const move=to=>{list.splice(i,1);list.splice(to,0,l);refresh()}
        const up=action('up','上移',()=>move(i-1),'up')
        const down=action('down','下移',()=>move(i+1),'down')
        up.disabled=i===0||coordinate(l)
        down.disabled=i===list.length-1||coordinate(list[i+1])
        heading.lastElementChild.append(up,down,action('delete','删除定位',()=>{list.splice(i,1);refresh()},'trash'))
      }
      row.append(heading)
      parameters(row,l,i,available)
      rows.append(row)
    }
  }
  const add=action('add','添加备用定位',()=>{
    const at=list.findIndex(coordinate)
    list.splice(at<0?list.length:at,0,textLocator())
    refresh()
    rows.querySelectorAll('[data-role=target-type]')[at<0?list.length-1:at].focus()
  })
  add.prepend(icon('plus'))
  const test=action('test','测试定位',async()=>{
    const issue=targetIssue(n,tools)
    if(issue){result.textContent=issue;return}
    const start=revision
    test.disabled=true
    result.textContent=n.scope==='foreground'?'请切到目标窗口，2.5 秒后开始定位':'正在查找，不会点击'
    try{
      const message=await pickers.testTarget(n)
      if(start===revision)result.textContent=message||''
    }catch(e){
      if(start===revision)result.textContent=e?.detail||e?.message||'定位测试失败'
    }finally{test.disabled=false}
  })
  test.disabled=!pickers.testTarget
  test.title='仅查找目标，不会点击'
  test.prepend(icon('scan'))
  const summary=h('summary','',icon('down'),'高级设置')
  summary.dataset.role='target-advanced'
  const timeout=number('timeout',n,'timeoutMs',n,'0 表示不等待')
  timeout.value=n.drafts?.timeoutMs??n.timeoutMs??0
  const advanced=h('details','mc-flow-options',summary,field('等待 (ms)',timeout))
  advanced.open=invalidTimeout(n)
  draw()
  root.append(rows,h('div','mt-actions',test,add),result,advanced)
  return root
}
