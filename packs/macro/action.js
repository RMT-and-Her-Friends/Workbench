import {h,icon} from '../../sdk/core.js'
import {windowFields,windowIssue,windowLabel} from './window.js'
import {binding,parseLiteral} from './fields.js'
import {remap} from './action-links.js'

const types={text:'文本',number:'数字',boolean:'开关',choice:'单选',file:'文件',window:'窗口',json:'JSON'}
export const inputTypeLabel=type=>types[type]??type
const hints={text:'输入文本',number:'输入数字',file:'文件路径',window:'完整窗口标题',json:'输入 JSON'}
const record=v=>v!==null&&typeof v==='object'&&!Array.isArray(v)
const own=(obj,key)=>obj&&Object.hasOwn(obj,key)?obj[key]:undefined
const validName=s=>typeof s==='string'&&s&&s.trim()===s&&!/[.\p{Cc}]/u.test(s)
const validPath=s=>typeof s==='string'&&s.split('.').every(validName)

function valueIssue(input,value,bindings=false) {
  if(bindings&&binding(value))return validPath(value.$var)?'':'请填写变量名或字段路径'
  switch(input.type) {
    case 'text': return typeof value==='string'&&(!input.required||value.trim())?'':'请填写文本'
    case 'number': return Number.isFinite(value)&&(!Number.isInteger(value)||Number.isSafeInteger(value))?'':'请输入有效数字'
    case 'boolean': return typeof value==='boolean'?'':'请选择开关状态'
    case 'choice': return input.options?.includes(value)?'':'请重新选择有效选项'
    case 'file': return typeof value==='string'&&value.trim()?'':'请填写文件路径'
    case 'window': return record(value)&&Object.keys(value).length===1?windowIssue(value.$window):'请填写目标窗口条件'
    case 'json': return ''
    default: return '未知参数类型'
  }
}

// Presets can be partial. Leave absent values absent so that callers inherit
// future changes to defaults. Extra arguments belong to the caller.
export function actionIssue(action,args={},allowBindings=false,link) {
  const issue=definitionIssue(action)
  if(issue)return issue
  if(link!==undefined){
    const preset=action?.presets?.find(p=>p.id===link)
    if(!preset||!link)return '关联预设已失效，请重新选择或解除关联'
    if(!record(args))return '动作参数需要是 JSON 对象'
    args={...args}
    for(const {name,type} of action.inputs){
      const value=own(args,name)
      if((value===undefined||value===null&&type!=='json')&&Object.hasOwn(preset.args,name))
        args={...args,[name]:preset.args[name]}
    }
  }
  return action?argsIssue(action,args,allowBindings,false):''
}
function argsIssue(action,args,allowBindings,partial) {
  if(!record(args))return '动作参数需要是 JSON 对象'
  for(const input of action.inputs) {
    const value=own(args,input.name)
    if(value===undefined||value===null&&input.type!=='json') {
      if(!partial&&input.required&&!Object.hasOwn(input,'default'))return '请填写必填参数「'+input.name+'」'
      continue
    }
    const issue=valueIssue(input,value,allowBindings)
    if(issue)return input.name+' · '+issue
  }
  return ''
}

export function definitionIssue(action) {
  if(action===undefined)return ''
  if(!record(action)||typeof action.enabled!=='boolean'||!Array.isArray(action.inputs))return '动作定义无效'
  if(action.description!==undefined&&typeof action.description!=='string')return '请填写动作说明文本'
  if(action.output!==undefined&&action.output!==''&&!validPath(action.output))return '请检查返回值的变量路径'
  const names=new Set(),ids=new Set()
  for(const input of action.inputs) {
    if(!validName(input?.name))return '请填写参数名，不能含点号、控制字符或首尾空格'
    if(names.has(input.name))return '参数名重复 · '+input.name
    names.add(input.name)
    if(input.id!==undefined){
      if(typeof input.id!=='string'||!input.id||ids.has(input.id))return '参数标识无效或重复 · '+input.name
      ids.add(input.id)
    }
    if(typeof input.type!=='string'||!Object.hasOwn(types,input.type))return input.name+' · 未知参数类型'
    if(input.required!==undefined&&typeof input.required!=='boolean')return input.name+' · 必填设置无效'
    if(input.options!==undefined&&(!Array.isArray(input.options)||input.options.some(v=>typeof v!=='string')))
      return input.name+' · 选项需要是文本列表'
    if(input.type==='choice') {
      const choices=input.options
      if(!Array.isArray(choices)||!choices.length||choices.some(v=>typeof v!=='string'||!v.trim())||
         new Set(choices).size!==choices.length)return input.name+' · 请填写选项，每行一项，不能重复'
    }
    if(Object.hasOwn(input,'default')) {
      const issue=valueIssue(input,input.default)
      if(issue)return input.name+' 的默认值 · '+issue
    }
  }
  if(action.presets===undefined)return ''
  if(!Array.isArray(action.presets))return '请检查参数预设'
  names.clear()
  ids.clear()
  for(const preset of action.presets) {
    if(typeof preset?.name!=='string'||!preset.name.trim()||!record(preset.args))return '请检查预设名称与参数'
    if(names.has(preset.name))return '预设名重复 · '+preset.name
    names.add(preset.name)
    if(preset.id!==undefined){
      if(typeof preset.id!=='string'||!preset.id||ids.has(preset.id))return '预设标识无效或重复 · '+preset.name
      ids.add(preset.id)
    }
    const issue=argsIssue(action,preset.args,false,true)
    if(issue)return '预设「'+preset.name+'」 · '+issue
  }
  return ''
}

