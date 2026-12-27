import {h, icon} from '../dom.js'

// Labels are presentation only. MCP still receives the original property names
// and types, including arbitrary property names from third-party schemas.
const labels = {
  desktop:'整个桌面',
  expression:'表达式', milliseconds:'等待时长 (ms)', window_id:'目标窗口', template_path:'模板图片',
  template_paths:'模板图片列表', region:'搜索区域', text:'文本', path:'文件路径', cwd:'工作目录',
  command:'命令', query:'搜索内容', content:'内容', old_text:'原文', new_text:'替换为',
  x:'横坐标 X', y:'纵坐标 Y', from_x:'起点 X', from_y:'起点 Y', to_x:'终点 X', to_y:'终点 Y',
  mode:'输入模式', backend:'输入方式', count:'次数', key:'按键', button:'鼠标键', modifiers:'修饰键',
  hold_ms:'按住时长 (ms)', interval_ms:'间隔 (ms)', duration_ms:'持续时间 (ms)', steps:'步骤',
  relative:'相对移动', axis:'滚动方向', color:'颜色', tolerance:'色差容许值', similarity:'最低匹配比例',
  grayscale:'灰度匹配', max_results:'最多返回条数', language:'语言', regex:'正则表达式',
  case_sensitive:'区分大小写', points:'颜色点',
}
const options = {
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
  ['find_control','invoke_control','set_control_value'].includes(spec.rawName)
const controlKeys = ['name','automation_id','control_type','parent_id','parent_name']

export function controlOptions(controls, action) {
  const items = controls.filter(c => !c.password)
  return items.map((c,index) => {
    const keys = controlKeys.filter(key => c[key]?.trim())
    const status = !c.enabled ? '已禁用' : c.offscreen ? '不可见' : ''
    // Omitted properties are wildcards. Compare against the full list before filtering.
    let reason = ''
    if (!keys.includes('name') && !keys.includes('automation_id')) reason = '无名称或 ID'
    else if (items.some((other,i) => i !== index && keys.every(key => c[key] === other[key]))) reason = '匹配多个控件'
    else if (action !== 'find_control' && status) reason = status
    if (action === 'invoke_control' && !c.can_invoke) return null
    if (action === 'set_control_value' && !c.can_set_value) return null
    const selector = Object.fromEntries(keys.map(key => [key,c[key]]))
    return {selector, disabled:!!reason, note:reason||status, depth:c.depth}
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

export function defaults(spec) {
  const values = []
  for (const [key, rule] of Object.entries(spec.parameters?.properties ?? {})) {
    if (!record(rule)) continue
    const value = has(rule, 'const') ? rule.const : rule.default
    if (value !== undefined && !systemWindow(spec,key)) values.push([key,structuredClone(value)])
  }
  return Object.fromEntries(values)
}

function problem(value, rule, required, windowTitle) {
  if (value === undefined) return required ? '请填写必填参数' : ''
  if (binding(value)) return value.$var.split('.').every(s => s.trim()) ? '' : '请填写变量名或字段路径'
  if (windowTitle) return typeof value?.$window === 'string' && value.$window.trim() ? '' : '请输入完整的窗口标题'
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

function imagePath(spec,key) {
  return key === 'template_path' && spec.group === 'vision' ||
    key === 'path' && ['ocr','vision'].includes(spec.group)
}

function fieldProblem(spec,key,value,rule,required,windowTitle) {
  if (imagePath(spec,key) && typeof value === 'string' && !/^(?:[a-z]:[\\/]|\\\\|\/)/i.test(value)) {
    return '请填写图片的绝对路径'
  }
  return problem(value,rule,required,windowTitle)
}

function jsonHint(rule) {
  const array = rule.type === 'array'
  const shape = array ? rule.items : rule
  const keys = Object.keys(shape?.properties ?? {})
  if (keys.length) return (array ? 'JSON 数组，每项字段为 ' : 'JSON 对象，字段为 ') + keys.join('、')
  return array ? '输入 JSON 数组，例如 []' : '输入 JSON，例如 {}'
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
    const needed = inputWindow(spec,key) ? background(spec,args) : required
    const error = fieldProblem(spec,key,own(args,key),rule,needed,windowTitle)
    if (error) return title(spec,key,rule) + ' · ' + error
  }
  if (fields.some(f => f.windowTitle) && fields.some(f => f.key === 'path') &&
      !binding(args.desktop) && [args.window_id,args.path,args.desktop===true].filter(Boolean).length!==1)
    return '请选择目标窗口、图片路径或整个桌面中的一项'
  if (needsControl(spec) && ![args.name,args.automation_id].some(v => binding(v) || typeof v === 'string' && v.trim()))
    return '请选择控件，或填写控件名称、控件 ID 中的至少一项'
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

let serial = 0
export function fields(step, spec, onChange, pickers={}) {
  const grid = h('div','mf-grid')
  const args = step.args ??= {}
  const props = properties(spec)
  const drafts = new Map(Object.entries(step.drafts ?? {}))
  let refreshWindow
  function changed() {
    if (drafts.size) step.drafts = Object.fromEntries(drafts)
    else delete step.drafts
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
  for (const {key,rule,required:mandatory,windowTitle,whole} of props) {
    let required = mandatory
    const name = title(spec,key,rule)
    const editor = spec.macro?.editors?.[key]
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
    const star = required ? h('span','mf-required','*') : null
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
    grid.append(field)
    let bound = !drafts.has(key) && binding(own(args,key))
    let fixed = bound ? undefined : own(args,key)
    let reference = bound ? args[key].$var : ''
    const choices = selectable(rule.enum) ? rule.enum : null
    const complex = !choices && !['string','number','integer','boolean'].includes(rule.type)
    const numeric = rule.type === 'number' || rule.type === 'integer'
    const long = rule.type === 'string' && (['content','old_text','new_text','command'].includes(key) ||
      (spec.group === 'uia' && key === 'value'))
    field.classList.toggle('mf-wide',whole || complex || long || photo || pickTitle || key === 'path')

    function put(value) {
      if (whole) {
        if (record(value)) step.args = value
      } else if (value === undefined) delete args[key]
      else Object.defineProperty(args,key,{value,enumerable:true,writable:true,configurable:true})
      if (key === 'mode') refreshWindow?.()
      changed()
    }

    function render() {
      row.replaceChildren()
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
      const check = (value,error='',reveal=true) => {
        const message = error || fieldProblem(spec,key,value,rule,required,windowTitle)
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
        for (const item of items) {
          const text = typeof item === 'boolean' ? (item ? '开启' : '关闭')
            : spec.group === 'external' ? String(item) : own(options,item) ?? String(item)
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
      } else {
        control.value = windowTitle ? initial?.$window ?? '' : drafts.get(key) ?? initial ?? ''
        // A number input silently clears overflow (e.g. 1e309) before oninput.
        if (numeric) control.inputMode = 'decimal'
        if (long) control.rows = 2
        const placeholder = windowTitle ? '输入完整窗口标题，运行时定位'
          : pickTitle ? '输入窗口标题，按原文传给插件'
          : key === 'path' && props.some(f => f.windowTitle) ? '图片绝对路径，与目标窗口二选一'
          : photo ? '粘贴图片的绝对路径'
          : required ? '填写'+name : '选填'
        control.placeholder = placeholder
        const pick = pickTitle ? pickers.pickWindow : photo ? pickers.pickImage : null
        if (pick && rule.type === 'string' && !control.disabled) {
          const button = h('button','mf-pick','选择')
          button.type = 'button'
          button.onclick = async () => {
            try {
              const result = await pick()
              if (!result || !control.isConnected) return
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
              if (!args.window_id?.$window) {
                const selectedTitle = await pickers.pickWindow()
                if (!selectedTitle || !control.isConnected) return
                control.value = selectedTitle
                control.dispatchEvent(new Event('input',{bubbles:true}))
              }
              const selected = await pickers.pickControl(args.window_id.$window,spec.rawName)
              if (!selected || !control.isConnected) return
              for (const key of controlKeys) {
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
      if (inputWindow(spec,key)) {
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
      if (control.tagName === 'SELECT') return
      control.oninput = () => {
        const text = control.value
        drafts.delete(key)
        let value
        if (bound) {
          reference = text.trim()
          value = {$var:reference}
        } else if (complex || numeric) {
          const parsed = text.trim() ? parseLiteral(text,numeric?'number':'json') : {value:whole ? {} : undefined}
          value = parsed.value
          if (parsed.error || whole && !record(value)) {
            drafts.set(key,text)
            check(undefined,parsed.error || '请输入有效的 JSON 对象')
            changed()
            return
          }
        } else if (windowTitle) value = text.trim() ? {$window:text} : undefined
        else value = text || required ? text : undefined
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
      row.firstElementChild.focus()
    }
    render()
  }
  return grid
}
