import {h,icon} from '../../sdk/core.js'
import {fieldEditor,formView} from './form.js'
import {windowFields,windowIssue} from './window.js'
import {rowEditor,rowVariants} from './array-rows.js'

// Labels are presentation only. MCP still receives the original property names
// and types, including arbitrary property names from third-party schemas.
const labels = {
  desktop:'整个桌面',
  expression:'表达式', milliseconds:'等待时长 (ms)', window_id:'目标窗口', template_path:'模板图片',
  template_paths:'模板图片列表', region:'搜索区域', text:'文本', path:'文件路径', cwd:'工作目录',
  command:'命令', query:'搜索内容', content:'内容', old_text:'原文', new_text:'替换为',
  x:'横坐标 X', y:'纵坐标 Y', from_x:'起点 X', from_y:'起点 Y', to_x:'终点 X', to_y:'终点 Y',
  mode:'输入模式', backend:'输入方式', ahi_profile:'AHI 设备组合', count:'次数', key:'按键', button:'鼠标键', modifiers:'修饰键',
  hold_ms:'按住时长 (ms)', interval_ms:'间隔 (ms)', duration_ms:'持续时间 (ms)', steps:'步骤',
  relative:'相对移动', axis:'滚动方向', color:'颜色', tolerance:'色差容许值', similarity:'最低匹配比例',
  grayscale:'灰度匹配', max_results:'最多返回条数', language:'语言', regex:'正则表达式',
  case_sensitive:'区分大小写', points:'颜色点',
}
const options = {
  check:'勾选',uncheck:'取消勾选',toggle:'切换',select:'选中',deselect:'取消选中',file:'新建文件',clipboard:'剪贴板',
  milliseconds:'毫秒',seconds:'秒',minutes:'分钟',hours:'小时',days:'天',
  foreground:'前台', background:'后台', auto:'自动', window_message:'窗口消息', sendinput:'SendInput',
  windows_event:'Windows Event', ahi:'AHI', viiper:'VIIPER', left:'左键', right:'右键', middle:'中键',
  vertical:'垂直', horizontal:'水平', matched:'满足', unmatched:'不满足',
}

const record = v => !!v && typeof v === 'object' && !Array.isArray(v)
export const binding = v => record(v) && typeof v.$var === 'string' && Object.keys(v).length === 1
const selectable = enumeration => Array.isArray(enumeration) &&
  enumeration.every(v => v === null || typeof v !== 'object')
const has = (object, key) => Object.hasOwn(object, key)
const own = (object, key) => has(object, key) ? object[key] : undefined

export const numberIssue = '数字超出安全范围，若是编号可用双引号保存为文本。'
const unsafe = n => !Number.isFinite(n) || Number.isInteger(n) && !Number.isSafeInteger(n)