function role(el,name,title) {
  el.dataset.role='action-'+name
  if(title)el.ariaLabel=title
  return el
}
function button(name,title,click,glyph) {
  const el=role(h('button','',glyph?icon(glyph):title),name,title)
  el.type='button'
  el.onclick=click
  if(glyph)el.title=title
  return el
}
function text(name,title,value,set,placeholder=title) {
  const el=role(h('input'),name,title)
  el.placeholder=placeholder
  el.value=value??''
  el.oninput=()=>set(el.value)
  return el
}
function check(name,title,value,set) {
  const el=role(h('input'),name,title)
  el.type='checkbox'
  el.checked=!!value
  el.oninput=()=>set(el.checked)
  return h('label','ma-check',el,title)
}
function show(type,value) {
  if(value===undefined)return ''
  if(type==='json')return JSON.stringify(value)
  if(type==='window')return windowLabel(value?.$window)
  if(type==='boolean'&&typeof value==='boolean')return value?'开启':'关闭'
  return typeof value==='object'?JSON.stringify(value):String(value)
}
function parse(type,raw) {
  if(raw==='')return {value:undefined}
  if(type==='number'||type==='json')return parseLiteral(raw,type)
  if(type==='boolean')return {value:raw==='true'}
  return {value:raw}
}

// Keep unfinished numeric/JSON edits separate from valid data, including
// while a call step is folded and re-opened.
function put(node,key,value,error,raw) {
  if(error) {
    node.drafts={...node.drafts,action:{...node.drafts?.action,[key]:raw}}
    return
  }
  if(node.drafts?.action) {
    delete node.drafts.action[key]
    if(!Object.keys(node.drafts.action).length)delete node.drafts.action
    if(!Object.keys(node.drafts).length)delete node.drafts
  }
  if(value===undefined) {
    if(node.args)delete node.args[key]
  } else {
    node.args={...node.args,[key]:value}
  }
}

