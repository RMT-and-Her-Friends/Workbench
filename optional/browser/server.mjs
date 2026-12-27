import {createInterface} from 'node:readline'
import manifest from './plugin.json' with {type:'json'}
import {BrowserSession, webUrl} from './browser.mjs'
import {BrowserRecords} from './records.mjs'
import {RuntimeError} from './runtime.mjs'

const str = (title, maxLength, minLength = 1) => ({type:'string', title, minLength, maxLength})
const int = (title, minimum, maximum) => ({type:'integer', title, minimum, maximum})
const choice = (title, ...values) => ({type:'string', title, enum:values, default:values[0]})
const tab_id = str('标签页编号（省略使用当前页）', 32)
const target = {
  tab_id, selector:str('元素选择器', 1024), by:choice('定位方式', 'css', 'xpath')
}
// These properties also populate the macro editor's variable field picker.
const string = {type:'string'}, integer = {type:'integer'}, bool = {type:'boolean'}
const object = properties => ({type:'object', properties})
const list = properties => ({type:'array', items:object(properties)})
const tab = {tab_id:string}, page = {...tab, url:string, title:string}
const item = {tag:string, text:string, visible:bool, x:integer, y:integer, width:integer, height:integer, href:string}
const picked = {...item, selector:{type:['string','null']}}
const outputs = {
  browser_open:{...page, engine:string, mode:string, status:{type:['integer','null']}},
  browser_tabs:{current:{type:['string','null']}, tabs:list(page)},
  browser_switch:page,
  browser_close:{...tab, closed:bool},
  browser_pick:{...tab, found:bool, ...picked, count:integer, truncated:bool, items:list(picked)},
  browser_find:{...tab, found:bool, count:integer, element:object(item)},
  browser_click:{...tab, done:bool},
  browser_fill:{...tab, done:bool},
  browser_wait:{...tab, matched:bool, state:string},
  browser_extract:{...tab, count:integer, truncated:bool, items:list(item)}
}
function tool(name, title, description, readOnly, properties, required = []) {
  return {
    name, title, description,
    annotations:{readOnlyHint:readOnly, destructiveHint:!readOnly, openWorldHint:true},
    inputSchema:{type:'object', additionalProperties:false, properties, required},
    outputSchema:object(outputs[name])
  }
}
const tools = [
  tool('browser_open', '打开网页', '在独立会话打开网页，指定标签编号可复用。默认后台运行，auto 自动选择已安装的原生浏览器，moli 需另装。后续打开省略引擎和显示方式即可沿用。将访问网络并运行网页内容。', false,
    {url:str('HTTP 或 HTTPS 完整网址', 4096), tab_id:str('复用已有标签页（省略则新建）', 32),
      engine:{type:'string',title:'浏览器（auto 自动选择原生浏览器）',enum:['auto','moli','msedge','chrome','chromium']},
      mode:{type:'string',title:'显示方式（headless 后台，headed 显示窗口）',enum:['headless','headed']}}, ['url']),
  tool('browser_tabs', '列出网页标签', '列出本会话标签页编号、标题和网址，内容可能敏感。', true, {}),
  tool('browser_switch', '切换网页标签', '指定本会话中后续操作的默认标签页。', false,
    {tab_id:str('标签页编号', 32)}, ['tab_id']),
  tool('browser_close', '关闭网页标签', '关闭本会话指定标签页，未保存的输入将丢失。', false, {tab_id}),
  tool('browser_pick', '拾取网页元素', '按网页视口坐标拾取可复用的 CSS 选择器。省略两个坐标可列出可见的常用交互元素。', true,
    {tab_id, x:int('视口横坐标', 0, 1279), y:int('视口纵坐标', 0, 719)}),
  tool('browser_find', '查找网页元素', '返回匹配数量、是否存在以及唯一元素的文字和位置。网页内容可能敏感。', true, target, ['selector']),
  tool('browser_click', '点击网页元素', '点击唯一匹配的可操作元素，可能提交表单或触发外部操作。', false,
    {...target, action:choice('点击方式', 'click', 'double', 'right')}, ['selector']),
  tool('browser_fill', '填写网页输入框', '替换唯一匹配的输入框内容，空字符串清空。网页可能立即发送输入，请勿填写凭据。', false,
    {...target, text:str('输入文字', 4096, 0)}, ['selector','text']),
  tool('browser_wait', '等待网页元素', '等待唯一元素达到指定状态。可按包含的文字进一步筛选，超时返回工具错误。', true,
    {...target, state:choice('等待状态', 'visible', 'hidden', 'attached', 'detached'),
      text:str('包含文字', 512), timeout_ms:{...int('超时毫秒', 1, 20000), default:5000}}, ['selector']),
  tool('browser_extract', '提取网页元素', '按文档顺序提取匹配项的文字、标签、网页链接和位置，不读取输入值。结果可能敏感。', true,
    {...target, limit:{...int('最多返回条数', 1, 64), default:20}}, ['selector'])
]

