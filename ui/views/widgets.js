import {h} from '../dom.js'

const targets = new Set(['workbench.page','workbench.sidebar','workbench.panel'])
const object = v => v !== null && typeof v === 'object' && !Array.isArray(v)
const text = (v,max=60) => typeof v === 'string' && v.length<=max ? v.trim() : ''
const validId = id => typeof id === 'string' && /^[A-Za-z][A-Za-z0-9_-]{0,63}$/.test(id) &&
  id!=='constructor' && id!=='prototype'

function toolIndex(tools) {
  const result = new Map()
  for (const spec of tools) {
    if (spec?.group!=='external' || spec.blocked || spec.online===false || spec.enabled===false ||
        Object.hasOwn(spec,'flow') || spec.macro?.macroOnly===true || spec.macro?.trigger?.mode==='event' ||
        typeof spec.definition!=='string' || !spec.definition) continue
    const {plugin,server,rawName} = spec
    const key = JSON.stringify([plugin,server,rawName])
    result.set(key,result.has(key) ? null : spec)
  }
  return result
}

function projectBlock(plugin,block,index,tools) {
  if (block?.type==='text') {
    const value = text(block.text,2000)
    if (value) return {type:'text',text:value}
  }
  if (block?.type==='open' && validId(block.view))
    return {type:'open',view:block.view,title:text(block.title)}
  if (block?.type!=='tool' || typeof block.tool!=='string' || block.tool.length>256) return
  const tool = block.tool, split = tool.indexOf('/')
  if (split<=0) return
  const service = tool.slice(0,split), raw = tool.slice(split+1)
  if (!raw || raw!==raw.trim() || service!==service.trim()) return
  const server = service===plugin.name ? service : plugin.name+'/'+service
  const key = JSON.stringify([plugin.name,server,raw])
  const spec = plugin.bundled || plugin.policy==='deny' ? null : tools.get(key) ?? null
  return {type:'tool',block:index,tool,title:text(block.title)||text(spec?.title,120)||raw,spec}
}

export function workbenchViews(plugins,tools) {
  const result = [], index = toolIndex(tools)
  for (const p of plugins) {
    if (p?.enabled!==true || p.compatible===false || !object(p.views) ||
        typeof p.name!=='string' || !p.name) continue
    const local = new Map()
    for (const [id,v] of Object.entries(p.views)) {
      if (!validId(id) || !targets.has(v?.target) || !text(v.title) || !Array.isArray(v.blocks)) continue
      // Preserve the manifest offset even when an earlier block is ignored.
      const blocks = v.blocks.slice(0,32).map((b,i)=>projectBlock(p,b,i,index)).filter(Boolean)
      if (!blocks.length) continue
      local.set(id,{key:JSON.stringify([p.name,id]),plugin:p.name,displayName:text(p.displayName,200)||p.name,
        stamp:p.stamp,id,target:v.target,title:text(v.title),description:text(v.description,500),blocks})
      if (local.size===24) break
    }
    for (const view of local.values()) {
      for (const b of view.blocks) if (b.type==='open') {
        const dest = local.get(b.view)
        b.available = !!dest
        b.title ||= dest?.title || b.view
      }
      result.push(view)
    }
  }
  return result
}

function role(tag,name,...children) {
  const el = h(tag,'',...children)
  el.dataset.role = 'widget-'+name
  if (tag==='button') el.type = 'button'
  return el
}

function parseValue(value) {
  return JSON.parse(value,(_,v)=>{
    // Numbers are sent back through JSON. Don't silently change an oversized
    // integer or serialize an overflowing exponent as null.
    if (typeof v==='number' && (!Number.isFinite(v) || Number.isInteger(v) && !Number.isSafeInteger(v)))
      throw new RangeError()
    return v
  })
}

function inputField(key,rule,required) {
  const choices = Object.hasOwn(rule,'const') ? [rule.const] :
    Array.isArray(rule.enum) && rule.enum.length<=100 ? rule.enum :
    rule.type==='boolean' ? [true,false] : null
  const numeric = rule.type==='integer' || rule.type==='number'
  const input = h(choices?'select':numeric?'input':'textarea')
  input.dataset.field = key
  input.autocomplete = 'off'
  input.spellcheck = false
  if (choices) {
    input.append(new Option(required?'请选择':'不传入',''))
    choices.forEach((v,i)=>input.append(new Option(JSON.stringify(v),String(i))))
    const preset = choices.indexOf(rule.default)
    if (preset>=0 || required && choices.length===1) input.value = String(Math.max(0,preset))
  } else {
    input.placeholder = numeric ? (rule.type==='integer'?'输入整数':'输入数字') :
      rule.type==='string' ? '输入文本' : '输入 JSON'
    if (Object.hasOwn(rule,'default')) input.value = rule.type==='string' && typeof rule.default==='string'
      ? rule.default : JSON.stringify(rule.default)
  }
  const title = text(rule.title,100)
  const label = h('label','',h('span','',title && title!==key ? title+' · '+key : key,
    h('small','',required?'必填':'选填')),input)
  if (text(rule.description,500)) label.append(h('small','',text(rule.description,500)))
  function read() {
    const value = input.value
    const fail = message => { throw new Error('「'+key+'」'+message) }
    if (value==='') {
      if (required) fail('为必填项')
      return
    }
    let v
    if (choices) v = choices[Number(value)]
    else if (rule.type==='string') v = value
    else {
      try { v = parseValue(value) } catch (error) {
        if (error instanceof RangeError) fail('数字超出可精确处理的范围')
        fail(numeric?'请输入数字':'请输入有效的 JSON')
      }
    }
    if (numeric) {
      if (!Number.isFinite(v)) fail('请输入数字')
      if (rule.type==='integer' && !Number.isSafeInteger(v)) fail('请输入有效的整数')
      if (v<rule.minimum) fail('不能小于 '+rule.minimum)
      if (v>rule.maximum) fail('不能大于 '+rule.maximum)
      if (typeof rule.exclusiveMinimum==='number' && v<=rule.exclusiveMinimum) fail('必须大于 '+rule.exclusiveMinimum)
      if (typeof rule.exclusiveMaximum==='number' && v>=rule.exclusiveMaximum) fail('必须小于 '+rule.exclusiveMaximum)
    }
    if (rule.type==='object' && !object(v)) fail('请输入 JSON 对象')
    if (rule.type==='array' && !Array.isArray(v)) fail('请输入 JSON 数组')
    if (typeof v==='string') {
      const n = [...v].length
      if (n<rule.minLength) fail('至少需要 '+rule.minLength+' 个字符')
      if (n>rule.maxLength) fail('最多允许 '+rule.maxLength+' 个字符')
    }
    return v
  }
  return {key,label,input,read}
}