function field({input,node,edit,pickers,list,defaults=false,presetKeys,preset}) {
  const {type,name}=input
  const key=defaults?'default':presetKeys?.get(input)??name
  const title=defaults?'默认值':name
  const label=h('span','ma-label',title)
  label.title=title+' · '+types[type]
  if(!defaults&&input.required)label.append(h('span','mf-required',' *'))
  const control=h('div','mf-control'),feedback=h('div','mf-error')
  const line=h('div','ma-field',label,control,feedback)
  const initial=own(node.args,key)
  let draft=own(node.drafts?.action,key)
  let bound=!!list&&draft===undefined&&binding(initial)
  let reference=bound?initial.$var:'',fixed=bound?undefined:initial
  const toggle=button('bind','绑定变量',()=>{
    bound=!bound
    put(node,key,bound?{$var:reference}:fixed,!bound&&draft!==undefined,draft)
    render().focus()
    edit()
  },'code')
  if(list) {
    toggle.dataset.param=name
    toggle.className='mf-bind'
    line.append(toggle)
  }
  function render() {
    toggle.ariaPressed=String(bound)
    toggle.title=toggle.ariaLabel=bound?'改用固定值':'绑定变量'
    const choices=bound?null:type==='boolean'?[true,false]:type==='choice'?input.options:null
    const json=!bound&&type==='json'
    const el=role(h(choices?'select':json?'textarea':'input'),defaults?'default':'value',title)
    el.dataset.param=name
    el.autocomplete='off'
    el.spellcheck=false
    el.ariaRequired=String(!defaults&&!!input.required)
    control.replaceChildren(el)
    const inherited=!defaults&&Object.hasOwn(input,'default')
    const hint=own(preset?.args,name)!==undefined?'关联 · '+show(type,preset.args[name]):inherited?'默认 · '+show(type,input.default):choices?(defaults?'不设置':input.required?'请选择':'选填'):hints[type]
    if(bound) {
      el.setAttribute('list',list.id)
      el.placeholder='变量路径，如 参数.次数'
      el.value=reference
    } else if(type==='window') {
      el.placeholder=hint
      control.replaceChildren(windowFields(fixed?.$window,selector=>{
        fixed=selector===undefined?undefined:{$window:selector}
        put(node,key,fixed)
        validate(fixed)
        edit()
      },{control:el,pick:pickers?.pickWindow,pickRole:'action-pick',pickLabel:'选窗口'}))
      validate(fixed)
      return el
    } else if(choices) {
      el.add(new Option(hint,''))
      for(const value of choices)el.add(new Option(show(type,value),String(value)))
      if(fixed!=null&&!choices.includes(fixed)) {
        const old=new Option('已失效 · '+show(type,fixed),'')
        old.disabled=true
        el.add(old)
        el.selectedIndex=el.options.length-1
      } else el.selectedIndex=choices.indexOf(fixed)+1
    } else {
      if(json) { el.rows=2; el.className='mf-json' }
      if(type==='number')el.inputMode='decimal'
      el.placeholder=hint
      el.value=draft??(fixed===null&&type!=='json'?'':show(type,fixed))
      const picker=type==='file'?pickers?.pickFile:null
      if(picker) {
        const choose=button('pick','选文件',async()=>{
          choose.disabled=true
          try {
            const result=await picker()
            if(typeof result==='string'&&result&&el.isConnected) { el.value=result; el.oninput() }
          } catch(error) { feedback.textContent=error.detail||'选择失败，请重试' }
          finally { choose.disabled=false }
        })
        choose.className='mf-pick'
        choose.dataset.param=name
        control.append(choose)
      }
    }
    function validate(value,error) {
      const empty=value===undefined||value===null&&type!=='json'
      feedback.textContent=error||(empty?'':valueIssue(input,value,!!list))
      el.ariaInvalid=String(!!feedback.textContent)
    }
    validate(bound?{$var:reference}:fixed,draft!==undefined&&parse(type,draft).error)
    el.oninput=()=>{
      const raw=el.value
      const {value,error}=bound?{value:{$var:raw.trim()}}:parse(type,raw)
      if(bound)reference=value.$var
      else {
        draft=error?raw:undefined
        if(!error)fixed=value
      }
      put(node,key,value,error,raw)
      validate(value,error)
      edit()
    }
    return el
  }
  render()
  return line
}

export function actionFields({action,node,edit,pickers,list,presetKeys,linkable=false}) {
  const root=h('div','ma-fields')
  const names=new Set(action.inputs.map(i=>presetKeys?.get(i)??i.name))
  const changed=()=>{ select.selectedIndex=0; edit() }
  const select=role(h('select'),'preset','复制参数')
  const link=role(h('select'),'preset-link','关联预设')
  link.oninput=()=>{
    if(link.value)node.linkedPresetId=link.value
    else delete node.linkedPresetId
    render()
    changed()
  }
  function render() {
    root.replaceChildren()
    if(!presetKeys&&action.presets?.length) {
      root.append(h('div','ma-field',h('span','ma-label','参数预设'),h('div','mf-control',select)))
    }
    const preset=node.linkedPresetId===undefined?undefined:action.presets?.find(p=>p.id===node.linkedPresetId)
    if(linkable&&(action.presets?.length||node.linkedPresetId!==undefined)){
      link.replaceChildren(new Option('不关联',''))
      for(const p of action.presets??[])if(p.id)link.add(new Option(p.name,p.id))
      if(node.linkedPresetId!==undefined&&!preset){
        const missing=new Option('预设失效，请重新选择',node.linkedPresetId)
        missing.disabled=true
        link.add(missing)
      }
      link.value=node.linkedPresetId??''
      root.append(h('div','ma-field',h('span','ma-label','关联预设'),h('div','mf-control',link)),
        h('small','','关联只填补空缺，清空覆盖值后跟随预设。复制参数会解除关联。'))
    }
    for(const input of action.inputs)root.append(field({input,node,edit:changed,pickers,list,presetKeys,preset}))
    const keys=new Set([...Object.keys(node.args??{}),...Object.keys(node.drafts?.action??{})])
    for(const key of keys) {
      if(names.has(key))continue
      const remove=button('remove-extra','移除多余参数',()=>{
        put(node,key,undefined)
        render()
        changed()
      },'trash')
      remove.dataset.param=key
      const value=own(node.drafts?.action,key)??JSON.stringify(node.args[key])
      const row=h('div','ma-extra',h('span','',key+' · '+value),remove)
      row.title='未在动作中定义，已保留原值'
      root.append(row)
    }
  }
  select.add(new Option('复制参数…',''))
  select.options[0].disabled=true
  select.add(new Option('恢复默认值',''))
  for(const p of action.presets??[])select.add(new Option(p.name,p.name))
  select.oninput=()=>{
    delete node.linkedPresetId
    const snapshot=structuredClone(action.presets?.[select.selectedIndex-2]?.args??{})
    for(const name of names)put(node,name,undefined)
    node.args={...node.args,...snapshot}
    render()
    edit()
  }
  render()
  return root
}