// Check every JSON number before the parsed result reaches a saved step.
// Only literal fields accept non-JSON text as a string.
export function parseLiteral(text, mode='literal') {
  if (mode === 'number') {
    if (!text.trim()) return {value:undefined}
    if (!/^[+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?$/i.test(text.trim())) return {error:'请输入有效数字'}
    const value = Number(text)
    return unsafe(value) ? {error:'数字超出安全范围'} : {value}
  }
  try {
    let invalid = false
    const value = JSON.parse(text,(_,v) => {
      if (typeof v === 'number' && unsafe(v)) invalid = true
      return v
    })
    return invalid ? {error:numberIssue} : {value}
  } catch {
    return mode === 'json' ? {error:'请输入有效 JSON'} : {value:text}
  }
}

const systemWindow = (spec, key) => key === 'window_id' && ['desktop','input','vision','ocr','uia'].includes(spec.group)
const needsControl = spec => spec.group === 'uia' && spec.plugin === 'rmt-uia' && spec.server === 'uia' &&
  ['find_control','invoke_control','set_control_value','read_control','set_control_state'].includes(spec.rawName)
const levelKeys = ['name','automation_id','control_type']
const controlKeys = [...levelKeys,'parent_id','parent_name']
const controlFields = (c,keys) => Object.fromEntries(keys.filter(k => typeof c[k] === 'string' && c[k].trim()).map(k => [k,c[k]]))
const satisfies = (actual,expected) => Object.keys(expected).every(key => actual[key] === expected[key])

export function controlPathIssue(path,allowBindings=false) {
  if (path === undefined || allowBindings && binding(path)) return ''
  if (!Array.isArray(path) || path.length > 31) return '完整控件层级应为最多 31 层的数组'
  for (const [i,level] of path.entries()) {
    if (allowBindings && binding(level)) continue
    if (!record(level) || !Object.keys(level).length || Object.entries(level).some(([key,v]) =>
      !levelKeys.includes(key) || !(allowBindings && binding(v)) &&
      (typeof v !== 'string' || !v.trim() || v.includes('\0') || [...v].length > 512)))
      return '第 '+(i+1)+' 层请填写有效的名称、ID 或控件类型'
  }
  return ''
}

export function controlPathLabel(path) {
  if (!Array.isArray(path) || controlPathIssue(path)) return ''
  return path.map(c => [c.name,c.automation_id,c.control_type].filter(Boolean).join(' · ')).join(' › ') || '窗口直属'
}

// list_controls is a depth-first Control View snapshot. Keep anonymous nodes
// and build paths before filtering by action, visibility or enabled state.
export function controlOptions(controls, action, full=false) {
  const stack = []
  const items = controls.map(c => {
    const depth = c.depth
    if (!Number.isInteger(depth) || depth < 1 || depth > 32 || depth > stack.length+1) {
      stack.length = 0
      return {c}
    }
    stack.length = depth-1
    const path = stack.every(Boolean) ? stack.slice() : undefined
    const level = controlFields(c,levelKeys)
    stack.push(!c.password && level.control_type && !controlPathIssue([level]) ? level : null)
    return {c,path}
  }).filter(({c}) => !c.password)
  return items.map(({c,path},index) => {
    const selector = controlFields(c,controlKeys)
    const status = !c.enabled ? '已禁用' : c.offscreen ? '不可见' : ''
    let reason = ''
    if (!selector.name && !selector.automation_id) reason = '无名称或 ID'
    else {
      const others = items.filter((item,i) => i !== index && satisfies(item.c,selector))
      if (full || others.length) {
        if (!path || others.some(item => !item.path)) reason = '控件层级不完整'
        else if (others.some(item => item.path.length === path.length &&
          path.every((level,i) => satisfies(item.path[i],level)))) reason = '完整层级仍匹配多个控件'
        else selector.ancestors = path
      }
      if (!reason && !['find_control','read_control'].includes(action) && status) reason = status
    }
    if (action === 'set_control_state' && !c.can_toggle && !c.can_select) return null
    if (action === 'invoke_control' && !c.can_invoke) return null
    if (action === 'set_control_value' && !c.can_set_value) return null
    return {selector, disabled:!!reason, note:reason||status, depth:c.depth, path:controlPathLabel(path)}
  }).filter(Boolean)
}
const inputWindow = (spec,key) => key === 'window_id' && spec.group === 'input' && spec.plugin === 'rmt-input'
const background = (spec,args) => (args.mode ?? spec.parameters.properties.mode?.default) === 'background'
function title(spec,key,rule) {
  if (rule.title) return String(rule.title)
  if (spec.group === 'external') return key
  if (key === 'path' && ['ocr','vision'].includes(spec.group)) return '图片路径'
  if (key === 'steps' && rule.type === 'integer') return '滚动格数'
  return own(labels,key) ?? key
}

export function defaults(spec,provided={}) {
  const values = []
  for (const [key, rule] of Object.entries(spec.parameters?.properties ?? {})) {
    if (!record(rule)) continue
    const value = has(rule, 'const') ? rule.const : rule.default
    if (value !== undefined && !systemWindow(spec,key)) values.push([key,structuredClone(value)])
  }
  const initial = Object.fromEntries(values)
  const args = {...initial,...provided}
  const required = new Set(Array.isArray(spec.parameters?.required) ? spec.parameters.required : [])
  for (const key of Object.keys(spec.macro?.fieldWhen ?? {})) {
    // Start drafts like a manual step, then narrow by the supplied selector.
    // A later selection must not inject defaults absent from the initial form.
    if (required.has(key) || has(provided,key)) continue
    for (const state of [initial,args]) {
      const mode = fieldMode(spec,key,state)
      if (mode === 'unused' || mode === 'unknown') delete args[key]
    }
  }
  return args
}

function problem(value, rule, required, windowTitle) {
  if (value === undefined) return required ? '请填写必填参数' : ''
  if (binding(value)) return value.$var.split('.').every(s => s.trim()) ? '' : '请填写变量名或字段路径'
  if (windowTitle) return record(value)&&Object.keys(value).length===1 ? windowIssue(value.$window) : '请填写目标窗口条件'
  if (selectable(rule.enum) && !rule.enum.includes(value)) return '请重新选择有效选项'
  if (value === null && Array.isArray(rule.type) && rule.type.includes('null')) return ''
  if (rule.type === 'string') {
    if (typeof value !== 'string') return '请输入文本'
    const length = [...value].length
    if (length < rule.minLength) return '至少需要 ' + rule.minLength + ' 个字符'
    if (length > rule.maxLength) return '最多允许 ' + rule.maxLength + ' 个字符'
  }
  if (rule.type === 'number' || rule.type === 'integer') {
    if (!Number.isFinite(value)) return '请输入有效数字'
    if (rule.type === 'integer' && !Number.isInteger(value)) return '请输入整数'
    if (value < rule.minimum) return '不能小于 ' + rule.minimum
    if (value > rule.maximum) return '不能大于 ' + rule.maximum
    if (typeof rule.exclusiveMinimum === 'number' && value <= rule.exclusiveMinimum) return '必须大于 ' + rule.exclusiveMinimum
    if (typeof rule.exclusiveMaximum === 'number' && value >= rule.exclusiveMaximum) return '必须小于 ' + rule.exclusiveMaximum
  }
  if (rule.type === 'boolean' && typeof value !== 'boolean') return '请选择开关状态'
  if (rule.type === 'object' && !record(value)) return '请输入 JSON 对象'
  if (rule.type === 'array') {
    if (!Array.isArray(value)) return '请输入 JSON 数组'
    if (value.length < rule.minItems) return '至少需要 ' + rule.minItems + ' 项'
    if (value.length > rule.maxItems) return '最多允许 ' + rule.maxItems + ' 项'
  }
  return ''
}

function properties(spec) {
  const schema = spec.parameters ?? {}
  const required = new Set(Array.isArray(schema.required) ? schema.required : [])
  const order = Array.isArray(spec.macro?.fieldOrder) ? spec.macro.fieldOrder : []
  const rank = key => order.includes(key) ? order.indexOf(key) : order.length
  return Object.entries(schema.properties ?? {}).map(([key, value]) => ({
    key, rule:record(value) ? value : {}, required:required.has(key),
    windowTitle:systemWindow(spec,key),
  })).sort((a,b) => rank(a.key)-rank(b.key) ||
    Number(b.windowTitle)-Number(a.windowTitle) || Number(b.required)-Number(a.required))
}

// A mode may be bound to a variable and only become known at runtime.
// In that case keep every option available and let the tool check its input.
function fieldMode(spec,key,args) {
  const when = spec.macro?.fieldWhen?.[key]
  if (!record(when) || typeof when.field !== 'string' || !Array.isArray(when.values)) return
  const selector = spec.parameters?.properties?.[when.field]
  if (!record(selector) || !selectable(selector.enum) || when.field === key) return
  const mode = has(args,when.field) ? args[when.field] : selector.default
  if (!selector.enum.includes(mode)) return 'unknown'
  if (!when.values.includes(mode)) return 'unused'
  return when.required === true ? 'required' : 'optional'
}
const unusedMessage = '当前选项不使用此参数，请清空或切换选项'

function imagePath(spec,key) {
  return key === 'template_path' && spec.group === 'vision' ||
    key === 'path' && ['ocr','vision'].includes(spec.group)
}

export function scaleIssue(scales,allowBindings=false) {
  if (scales === undefined || allowBindings && binding(scales)) return ''
  if (!Array.isArray(scales) || !scales.length || scales.length > 8 ||
      scales.some(v => !(allowBindings && binding(v)) && (!Number.isFinite(v) || v < 0.25 || v > 4)))
    return '请填写 1 至 8 个缩放倍率，每个倍率应在 0.25 至 4 之间'
  return ''
}

function fieldProblem(spec,key,value,rule,required,windowTitle) {
  if (key === 'scales' && spec.group === 'vision') {
    const issue = scaleIssue(value,true)
    if (issue) return issue
  }
  if (key === 'ancestors' && needsControl(spec)) {
    const issue = controlPathIssue(value,true)
    if (issue) return issue
  }
  if (imagePath(spec,key) && typeof value === 'string' && !/^(?:[a-z]:[\\/]|\\\\|\/)/i.test(value)) {
    return '请填写图片的绝对路径'
  }
  return problem(value,rule,required,windowTitle)
}

function jsonHint(rule) {
  if (!rule.type && !rule.properties) return '输入 JSON，如 "文本"、42、true 或 null'
  const array = rule.type === 'array'
  const shape = array ? rule.items : rule
  const keys = Object.keys(shape?.properties ?? {})
  if (keys.length) return (array ? 'JSON 数组，每项字段为 ' : 'JSON 对象，字段为 ') + keys.join('、')
  return array ? '输入 JSON 数组，例如 []' : '输入 JSON，例如 {}'
}

function bindingRow(control,list,feedback) {
  const name = h('input'), path = h('input'), add = h('button','mf-pick','插入变量')
  for (const [input,role,hint] of [[name,'binding-name','名称，如 单价'],[path,'binding-path','变量路径，如 宏.单价']]) {
    input.dataset.role = role
    input.placeholder = hint
    input.setAttribute('aria-label',hint)
    input.autocomplete = 'off'
    input.spellcheck = false
  }
  path.setAttribute('list',list.id)
  add.dataset.role = 'binding-add'
  add.type = 'button'
  const row = h('div','mf-bindings',name,path,add)
  const fail = (message,input) => {
    feedback.textContent = message
    input.focus()
  }
  add.onclick = () => {
    // Always inspect the current text. The saved object can predate an invalid edit.
    const text = control.value.trimEnd() || '{}'
    const {value,error} = parseLiteral(text,'json')
    if (error || !record(value)) return fail(error || '请先填写 JSON 对象',control)
    if (has(value,'$var')) return fail('不能向整个对象的变量绑定中添加字段',control)
    const key = name.value.trim(), ref = path.value.trim()
    const reserved = part => ['__proto__','prototype','constructor'].includes(part)
    if (!/^[\p{Alphabetic}_][\p{Alphabetic}_0-9]*$/u.test(key) || reserved(key))
      return fail('请填写有效名称，以字母、汉字或下划线开头，后续可含数字',name)
    if (has(value,key)) return fail('名称已存在，请换一个名称或直接编辑 JSON',name)
    if (ref.split('.').some(part => !part || part.trim() !== part || reserved(part) || /\p{Cc}/u.test(part)))
      return fail('请填写完整的变量路径',path)
    // Append without reserializing or reformatting existing JSON entries.
    const entry = JSON.stringify(key)+': '+JSON.stringify({$var:ref})
    control.value = text.slice(0,-1).trimEnd()+(Object.keys(value).length ? ',' : '')+'\n  '+entry+'\n}'
    name.value = path.value = ''
    control.dispatchEvent(new Event('input',{bubbles:true}))
    name.focus()
  }
  return row
}

// Provider contexts are literal. For an editable step, count only the minimum
// size of each binding until the host has resolved its actual arguments.
export function argumentSizeIssue(spec,args,bindings=false) {
  if (!spec?.argumentKiB) return ''
  const json = JSON.stringify(args,bindings ? (_,value)=>binding(value)?0:value : undefined)
  const limit = spec.argumentKiB * 1024
  if (json.length*3 > limit && new TextEncoder().encode(json).length > limit)
    return '单次参数合计最多 '+spec.argumentKiB+' KiB（UTF-8 JSON），请缩小范围或分批处理'
  return ''
}

// Only parsed values belong in args. Pending edits have to survive folding
// a step or reopening the library, and must prevent execution of stale data.
export function validateArgs(step, spec) {
  const fields = properties(spec)
  const args = step.args
  if (!record(args)) return '参数需要是 JSON 对象'
  for (const [key,text] of Object.entries(step.drafts ?? {})) {
    const type = fields.find(field => field.key === key)?.rule.type
    const mode = type === 'integer' || type === 'number' ? 'number' : 'json'
    return parseLiteral(text,mode).error || '请修正参数中的 JSON 格式'
  }
  for (const {key,rule,required,windowTitle} of fields) {
    const mode = !required && fieldMode(spec,key,args)
    if (mode === 'unused' && has(args,key)) return title(spec,key,rule)+' · '+unusedMessage
    const needed = inputWindow(spec,key) ? background(spec,args) : required || mode === 'required'
    const error = fieldProblem(spec,key,own(args,key),rule,needed,windowTitle)
    if (error) return title(spec,key,rule) + ' · ' + error
    if (spec.macro?.editors?.[key]==='rows' && Array.isArray(args[key])) {
      const variants=rowVariants(rule)
      if(variants)for(const [i,item] of args[key].entries()){
        if(binding(item))continue
        const variant=variants.get(item?.type)
        const issue=variant?validateArgs({args:item},{group:spec.group,parameters:variant.parameters}):'项目类型无效'
        if(issue)return '第 '+(i+1)+' 项 · '+issue
      }
    }
  }
  const sizeIssue = argumentSizeIssue(spec,args,true)
  if (sizeIssue) return sizeIssue
  if (fields.some(f => f.windowTitle) && fields.some(f => f.key === 'path') &&
      !binding(args.desktop) && [args.window_id,args.path,args.desktop===true].filter(Boolean).length!==1)
    return '请选择目标窗口、图片路径或整个桌面中的一项'
  if (fields.some(f => f.windowTitle) && !fields.some(f=>f.key==='path') && fields.some(f=>f.key==='desktop') &&
      !binding(args.desktop) && !!args.window_id === (args.desktop===true))
    return '请选择目标窗口或整个桌面中的一项'
  if (needsControl(spec) && ![args.name,args.automation_id].some(v => binding(v) || typeof v === 'string' && v.trim()))
    return '请选择控件，或填写控件名称、控件 ID 中的至少一项'
  if(spec.group==='desktop'&&spec.rawName==='window_exists'&&!Object.values(args).some(binding))
    return windowIssue(args)
  return ''
}

// The list is only a convenience. A tool without outputSchema can still be
// referenced as a whole or by a manually entered path verified at run time.
export function suggestions(variables) {
  const paths = new Set()
  function walk(name, schema, depth, literal) {
    paths.add(name)
    if (!depth) return
    if (Array.isArray(literal) && literal.length) walk(name+'.0',null,depth-1,literal[0])
    if (record(literal) && !binding(literal)) {
      for (const [key,value] of Object.entries(literal)) {
        if (key.trim() && !key.includes('.')) walk(name+'.'+key,null,depth-1,value)
      }
    }
    if (!record(schema)) return
    for (const [key,child] of Object.entries(schema.properties ?? {})) {
      if (!key.includes('.')) walk(name+'.'+key,child,depth-1)
    }
    if (schema.items) walk(name+'.0',schema.items,depth-1)
  }
  for (const {name,schema,condition,literal} of variables) {
    walk(name,schema,3,literal)
    if (condition?.field) paths.add(name+'.'+condition.field)
  }
  return paths
}

export function parameterView(spec,props=properties(spec)) {
  return formView(spec,props,({key,rule},value)=>!fieldProblem(spec,key,value,rule,true,false))
}

export function presetIssue(step,spec,values) {
  if (spec.blocked || step.disabled) return '此动作已禁用'
  const next = {...step.args,...values}
  for (const key of Object.keys(values)) {
    const current = own(step.args,key)
    if (binding(current)) return '先将已绑定的参数切换为固定值'
    if (has(step.drafts??{},key)) return '先完成正在编辑的参数'
    if (current !== null && typeof current === 'object') return '请先检查现有参数'
  }
  for (const key of Object.keys(spec.macro?.fieldWhen??{})) {
    if (Array.isArray(spec.parameters?.required) && spec.parameters.required.includes(key)) continue
    if (fieldMode(spec,key,next)==='unused' && (has(values,key) ||
        fieldMode(spec,key,step.args)!=='unused' && (has(step.args,key) || has(step.drafts??{},key))))
      return '预设与当前参数不兼容，请先检查条件选项'
  }
  return ''
}

// Keep a regular input as the source of truth. Native controls clamp or
// normalize their values, so never write those values back when rendering.
function addPicker(row,control,editor,name) {
  const slider = editor.type==='slider'
  const helper = h('input',slider?'mf-slider':'mf-color')
  helper.dataset.editor = editor.type
  helper.type = slider?'range':'color'
  helper.ariaLabel = name+(slider?' · 滑块':' · 选择颜色')
  if (slider) {
    helper.min = editor.minimum
    helper.max = editor.maximum
    helper.step = editor.step
    helper.title = editor.minimum+' – '+editor.maximum
  }
  const sync = () => {
    const value = control.value
    const valid = slider ? value.trim() && Number.isFinite(Number(value)) : /^#[0-9a-f]{6}$/i.test(value)
    if (slider) helper.value = valid ? String(Number(value)) : ''
    else helper.value = valid ? value : '#000000'
    helper.classList.toggle('mf-unset',!valid)
  }
  control.addEventListener('input',sync)
  helper.oninput = () => {
    if (!helper.isConnected || helper.closest('[inert]')) return
    control.value = helper.value
    control.dispatchEvent(new Event('input',{bubbles:true}))
  }
  sync()
  row.append(helper)
}

let serial = 0
export function fields(step, spec, onChange, pickers={}) {
  const grid = h('div','mf-grid')
  const args = step.args ??= {}
  const props = properties(spec)
  const drafts = new Map(Object.entries(step.drafts ?? {}))
  const conditions = []
  const presets = [], setters = new Map()
  let refreshWindow
  function changed(key) {
    if (drafts.size) step.drafts = Object.fromEntries(drafts)
    else delete step.drafts
    for (const condition of conditions) {
      if (key===undefined || condition.field === key || condition.selector === key) condition.refresh()
    }
    for (const update of presets) update()
    onChange()
  }
  const list = h('datalist')
  list.id = 'mf-vars-'+(++serial)
  grid.append(list)
  if (!props.length && spec.parameters?.additionalProperties === false) {
    grid.append(h('span','mf-none','此动作无需参数'))
    return grid
  }

  // Tools with a free-form object schema expose one JSON editor.
  if (!props.length) props.push({key:'',rule:{type:'object', title:'参数'},whole:true})
  const view = parameterView(spec,props)
  if (view.description) grid.append(h('div','mf-wide mf-view-description',view.description))
  if (spec.argumentKiB) grid.append(h('div','mf-wide mf-view-description',
    '单次参数合计最多 '+spec.argumentKiB+' KiB（按变量取值后的 UTF-8 JSON 计算）'))
  if (view.presets.length) {
    const bar = h('div','mf-wide mf-presets',h('span','','填入预设'))
    for (const {title,values} of view.presets) {
      const button = h('button','',title)
      button.type = 'button'
      button.dataset.role = 'macro-preset'
      const preview = Object.entries(values).map(([key,v])=>key+' = '+JSON.stringify(v)).join('\n')
      const update = () => {
        const issue = presetIssue(step,spec,values)
        button.disabled = !!issue
        button.title = issue || preview
      }
      button.onclick = () => {
        if (!button.isConnected || button.closest('[inert]') || presetIssue(step,spec,values)) return
        if (Object.entries(values).every(([key,v])=>own(args,key)===v)) return
        Object.assign(args,values)
        for (const [key,v] of Object.entries(values)) setters.get(key)(v)
        refreshWindow?.()
        changed()
      }
      presets.push(update)
      update()
      bar.append(button)
    }
    grid.append(bar)
  }
  for (const section of view.sections) {
    let host = grid
    if (section.title) {
      host = h('div','mf-wide mf-grid mf-group',h('div','mf-wide mf-section',section.title))
      if (section.description) host.append(h('div','mf-wide mf-view-description',section.description))
      grid.append(host)
    }
    for (const prop of section.fields) addField(host,prop)
  }
  return grid

  function addField(host,{key,rule,required:mandatory,windowTitle,whole}) {
    const conditional = !mandatory && !whole && !!spec.macro?.fieldWhen?.[key]
    let required = mandatory || fieldMode(spec,key,args) === 'required'
    const name = title(spec,key,rule)
    const ui = fieldEditor(spec,key,rule)
    const editor = ui.type
    const bindings = editor === 'bindings' && rule.type === 'object' && !pickers.noBindings && !whole && !has(rule,'const')
    const photo = editor === 'image-picker' || imagePath(spec,key)
    // Only the built-in window-aware services can resolve a $window selector.
    // Third-party tools opting in to this picker get a plain title string.
    const pickTitle = windowTitle || (editor === 'window-picker' && rule.type === 'string')
    const label = h('label','mf-label',name)
    const toggle = h('button','mf-bind',icon('code'))
    toggle.type = 'button'
    toggle.dataset.bind = key
    const help = typeof rule.description === 'string' && !windowTitle ? rule.description : ''
    const heading = h('div','mf-heading',label)
    const star = mandatory || conditional ? h('span','mf-required','*') : null
    if (star) heading.append(star)
    if (help) {
      const hint = h('span','mf-hint','?')
      hint.title = help
      hint.setAttribute('aria-label',help)
      heading.append(hint)
    }
    const row = h('div','mf-control')
    const feedback = h('div','mf-error')
    const field = h('div','mf-field',heading,row,feedback)
    if (!pickers.noBindings && !whole && !has(rule,'const')) field.append(toggle)
    host.append(field)
    let bound = !drafts.has(key) && binding(own(args,key))
    let fixed = bound ? undefined : own(args,key)
    let reference = bound ? args[key].$var : ''
    const choices = selectable(rule.enum) ? rule.enum : null
    const complex = !choices && !['string','number','integer','boolean'].includes(rule.type)
    const numeric = rule.type === 'number' || rule.type === 'integer'
    const long = rule.type === 'string' && (editor === 'multiline' || !['text','color','path'].includes(editor) &&
      (['content','old_text','new_text','command'].includes(key) || (spec.group === 'uia' && key === 'value')))
    field.classList.toggle('mf-wide',whole || complex || long || photo || pickTitle || key === 'path' || editor==='path' || editor==='slider')

    function put(value) {
      if (whole) {
        if (record(value)) step.args = value
      } else if (value === undefined) delete args[key]
      else Object.defineProperty(args,key,{value,enumerable:true,writable:true,configurable:true})
      if (key === 'mode') refreshWindow?.()
      changed(key)
    }

    let refreshCondition
    function render() {
      row.replaceChildren()
      row.classList.toggle('mf-with-bindings',bindings && !bound)
      toggle.setAttribute('aria-pressed',String(bound))
      toggle.title = bound ? '改用固定值' : '绑定变量'
      toggle.setAttribute('aria-label',name+' · '+toggle.title)
      const control = bound ? h('input') : choices || rule.type === 'boolean' ? h('select')
        : complex || long ? h('textarea') : h('input')
      control.id = 'mf-field-'+(++serial)
      label.htmlFor = control.id
      label.title = name === key ? name : name+' · '+key
      control.dataset.param = key
      control.autocomplete = 'off'
      control.spellcheck = false
      control.disabled = has(rule,'const')
      control.setAttribute('aria-required',String(!!required))
      row.append(control)
      let helper
      const check = (value,error='',reveal=true) => {
        if (helper) {
          toggle.disabled = drafts.has(key)
          helper.hidden = !toggle.disabled && binding(value)
        }
        const unused = conditional && value !== undefined && fieldMode(spec,key,args) === 'unused'
        const message = error || (unused ? unusedMessage : fieldProblem(spec,key,value,rule,required,windowTitle))
        control.setCustomValidity(message)
        feedback.textContent = reveal ? message : ''
        control.setAttribute('aria-invalid',String(!!feedback.textContent))
      }
      const initial = whole ? step.args : own(args,key)
      if (bound) {
        control.setAttribute('list',list.id)
        control.value = reference
        control.placeholder = '变量路径，如 参数.次数'
      } else if (control.tagName === 'SELECT') {
        const items = choices ?? [true,false]
        control.add(new Option(required ? '请选择' : '使用默认值',''))
        for (const [i,item] of items.entries()) {
          const text = ui.labels?.[i] ?? (typeof item === 'boolean' ? (item ? '开启' : '关闭')
            : spec.group === 'external' ? String(item) : own(options,item) ?? String(item))
          control.add(new Option(text,String(item)))
        }
        control.selectedIndex = items.indexOf(initial)+1
        control.oninput = control.onchange = () => {
          fixed = items[control.selectedIndex-1]
          if (fixed === own(args,key)) return
          put(fixed)
          check(fixed)
        }
      } else if (complex) {
        control.rows = 3
        control.className = 'mf-json'
        control.placeholder = jsonHint(rule)
        control.value = drafts.get(key) ?? JSON.stringify(initial,null,2) ?? ''
        if (bindings) {
          helper = bindingRow(control,list,feedback)
          row.append(helper)
        }
        const variants = editor==='rows' && !control.disabled && rowVariants(rule)
        if (variants) {
          row.append(rowEditor({control,variants,rule,group:spec.group,pickers,parseLiteral,fields,validateArgs,defaults}))
        }
      } else {
        if (!windowTitle) control.value = drafts.get(key) ?? initial ?? ''
        // A number input silently clears overflow (e.g. 1e309) before oninput.
        if (numeric) control.inputMode = 'decimal'
        if (long) control.rows = 2
        const placeholder = windowTitle ? '输入完整窗口标题，运行时定位'
          : pickTitle ? '输入窗口标题，按原文传给插件'
          : key === 'path' && props.some(f => f.windowTitle) ? '图片绝对路径，与目标窗口二选一'
          : photo ? '粘贴图片的绝对路径'
          : required ? '填写'+name : '选填'
        control.placeholder = ui.placeholder || placeholder
        const pick = pickTitle ? pickers.pickWindow : photo ? pickers.pickImage : editor==='path' ? pickers.pickFile : null
        if (!windowTitle && !control.disabled && (editor==='slider' || editor==='color'))
          addPicker(row,control,ui,name)
        if (windowTitle) {
          row.replaceChildren(windowFields(initial?.$window,selector=>{
            drafts.delete(key)
            fixed=selector===undefined?undefined:{$window:selector}
            put(fixed)
            check(fixed)
          },{control,pick}))
        } else if (pick && rule.type === 'string' && !control.disabled) {
          const button = h('button','mf-pick','选择')
          button.type = 'button'
          button.onclick = async () => {
            try {
              const result = await pick()
              if (!result || !control.isConnected || control.closest('[inert]')) return
              control.value = result
              control.dispatchEvent(new Event('input',{bubbles:true}))
            } catch (error) {
              feedback.textContent = error?.detail || '无法打开选择器，请手动输入'
            }
          }
          row.append(button)
        }
        if (windowTitle && needsControl(spec) && pickers.pickControl) {
          const button = h('button','mf-pick','选择控件')
          button.type = 'button'
          button.dataset.role = 'macro-pick-control'
          button.onclick = async () => {
            try {
              const selector=args.window_id?.$window??await pickers.pickWindow({precise:false})
              if(!selector||!control.isConnected)return
              const selected = await pickers.pickControl(selector,spec.rawName)
              if (!selected || !control.isConnected) return
              args.window_id={$window:selector}
              for (const key of [...controlKeys,'ancestors']) {
                drafts.delete(key)
                if (selected[key]) args[key] = selected[key]
                else delete args[key]
              }
              changed()
              const next = fields(step,spec,onChange,pickers)
              grid.replaceWith(next)
              next.querySelector('[data-role=macro-pick-control]')?.focus()
            } catch (error) {
              feedback.textContent = error?.detail || '无法选择控件，请手动填写'
            }
          }
          row.append(button)
        }
      }
      if (conditional) {
        // Never hide or silently drop an existing argument or an unfinished draft.
        refreshCondition = () => {
          const mode = fieldMode(spec,key,args)
          required = mode === 'required'
          star.hidden = !required
          field.hidden = mode === 'unused' && !has(args,key) && !drafts.has(key)
          control.setAttribute('aria-required',String(required))
          if (!bound && !complex && control.tagName !== 'SELECT') control.placeholder = ui.placeholder || (required ? '填写'+name : '选填')
          if (drafts.has(key)) check(undefined,parseLiteral(drafts.get(key),numeric?'number':'json').error)
          else check(own(args,key),'',has(args,key))
        }
        refreshCondition()
      } else if (inputWindow(spec,key)) {
        refreshWindow = () => {
          required = background(spec,args)
          if (star) star.hidden = !required
          control.setAttribute('aria-required',String(required))
          if (!bound) control.placeholder = required ? '输入完整窗口标题，运行时定位' : '留空使用当前前台窗口'
          check(own(args,key))
        }
        refreshWindow()
      } else {
        const error = drafts.has(key) ? parseLiteral(control.value,numeric?'number':'json').error || '请输入有效的 JSON 对象' : ''
        check(initial,error,initial !== undefined || drafts.has(key))
      }
      if (control.tagName === 'SELECT'||windowTitle&&!bound) return
      control.oninput = () => {
        const text = control.value
        drafts.delete(key)
        let value
        if (bound) {
          reference = text.trim()
          value = !reference && conditional && fieldMode(spec,key,args) === 'unused' ? undefined : {$var:reference}
        } else if (complex || numeric) {
          const parsed = text.trim() ? parseLiteral(text,numeric?'number':'json') : {value:whole ? {} : undefined}
          value = parsed.value
          if (parsed.error || whole && !record(value)) {
            drafts.set(key,text)
            check(undefined,parsed.error || '请输入有效的 JSON 对象')
            changed(key)
            return
          }
        } else value = text || required && !(conditional && rule.minLength > 0) ? text : undefined
        if (!bound) fixed = value
        put(value)
        check(value)
      }
    }
    toggle.onclick = () => {
      bound = !bound
      drafts.delete(key)
      put(bound ? {$var:reference} : fixed)
      render()
      row.querySelector('input,textarea,select')?.focus()
    }
    if (presets.length) setters.set(key,value=>{fixed=value;render()})
    render()
    if (conditional) conditions.push({field:key,selector:spec.macro.fieldWhen[key].field,refresh:()=>refreshCondition()})
  }
}