function toolInputs(section,schema) {
  const properties = object(schema?.properties) ? schema.properties : {}
  const entries = Object.entries(properties)
  const required = Array.isArray(schema?.required) ? schema.required : []
  // Complex schemas stay editable as one visible JSON object. Never silently
  // drop fields or send a plugin's view-provided argument map.
  const whole = entries.length>32 || required.some(k=>!Object.hasOwn(properties,k)) ||
    ['oneOf','anyOf','allOf','$ref','patternProperties'].some(k=>Object.hasOwn(schema??{},k)) ||
    !entries.length && schema?.additionalProperties!==false
  const fields = whole ? [inputField('参数',{type:'object',default:{}},true)] :
    entries.map(([key,rule])=>inputField(key,object(rule)?rule:{},required.includes(key)))
  for (const f of fields) section.append(f.label)
  if (whole) section.append(h('details','',h('summary','','查看参数格式'),h('pre','',JSON.stringify(schema,null,2))))
  return {
    disable:flag=>fields.forEach(f=>{ f.input.disabled = flag }),
    read:()=>whole ? fields[0].read() :
      Object.fromEntries(fields.map(f=>[f.key,f.read()]).filter(([,v])=>v!==undefined))
  }
}

const display = v => typeof v==='string' ? v : JSON.stringify(v)
function resultView(value) {
  const keys = object(value) ? Object.keys(value) : []
  if (keys.length===1 && typeof value.text==='string') return h('pre','',value.text||'（空文本）')
  const rows = keys.length===1 ? value[keys[0]] : value
  if (Array.isArray(rows) && !rows.length) return h('div','widget-text','没有结果')
  if (Array.isArray(rows) && rows.length && rows.every(object)) {
    const columns = [...new Set(rows.flatMap(Object.keys))]
    if (columns.length && columns.length<=12) {
      const table = h('table','',h('thead','',h('tr','',...columns.map(k=>h('th','',k)))))
      const body = h('tbody')
      for (const row of rows.slice(0,100)) body.append(h('tr','',...columns.map(k=>
        h('td','',Object.hasOwn(row,k)?display(row[k]):''))))
      table.append(body)
      if (rows.length<=100) return table
      return h('div','',table,h('details','',h('summary','','已显示前 100 行，查看完整 JSON'),
        h('pre','',JSON.stringify(value,null,2))))
    }
  }
  if (keys.length && keys.length<=32 && keys.every(k=>value[k]===null || typeof value[k]!=='object'))
    return h('dl','',...keys.flatMap(k=>[h('dt','',k),h('dd','',display(value[k]))]))
  return h('pre','',typeof value==='string'?value:JSON.stringify(value,null,2))
}

function toolBlock(view,b,execute) {
  const {spec} = b
  const identity = h('code','',h('bdi','',view.plugin),' · ',h('bdi','',b.tool))
  const section = role('section','tool',h('strong','',b.title),identity)
  section.dataset.tool = b.tool
  section.dataset.block = String(b.block)
  const status = role('div','status')
  status.setAttribute('role','status')
  function report(kind,message) {
    status.dataset.kind = kind
    status.textContent = message
  }
  if (!spec) {
    report('unavailable','工具不可用，请检查插件服务和授权。')
    section.append(status)
    return section
  }
  const description = text(spec.description,500)
  if (description && description!==spec.rawName) section.append(h('div','widget-text',description))
  const fields = toolInputs(section,spec.parameters)
  const run = role('button','run','运行')
  const result = role('div','result')
  section.append(h('div','widget-actions',run,status),result)
  run.onclick = async () => {
    if (run.disabled) return
    result.replaceChildren()
    try {
      const args = fields.read()
      run.disabled = true
      fields.disable(true)
      report('running','处理中…')
      const value = await execute({block:b.block,definition:spec.definition,args})
      result.append(resultView(value))
      report('success','已完成')
    } catch (error) {
      report('error',error.message || '执行失败')
    } finally {
      run.disabled = false
      fields.disable(false)
    }
  }
  return section
}

export function renderView(view,{open,execute}) {
  const root = h('div','view-widgets')
  root.dataset.plugin = view.plugin
  root.dataset.view = view.id
  if (view.description) root.append(h('div','widget-text',view.description))
  for (const b of view.blocks) {
    if (b.type==='text') root.append(h('div','widget-text',b.text))
    if (b.type==='tool') root.append(toolBlock(view,b,execute))
    if (b.type==='open') {
      const button = role('button','open',b.title)
      button.dataset.view = b.view
      button.disabled = !b.available
      if (b.available) button.onclick = () => open(b.view)
      root.append(button)
    }
  }
  return root
}