function modal({id,title,item,pickers,accept,submit}) {
  const dialog=h('dialog','ma-dialog'),body=h('div','ma-body'),error=h('p','mt-error')
  dialog.id=id
  dialog.ariaLabel=title
  error.role='alert'
  const close=()=>dialog.close()
  const heading=h('div','dialog-title',h('h2','',title),h('span','',item.name),button('close','关闭',close,'close'))
  const save=button(id==='macro-action'?'save':'run',accept,async()=>{
    if(dialog.inert||body.inert)return
    dialog.inert=true
    try {
      const issue=await submit()
      if(issue===false)return
      if(issue)error.textContent=issue
      else close()
    } catch(e) { error.textContent=e.detail||'操作未完成，请重试。' }
    finally { dialog.inert=false }
  })
  save.className='primary'
  const footer=h('footer','',button('cancel','取消',close),save)
  const options={...pickers}
  for(const key of ['pickWindow','pickFile'])if(pickers?.[key])options[key]=async(...args)=>{
    heading.inert=body.inert=footer.inert=true
    try { return await pickers[key](...args) }
    finally { heading.inert=body.inert=footer.inert=false }
  }
  dialog.append(heading,body,h('div','mt-approval'),error,footer)
  dialog.onkeydown=e=>e.stopPropagation()
  dialog.oncancel=e=>{
    if(body.inert||dialog.inert)e.preventDefault()
    if(body.inert)pickers.stopPicker?.()
  }
  body.oninput=()=>{ error.textContent='' }
  dialog.addEventListener('close',()=>dialog.remove())
  document.body.append(dialog)
  return {dialog,body,options}
}

export function runArgs({item,pickers,debug,initialArgs}) {
  const action=item.action
  if(!action?.inputs.length)return Promise.resolve({})
  return new Promise(resolve=>{
    const node={args:structuredClone(initialArgs??{})}
    let result=null
    const {dialog,body,options}=modal({
      id:'macro-run-args',title:debug?'调试参数':'运行参数',item,pickers,accept:debug?'调试':'运行',
      submit() {
        if(node.drafts?.action)return '请修正参数格式'
        const issue=actionIssue(action,node.args)
        if(issue)return issue
        result=node.args
      },
    })
    body.append(h('p','',action.description??''),actionFields({action,node,edit:()=>{},pickers:options}))
    dialog.onclose=()=>resolve(result)
    dialog.showModal()
    body.querySelector('[data-role=action-value]')?.focus()
  })
}

