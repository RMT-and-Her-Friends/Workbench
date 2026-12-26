// Standalone stdio client, independent of the workbench and the Rust MCP SDK.
import assert from 'node:assert/strict'
import {spawn} from 'node:child_process'
import {once} from 'node:events'
import {readFileSync} from 'node:fs'
import path from 'node:path'
import {createInterface} from 'node:readline'
import {fileURLToPath} from 'node:url'

const profile = process.argv.includes('--debug') ? 'debug' : 'release'
const windows = process.platform === 'win32'
const protocolVersion = '2025-11-25'
const packs = {
  basic: ['calculate','get_current_time','wait','repeat_count'],
  conversation: ['update_plan','ask_user'],
  files: ['list_directory','read_file','write_file','edit_file','search_files','view_image']
}
if (windows) {
  packs.desktop = ['list_windows','focus_window','capture_window','get_pixel_color','find_color']
  packs.input = ['list_windows','click_window','press_key','move_mouse','scroll_mouse','drag_mouse','key_chord','type_text','input_sequence']
  packs.vision = ['list_windows','find_image','find_images','find_color_pattern']
  packs.ocr = ['list_windows','list_ocr_languages','read_text','find_text']
  packs.terminal = ['run_command']
}

async function verify(pack, names) {
  const name = 'rmt-' + pack
  const output = process.env.RMT_WORKBENCH_EXE ? path.dirname(process.env.RMT_WORKBENCH_EXE)
    : fileURLToPath(new URL('../target/' + profile + '/',import.meta.url))
  const cwd = path.join(output,'plugins',name)
  const read = file => JSON.parse(readFileSync(path.join(cwd,file),'utf8'))
  const manifest = read('plugin.json')
  const config = read('mcp.json')
  const schema = 'https://agent-plugins.org/schemas/1.1.0/'
  assert.equal(manifest.$schema,schema+'plugin.schema.json')
  assert.equal(manifest.name,name)
  const command = './bin/'+name+(windows ? '.exe' : '')
  assert.deepEqual(config,{$schema:schema+'mcp.schema.json',mcpServers:{[pack]:{type:'stdio',command}}})
  const exe = path.join(cwd,config.mcpServers[pack].command)
  const env = {...process.env}
  delete env.RMT_INPUT_CONFIG
  const child = spawn(exe, [], {cwd,env, windowsHide:true, stdio:['pipe','pipe','inherit'], timeout:8000})
  await once(child,'spawn')
  const closed = once(child,'close')
  const lines = createInterface({input:child.stdout, crlfDelay:Infinity})[Symbol.asyncIterator]()
  let sequence = 0
  let cancelled
  function send(method,params,id) {
    child.stdin.write(JSON.stringify({jsonrpc:'2.0',id,method,params}) + '\n')
    return id
  }
  async function receive(id) {
    for (;;) {
      const line = await lines.next()
      assert(!line.done, name + ' exited or timed out awaiting response ' + id)
      const msg = JSON.parse(line.value)
      assert.equal(msg.jsonrpc,'2.0')
      if (msg.id === undefined && msg.method?.startsWith('notifications/')) continue
      if (msg.id===cancelled && (msg.result?.isError || msg.error)) continue
      assert.equal(msg.id,id)
      assert(!msg.error,JSON.stringify(msg.error))
      assert(msg.result && typeof msg.result === 'object')
      return msg.result
    }
  }
  const request = (method,params) => receive(send(method,params,++sequence))
  async function call(tool,args,invalid=false) {
    const result = await request('tools/call',{name:tool,arguments:args})
    assert.equal(result.isError ?? false, invalid, JSON.stringify(result))
    assert.equal(result.content[0].type,'text')
    assert(result.content[0].text.length > 0)
    if (invalid) return
    assert.deepEqual(JSON.parse(result.content[0].text),result.structuredContent)
    return result.structuredContent
  }
  try {
    const info = await request('initialize',{
      protocolVersion, capabilities:{}, clientInfo:{name:'node-interop',version:'1.0.0'}
    })
    assert.equal(info.protocolVersion,protocolVersion)
    assert.equal(info.serverInfo.name,name)
    assert(info.capabilities.tools)
    send('notifications/initialized')
    const {tools} = await request('tools/list',{})
    assert.deepEqual(tools.map(t=>t.name).sort(), [...names].sort())
    for (const tool of tools) {
      assert.equal(tool.inputSchema.type,'object')
      assert.equal(tool.inputSchema.additionalProperties,false)
      assert(tool.description)
      if (pack==='input' && tool.name!=='list_windows') {
        assert.equal(tool.annotations.readOnlyHint,false)
        const {mode,backend}=tool.inputSchema.properties
        assert.equal(mode.default,'foreground')
        if (tool.name==='key_chord') assert.deepEqual(mode.enum,['foreground'])
        assert.equal(backend.default,'auto')
        assert.ok(backend.enum.includes('sendinput'))
        assert.equal(backend.enum.includes('window_message'),tool.name!=='key_chord')
        assert.equal(backend.enum.includes('windows_event'),tool.name!=='type_text')
        assert.ok(!backend.enum.includes('ahi') && !backend.enum.includes('viiper'))
      }
    }

    if (pack === 'basic') {
      const repeat = tools.find(t=>t.name==='repeat_count')
      assert.equal(repeat.title,'次数循环')
      assert.equal(repeat.annotations.readOnlyHint,true)
      assert.equal(repeat.inputSchema.properties.count.default,3)
      assert.deepEqual(repeat.inputSchema.required,['_flow'])
      const macro = manifest.extensions['local.rmt.workbench']
      assert.deepEqual(macro.flows['basic/repeat_count'],{branches:{body:'重复执行'},icon:'branch'})
      assert(!Object.hasOwn(macro.tools,'basic/repeat_count'))
      let flow = {state:null,previous:null,result:null}
      await call('repeat_count',{count:2},true)
      await call('repeat_count',{count:0,_flow:flow},true)
      for (let i=1;i<=2;i++) {
        const step = await call('repeat_count',{count:2,_flow:flow})
        assert.deepEqual(step,{op:'run',branch:'body',value:i,state:i})
        flow = {state:step.state,previous:step.branch,result:{round:i}}
      }
      assert.deepEqual(await call('repeat_count',{count:2,_flow:flow}),{op:'done',value:2})
      await call('calculate',{expression:'1/0'},true)
      const requestId = send('tools/call',{name:'wait',arguments:{milliseconds:10000}},++sequence)
      await request('ping')
      send('notifications/cancelled',{requestId,reason:'interop check'})
      // A cancelled request may have no response. Verify that the same
      // connection remains usable and exits before the 10 second wait.
      cancelled=requestId
      assert.deepEqual(await call('calculate',{expression:'(2+3)*4'}),{value:20})
    } else if (pack === 'conversation') {
      const plan = {steps:[{text:'检查结果',status:'in_progress'}]}
      const question = {question:'输出格式？',options:['文本','表格']}
      assert.deepEqual(await call('update_plan',plan),plan)
      assert.deepEqual(await call('ask_user',question),question)
      await call('ask_user',{...question,choice:'文本'},true)
    } else if (pack === 'files') {
      const result = await call('read_file',{path:fileURLToPath(import.meta.url)})
      assert.match(result.text,/^\/\/ Standalone stdio client/)
    } else {
      // Missing required fields fail validation before any desktop or shell operation.
      const probe = {desktop:'get_pixel_color',terminal:'run_command',input:'input_sequence',vision:'find_image',ocr:'read_text'}
      await call(probe[pack],{},true)
      if (pack==='ocr') assert.ok(Array.isArray((await call('list_ocr_languages',{})).languages))
    }
    child.stdin.end()
    assert.deepEqual(await closed,[0,null],name + ' must exit cleanly on EOF')
    console.log(name + ' OK (' + tools.length + ' tools)')
  } finally {
    if (child.exitCode === null && child.signalCode === null) child.kill()
  }
}

for (const [pack,names] of Object.entries(packs)) await verify(pack,names)