// Validate again at the stdio boundary, including calls from non-Workbench clients.
function validate(name, args) {
  const schema = tools.find(t => t.name === name)?.inputSchema
  if (!schema || !args || typeof args !== 'object' || Array.isArray(args) ||
      schema.required.some(k => !Object.hasOwn(args, k))) throw new RuntimeError('arguments_invalid')
  for (const [key, value] of Object.entries(args)) {
    if (!Object.hasOwn(schema.properties, key)) throw new RuntimeError('arguments_invalid')
    const p = schema.properties[key]
    const ok = p.type === 'integer'
      ? Number.isInteger(value) && value >= p.minimum && value <= p.maximum
      : typeof value === 'string' && (p.enum ? p.enum.includes(value)
        : value.length >= p.minLength && value.length <= p.maxLength && !value.includes('\0'))
    if (!ok) throw new RuntimeError('arguments_invalid')
  }
  if (name === 'browser_open') webUrl(args.url)
  if ((args.x === undefined) !== (args.y === undefined)) throw new RuntimeError('coordinates_invalid')
  if (args.selector !== undefined && (!args.selector.trim() || args.selector.includes('>>')))
    throw new RuntimeError('selector_invalid')
}

const previewURI = 'rmt://session/preview'
const levels = ['debug','info','notice','warning','error','critical','alert','emergency']
let level = 1, reading = false
const records = new BrowserRecords(params => {
  if (!stopping && levels.indexOf(params.level) >= level)
    process.stdout.write(JSON.stringify({jsonrpc:'2.0', method:'notifications/message', params}) + '\n')
})
const session = new BrowserSession(records)

// Local, on-demand view of the current tab. This is never a model tool.
async function preview(id, uri) {
  if (uri !== previewURI || reading) return send(id, undefined, {code:-32002,message:'Preview unavailable'})
  reading = true
  try {
    const blob = await session.preview()
    send(id, {contents:[{uri, mimeType:'image/png', blob}]})
  } catch {
    send(id, undefined, {code:-32002,message:'Preview unavailable'})
  } finally { reading = false }
}
const lines = createInterface({input:process.stdin})
let active, stopping = false
function send(id, result, error) {
  if (!stopping) process.stdout.write(JSON.stringify({jsonrpc:'2.0', id, result, error}) + '\n')
}
function failure(error) {
  if (!(error instanceof RuntimeError)) error = new RuntimeError('page_failed')
  const _meta = {'local.rmt/errorHint':error.key}
  if (error.timeout) _meta['local.rmt/errorCode'] = 'timeout'
  return {isError:true, content:[{type:'text', text:error.message}], _meta}
}
async function call(id, params) {
  if (active) {
    const error = new RuntimeError('busy')
    await records.failure(error, undefined, params?.name)
    return send(id, failure(error))
  }
  records.start(params?.name)
  const job = active = {id}
  // Even a hung page script must not keep the browser alive beyond the host deadline.
  const timer = setTimeout(() => { job.expired = true; session.close() }, 26000)
  let result, problem, targetPage
  try {
    const args = params?.arguments ?? {}
    validate(params?.name, args)
    if (params.name !== 'browser_tabs' && (params.name !== 'browser_open' || args.tab_id))
      targetPage = session.page(args.tab_id)
    const value = await session.execute(params.name, args)
    const text = JSON.stringify(value)
    if (Buffer.byteLength(text) > 192 * 1024) throw new RuntimeError('result_large')
    result = {content:[{type:'text', text}], structuredContent:value}
  } catch (error) {
    // Raw browser errors can contain the URL, typed text and private filesystem paths.
    problem = error instanceof RuntimeError ? error : new RuntimeError('page_failed')
  } finally {
    clearTimeout(timer)
    if (job.cancelled || job.expired) await session.close()
    if (job.expired) problem = new RuntimeError('session_timeout', true)
    if (problem && !job.cancelled) await records.failure(problem, targetPage)
    records.finish()
    active = undefined
  }
  if (!job.cancelled) send(id, problem ? failure(problem) : result)
}
lines.on('line', line => {
  let request
  try { request = JSON.parse(line) } catch { return send(null, undefined, {code:-32700,message:'Parse error'}) }
  if (!request || request.jsonrpc !== '2.0' || typeof request.method !== 'string')
    return send(null, undefined, {code:-32600,message:'Invalid Request'})
  const {id, method, params} = request
  if (id === undefined) {
    if (method === 'notifications/cancelled' && active && active.id === params?.requestId) {
      active.cancelled = true
      session.close()
    }
    return
  }
  switch (method) {
    case 'initialize': return send(id, {
      protocolVersion:'2025-11-25', capabilities:{tools:{},logging:{},resources:{}}, serverInfo:{name:manifest.name,version:manifest.version}
    })
    case 'ping': return send(id, {})
    case 'resources/list': return send(id, {resources:[{uri:previewURI,name:'当前页面',mimeType:'image/png'}]})
    case 'resources/read': return void preview(id, params?.uri)
    case 'logging/setLevel':
      if (!levels.includes(params?.level)) return send(id, undefined, {code:-32602,message:'Invalid level'})
      level = levels.indexOf(params.level)
      return send(id, {})
    case 'tools/list': return send(id, {tools})
    case 'tools/call': return void call(id, params)
    default: send(id, undefined, {code:-32601,message:'Method not found'})
  }
})
function shutdown() {
  if (stopping) return
  stopping = true
  if (active) active.cancelled = true
  lines.close()
  process.stdin.destroy()
  records.close()
  session.close()
}
lines.on('close', shutdown)
process.stdout.on('error', shutdown)
process.stdin.on('error', shutdown)
for (const name of ['SIGINT', 'SIGTERM', 'SIGHUP']) process.once(name, shutdown)