export function editAction({item,pickers,save,uuid=()=>crypto.randomUUID()}) {
  const action=structuredClone(item.action??{enabled:true,inputs:[]})
  action.presets??=[]
  // Preset values follow the input row while the user types, including
  // temporary duplicate or blank labels. Only saved names leave this dialog.
  const presetKeys=new Map(action.inputs.map(p=>[p,p.name]))
  let added=0
  const defaults=new Map()
  const {dialog,body,options}=modal({
    id:'macro-action',title:'自定义动作',item,pickers,accept:'保存',
    async submit() {
      for(const node of defaults.values())if(node.drafts?.action)return '请修正默认值格式'
      for(const p of action.presets)if(p.drafts?.action)return '请修正预设「'+p.name+'」的参数格式'
      const result=structuredClone(action)
      if(!result.description)delete result.description
      if(!result.output)delete result.output
      if(!result.presets.length)delete result.presets
      const keys=new Map(action.inputs.map(p=>[presetKeys.get(p),p.name]).filter(([a,b])=>a!==b))
      const invalid=definitionIssue({...result,presets:[]})
      if(invalid)return invalid
      try {
        for(const p of result.presets??[])p.args=remap(p.args,keys,'预设「'+p.name+'」')
      }catch(e){return e.message}
      const issue=definitionIssue(result)
      if(issue)return issue
      for(const key of keys.keys())if(key.startsWith('.'))keys.delete(key)
      return save(result,keys)
    },
  })
  const inputs=h('div','ma-cards'),presets=h('div','ma-cards')
  function renderPresets() {
    presets.replaceChildren()
    for(const p of action.presets) {
      const name=text('preset-name','预设名称',p.name,value=>p.name=value.trim())
      const remove=button('remove-preset','删除预设',()=>{
        action.presets.splice(action.presets.indexOf(p),1)
        card.remove()
      },'trash')
      const card=h('section','ma-card',h('div','ma-row',name,remove),
        actionFields({action,node:p,pickers:options,edit:()=>{},presetKeys}))
      presets.append(card)
    }
  }
  function appendInput(input) {
    const node={args:{default:input.default}}
    defaults.set(input,node)
    const name=text('name','参数名',input.name,value=>{
      input.name=value.trim()
      renderDefault()
      renderPresets()
    },'参数名，如 次数')
    const select=role(h('select'),'type','参数类型')
    for(const [id,label] of Object.entries(types))select.add(new Option(label,id))
    select.value=input.type
    const required=check('required','必填',input.required,v=>{
      input.required=v
      renderDefault()
      renderPresets()
    })
    const remove=button('remove-input','删除参数',()=>{
      const key=presetKeys.get(input)
      if(key.startsWith('.'))for(const p of action.presets)put(p,key,undefined)
      presetKeys.delete(input)
      action.inputs.splice(action.inputs.indexOf(input),1)
      defaults.delete(input)
      card.remove()
      renderPresets()
    },'trash')
    const choices=role(h('textarea'),'options','单选选项')
    choices.rows=2
    choices.placeholder='每行一个选项'
    choices.value=input.options?.join('\n')??''
    const holder=h('div')
    const card=h('section','ma-card',h('div','ma-row',name,select,required,remove),choices,holder)
    function renderDefault() {
      choices.hidden=input.type!=='choice'
      holder.replaceChildren(field({input,node,pickers:options,defaults:true,edit:()=>{
        if(node.args.default===undefined)delete input.default
        else input.default=node.args.default
        renderPresets()
      }}))
    }
    choices.oninput=()=>{
      input.options=choices.value.split('\n').map(s=>s.trim()).filter(Boolean)
      renderDefault()
      renderPresets()
    }
    select.oninput=select.onchange=()=>{
      if(input.type===select.value)return
      input.type=select.value
      delete input.default
      put(node,'default',undefined)
      if(input.type==='choice')choices.oninput()
      else {
        delete input.options
        renderDefault()
        renderPresets()
      }
    }
    renderDefault()
    inputs.append(card)
    return name
  }
  function section(key,title,label,add) {
    const b=button('add-'+key,label,add)
    b.prepend(icon('plus'))
    return h('div','ma-section',h('strong','',title),b)
  }
  const enabled=check('enabled','在动作库中显示',action.enabled,v=>action.enabled=v)
  const description=text('description','动作说明',action.description,v=>action.description=v.trim(),'简述动作的用途（选填）')
  const output=text('output','返回值',action.output,v=>action.output=v.trim(),'变量路径，如 计算结果.value 或 宏.计数')
  body.append(enabled,description,
    section('input','输入参数','添加参数',()=>{
      const input={id:uuid(),name:'',type:'text'}
      presetKeys.set(input,'.'+(++added))
      action.inputs.push(input)
      appendInput(input).focus()
      renderPresets()
    }),
    h('small','','在宏中绑定「参数.参数名」读取。留空时使用默认值。'),inputs,
    h('label','ma-output','返回值',output),
    h('small','','选填。「结束宏」步骤指定的返回值优先。'),
    section('preset','参数预设','添加预设',()=>{
      action.presets.push({id:uuid(),name:'',args:{}})
      renderPresets()
      presets.lastChild.querySelector('input').focus()
    }),
    h('small','','可只填部分参数。修改会影响关联此预设的新运行，已复制的值不变。'),presets)
  action.inputs.forEach(appendInput)
  renderPresets()
  dialog.showModal()
  return dialog
}
