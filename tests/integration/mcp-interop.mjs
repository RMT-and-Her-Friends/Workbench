// Standalone stdio client, independent of the workbench and the Rust MCP SDK.
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {spawn} from 'node:child_process'
import {once} from 'node:events'
import {mkdtempSync,readFileSync,realpathSync,rmSync} from 'node:fs'
import {tmpdir} from 'node:os'
import path from 'node:path'
import {createInterface} from 'node:readline'
import {fileURLToPath} from 'node:url'

const profile = process.argv.includes('--debug') ? 'debug' : 'release'
const windows = process.platform === 'win32'
const protocolVersion = '2025-11-25'
const packs = {
  basic: ['calculate','get_current_time','wait','random_integer','random_wait','repeat_count','wait_condition','while_condition',
    'calculate_expression','timestamp_to_date','date_to_timestamp','format_date','add_time','time_difference',
    'wait_duration','wait_until'],
  data: ['text_split','text_to_number','text_extract','text_replace','text_join','text_transform','array_edit','array_get',
    'array_find','array_count','json_parse','json_stringify','for_each'],
  conversation: ['update_plan','ask_user'],
  http:['http_request'],
  files: ['list_directory','read_file','write_file','edit_file','search_files','view_image',
    'file_info','append_file','create_directory','copy_path','move_path','archive_files','recycle_path']
}
if (windows) {
  packs.desktop = ['list_windows','focus_window','capture_window','get_pixel_color','find_color',
    'window_exists','get_window_info','move_window','resize_window','minimize_window','maximize_window',
    'restore_window','set_window_topmost','close_window','clipboard_has_text','read_clipboard','write_clipboard','clear_clipboard']
  packs.input = ['list_windows','click_window','press_key','move_mouse','scroll_mouse','drag_mouse','key_chord','type_text','input_sequence','screen_mouse','input_track','screen_track']
  packs.vision = ['list_windows','find_image','find_images','find_color_pattern','find_scaled_image']
  packs.ocr = ['list_windows','list_ocr_languages','read_text','find_text']
  packs.uia = ['list_windows','list_controls','find_control','invoke_control','set_control_value','read_control','set_control_state']
  packs.terminal = ['run_command','run_program','list_processes','process_exists','close_process']
  packs.desktop.push('export_screenshot')
  packs.input.push('key_state')
  packs.vision.push('find_combination')
  packs.interaction=['request_input','show_notification']
}

// 多个服务可公开同一动作，宏工作区只展示一次。
const all = [...new Set(Object.values(packs).flat())].sort()
const flows = new Set(['repeat_count','wait_condition','while_condition','for_each','wait_duration','wait_until'])
const nonMacro = new Set([...packs.conversation,'view_image','run_command','list_windows','list_ocr_languages'])
export const macroActions = all.filter(name=>!nonMacro.has(name))

// Check both sides against the real MCP catalog. These are the exact changes
// from 7e5df04 and the earlier title-only desktop probe.
function verifySavedMacro(server,tool,saved) {
  const {name,title,description,inputSchema,outputSchema,annotations}=tool
  const reviewed={files:['read_file','write_file','edit_file','list_directory','search_files'],
    uia:packs.uia?.filter(name=>name!=='list_windows'),desktop:['window_exists']}
  assert.equal(!!saved,reviewed[server]?.includes(name)??false,name)
  if(!saved)return
  const ordered=(_,v)=>v&&typeof v==='object'&&!Array.isArray(v)
    ?Object.fromEntries(Object.keys(v).sort().map(k=>[k,v[k]])):v
  const digest=value=>createHash('sha256').update(JSON.stringify(value,ordered)).digest('hex')
  const current={name,rawName:name,server,plugin:'rmt-'+server,group:server,policyKey:digest([server,name]),
    title,description,parameters:inputSchema,outputSchema,approval:true,readOnly:annotations.readOnlyHint,
    localOnly:!annotations.openWorldHint,confirm:['list_directory','read_file'].includes(name)?'chat':'once'}
  assert.equal(saved.current,digest(current),name)
  assert.equal(saved.destructive,annotations.destructiveHint,name)
  const old=structuredClone(current)
  if(server==='desktop'){
    assert.deepEqual(saved.previousFields,['title'])
    old.description='查询可操作窗口中是否有完整标题相同的窗口。包括最小化窗口，同名窗口存在一个即满足。只返回判断结果。'
    old.parameters.properties={title:old.parameters.properties.title}
    old.parameters.required=['title']
    delete old.parameters.minProperties
  }else if(server==='uia'){
    if(name!=='list_controls'){
      assert.equal(old.parameters.properties.ancestors.type,'array')
      delete old.parameters.properties.ancestors
      assert.deepEqual([...saved.previousFields].sort(),Object.keys(old.parameters.properties).sort())
    }
    if(name==='find_control')assert.deepEqual(saved.additionalPrevious,[digest(old)])
    if(name==='list_controls'||name==='find_control'){
      const props=old.outputSchema.properties
      const fields=name==='list_controls'?props.controls.items.properties:props
      for(const key of ['can_toggle','can_select','toggle_state'])delete fields[key]
    }
  }else{
    old.outputSchema=null
    for(const [key,field] of Object.entries(old.parameters.properties)){
      delete field.title
      if(key==='content'||key==='new_text'){
        assert.ok(old.parameters.required.includes(key))
        assert.equal(field.default,'')
        delete field.default
      }
    }
    if(name==='list_directory')
      old.description='经用户批准，列出指定本机绝对路径下的普通文件和子目录名称。仅当前层，最多 100 项，跳过敏感名称和链接。'
  }
  assert.equal(saved.previous,digest(old),name)
}

function verifyManifest(pack, macro) {
  const keys = names => names.map(name=>pack+'/'+name).sort()
  const actions = packs[pack].filter(name=>!nonMacro.has(name) && !flows.has(name))
  assert.deepEqual(Object.keys(macro?.tools ?? {}).sort(),keys(actions),pack+' macro actions')
  assert.deepEqual(Object.keys(macro?.flows ?? {}).sort(),keys(packs[pack].filter(name=>flows.has(name))),pack+' flows')
  for (const key of keys(actions)) assert.equal(macro.tools[key].macro,true,key)
}

async function verifyTimeAndVariables(tools, macro, call) {
  assert.equal(macro.tools['basic/calculate_expression'].editors.variables,'bindings')
  const calc = tools.find(t=>t.name==='calculate_expression')
  assert.equal(calc.inputSchema.properties.variables.additionalProperties.type,'number')
  assert.deepEqual(await call('calculate_expression',{expression:'单价 * n - 1',variables:{单价:2.5,n:4}}),{value:9})
  await call('calculate_expression',{expression:'x',variables:{x:'2+3'}},true)
  await call('calculate_expression',{expression:'x()',variables:{x:2}},true)
  await call('calculate',{expression:'x',variables:{x:2}},true)

  const epoch = await call('timestamp_to_date',{timestamp:0,unit:'seconds',offset_minutes:480})
  assert.deepEqual(epoch,{date:'1970-01-01 08:00:00'})
  const before = await call('add_time',{...epoch,amount:-1,unit:'milliseconds'})
  assert.deepEqual(before,{date:'1970-01-01 07:59:59.999'})
  assert.deepEqual(await call('date_to_timestamp',{...before,offset_minutes:480}),{timestamp:-1})
  assert.deepEqual(await call('time_difference',{start:before.date,end:epoch.date}),{value:0.001})
  assert.deepEqual(await call('format_date',{...before,format:'%H时%M分%S.%3f秒'}),{text:'07时59分59.999秒'})
  await call('date_to_timestamp',{date:'2023-02-29'},true)
  await call('timestamp_to_date',{timestamp:0,offset_minutes:841},true)
  await call('wait',{milliseconds:10001},true)
  for (const name of ['wait_duration','wait_until']) {
    assert.deepEqual(macro.flows['basic/'+name].branches,{body:'等待后执行'})
    const params = name==='wait_duration' ? {amount:2,unit:'days'} : epoch
    const initial = {state:null,previous:null,result:null}
    const invoke = _flow => call(name,{...params,_flow})
    await call(name,params,true)
    let step = await invoke(initial)
    if (name==='wait_duration') {
      assert.equal(step.op,'wait')
      assert.equal(step.milliseconds,172800000)
      step = await invoke({...initial,state:step.state})
    }
    assert.equal(step.op,'run')
    assert.equal(step.branch,'body')
    assert.deepEqual(await invoke({...initial,state:step.state,previous:step.branch}),{op:'done'})
  }
}

async function verifyFiles(macro, call) {
  assert.deepEqual(macro.tools['files/file_info'].condition,{field:'exists',equals:true})
  const root = mkdtempSync(path.join(realpathSync.native(tmpdir()),'rmt-interop-'))
  try {
    const folder = path.join(root,'临时目录')
    const file = path.join(folder,'笔记.txt')
    const copy = path.join(root,'副本.txt')
    const moved = path.join(root,'已移动.txt')
    const missing = {exists:false,kind:'missing',bytes:0}
    const info = path => call('file_info',{path})
    assert.deepEqual(await info(folder),missing)
    assert.deepEqual(await call('create_directory',{path:folder}),{created:true})
    assert.deepEqual(await info(folder),{exists:true,kind:'directory',bytes:0})
    await call('create_directory',{path:folder},true)
    await call('append_file',{path:file,content:'x'},true)
    const content = '首行\r\n', suffix = '下一行🐰'
    const bytes = Buffer.byteLength(content+suffix)
    assert.deepEqual(await call('write_file',{path:file,content}),{created:true,bytes:Buffer.byteLength(content)})
    assert.deepEqual(await call('append_file',{path:file,content:suffix}),{appended:Buffer.byteLength(suffix),bytes})
    assert.deepEqual(await info(file),{exists:true,kind:'file',bytes})
    assert.deepEqual(await call('copy_path',{path:file,destination:copy}),{destination:copy,files:1,bytes})
    await call('move_path',{path:file,destination:copy},true)
    assert.deepEqual(await call('move_path',{path:copy,destination:moved}),{destination:moved,files:1,bytes})
    assert.deepEqual(await info(copy),missing)
    assert.deepEqual(await call('read_file',{path:moved}),{text:content+suffix})
    assert.equal(readFileSync(file,'utf8'),content+suffix)
    assert.equal(readFileSync(moved,'utf8'),content+suffix)

    const destination=path.join(root,'归档目录')
    const archived=path.join(destination,path.basename(file))
    const archive=(invalid=false)=>call('archive_files',{path:folder,destination},invalid)
    await archive(true)
    await call('create_directory',{path:destination})
    assert.deepEqual(await archive(),{moved:1,bytes})
    assert.deepEqual(await info(file),missing)
    assert.deepEqual(await archive(),{moved:0,bytes:0})
    await call('write_file',{path:file,content:'同名新文件'})
    await archive(true)
    assert.equal(readFileSync(file,'utf8'),'同名新文件')
    assert.equal(readFileSync(archived,'utf8'),content+suffix)
  } finally {
    rmSync(root,{recursive:true,force:true})
  }
}

async function verifyData(tools, macro, call) {
  assert.deepEqual(macro.flows,{'data/for_each':{branches:{body:'循环体'},icon:'branch',loop:true,each:true}})
  assert.deepEqual(Object.keys(macro.tools).sort(),packs.data.filter(n=>n!=='for_each').map(n=>'data/'+n).sort())
  for (const tool of tools) {
    assert.equal(tool.annotations.readOnlyHint,true)
    assert.equal(tool.outputSchema.type,'object')
    assert.equal(tool.outputSchema.additionalProperties,false)
    assert.deepEqual([...tool.outputSchema.required].sort(),Object.keys(tool.outputSchema.properties).sort())
    if (tool.name==='for_each') {
      assert.deepEqual(tool.inputSchema.required,['items','_flow'])
      assert.equal(tool.outputSchema.properties.op.const,'each')
    } else {
      const hint = macro.tools['data/'+tool.name]
      assert.equal(hint.macro,true)
      assert.equal(hint.category,tool.name.startsWith('text_') ? '文本处理' : '数组与 JSON')
    }
  }
  assert.deepEqual(macro.tools['data/array_find'].condition,{field:'found',equals:true})
  assert.equal(macro.tools['data/text_split'].editors.text,'multiline')

  const trimmed = await call('text_transform',{text:'  甲12，乙03  '})
  assert.deepEqual(trimmed,{text:'甲12，乙03',count:7})
  const replaced = await call('text_replace',{text:trimmed.text,search:'，',replacement:','})
  const split = await call('text_split',replaced)
  assert.deepEqual(split,{items:['甲12','乙03'],count:2})
  const joined = await call('text_join',{items:split.items,separator:' / '})
  assert.deepEqual(joined,{text:'甲12 / 乙03'})
  assert.deepEqual(await call('text_to_number',{text:' -003.50 '}),{value:-3.5})
  await call('text_to_number',{text:'3ms'},true)
  const digits = await call('text_extract',joined)
  assert.deepEqual(digits,{items:['12','03'],count:2})
  const edited = await call('array_edit',{items:digits.items,operation:'插入',index:2,value:12})
  assert.deepEqual(edited,{items:['12',12,'03'],count:3})
  const {items} = edited
  assert.deepEqual(await call('array_count',{items}),{count:3})
  const found = await call('array_find',{items,value:12})
  assert.deepEqual(found,{found:true,index:2,count:3})
  assert.deepEqual(await call('array_get',{items,index:found.index}),{value:12,index:2,count:3})
  assert.deepEqual(await call('array_find',{items,value:3}),{found:false,index:0,count:3})

  const value = [...items,null,true,{label:'🐰',nested:[1,false]}]
  const encoded = await call('json_stringify',{value,pretty:true})
  assert.deepEqual(JSON.parse(encoded.text),value)
  const parsed = await call('json_parse',encoded)
  assert.deepEqual(parsed,{value})
  const _flow = {state:null,previous:null,result:null}
  for (const items of [parsed.value,[]]) {
    assert.deepEqual(await call('for_each',{items,_flow}),{op:'each',branch:'body',items})
  }
  await call('for_each',{items},true)
  await call('for_each',{items,_flow:{..._flow,previous:'body'}},true)
  await call('array_get',{items,index:0},true)
  await call('array_edit',{items,operation:'追加'},true)
  await call('text_extract',{text:'abc',mode:'正则',pattern:'['},true)
  await call('json_parse',{text:'['.repeat(127)+'0'+']'.repeat(127)},true)
  await call('json_parse',{text:'[1,'},true)
  await call('json_parse',{text:'9007199254740993'},true)
  assert.deepEqual(await call('json_parse',{text:'"9007199254740993"'}),{value:'9007199254740993'})
}

export async function verifyPack(pack) {
  const names = packs[pack]
  const name = 'rmt-' + pack
  const output = process.env.RMT_WORKBENCH_EXE ? path.dirname(process.env.RMT_WORKBENCH_EXE)
    : fileURLToPath(new URL('../../target/' + profile + '/',import.meta.url))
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
    if (invalid) {
      assert.equal(result._meta?.['local.rmt/errorCode'],'execution_error',tool)
      return
    }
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
    const settings = manifest.extensions?.['local.rmt.workbench']
    const macro = {tools:settings?.toolMetadata?.['local.rmt.actions.v1'],flows:settings?.toolMetadata?.['local.rmt.flows.v1']}
    const saved=JSON.parse(readFileSync(new URL('../../packs/macro-service/saved-definitions.json',import.meta.url),'utf8'))
    for(const id of Object.keys(macro.flows??{}))assert.deepEqual(settings.toolAudiences[id],['automation','recording'])
    verifyManifest(pack,macro)
    const bundled=JSON.parse(readFileSync(new URL('../../packs/bundled.json',import.meta.url),'utf8'))
    const policies=JSON.parse(readFileSync(new URL('../../crates/tool-contract/src/policy.json',import.meta.url)))
    const policy=policies.find(p=>p.name===name)
    assert.ok(policy,name)
    assert.equal(manifest.displayName,bundled.find(p=>p.name===name).displayName)
    for(const key of Object.keys(policy.tools??{}))assert.ok(names.includes(key),name+' unknown host policy '+key)
    for (const tool of tools) {
      const {readOnlyHint,destructiveHint,openWorldHint}=tool.annotations
      for(const flag of [readOnlyHint,destructiveHint,openWorldHint])assert.equal(typeof flag,'boolean',tool.name)
      const rule=policy.tools?.[tool.name]
      verifySavedMacro(pack,tool,saved[pack+'/'+tool.name])
      if(rule?.auto||['view_image','capture_window','read_clipboard','list_processes','read_text','find_text','list_controls','find_control','read_control'].includes(tool.name))assert.deepEqual([readOnlyHint,destructiveHint,openWorldHint],[true,false,false],tool.name)
      assert.equal(openWorldHint,['run_command','run_program','http_request'].includes(tool.name),tool.name)
      assert.equal(destructiveHint,!readOnlyHint&&!['write_file','create_directory','copy_path'].includes(tool.name),tool.name)
      assert.equal(tool.inputSchema.type,'object')
      assert.equal(tool.inputSchema.additionalProperties,false)
      assert(tool.description)
      assert.equal(tool.inputSchema.required?.includes('_flow') ?? false,flows.has(tool.name),tool.name)
      if (pack==='basic') assert.equal(tool.annotations.readOnlyHint,true)
      if(pack==='http'){
        assert.equal(tool.annotations.readOnlyHint,false)
        assert.equal(tool.annotations.openWorldHint,true)
      }
      if(pack==='interaction'){
        assert.deepEqual(settings.toolAudiences[pack+'/'+tool.name],['automation','recording','monitor'])
        assert.equal(tool.annotations.readOnlyHint,false)
      }
      if(pack==='terminal'&&['close_process','process_exists','list_processes'].includes(tool.name)){
        assert.equal(tool.annotations.readOnlyHint,tool.name!=='close_process')
        if(tool.name==='process_exists')assert.deepEqual(macro.tools['terminal/process_exists'].condition,{field:'exists',equals:true})
      }
      if(tool.name==='find_combination'){
        assert.equal(tool.annotations.readOnlyHint,true)
        assert.equal(macro.tools['vision/find_combination'].editors.targets,'rows')
        assert.deepEqual(macro.tools['vision/find_combination'].condition,{field:'found',equals:true})
      }
      if (pack==='files') {
        const changes = ['write_file','edit_file','append_file','create_directory','copy_path','move_path','archive_files','recycle_path']
        assert.equal(tool.annotations.readOnlyHint,!changes.includes(tool.name),tool.name)
        if (tool.name!=='view_image') assert.equal(tool.outputSchema.type,'object')
        if(tool.name==='archive_files'){
          assert.deepEqual(settings.toolAudiences['files/archive_files'],['automation'])
          assert.deepEqual(macro.tools['files/archive_files'].fieldOrder,['path','destination'])
          assert.deepEqual(tool.inputSchema.required,['path','destination'])
          assert.deepEqual([...tool.outputSchema.required].sort(),['bytes','moved'])
          for(const key of ['bytes','moved'])assert.equal(tool.outputSchema.properties[key].type,'integer')
        }
      }
      if (pack==='desktop') {
        const reads = ['list_windows','capture_window','get_pixel_color','find_color','window_exists',
          'get_window_info','clipboard_has_text','read_clipboard']
        assert.equal(tool.annotations.readOnlyHint,reads.includes(tool.name),tool.name)
        if (tool.name==='window_exists' || tool.name==='clipboard_has_text') {
          const field = tool.name==='window_exists' ? 'exists' : 'has_text'
          assert.deepEqual(macro.tools['desktop/'+tool.name].condition,{field,equals:true})
          assert.equal(tool.outputSchema.properties[field].type,'boolean')
        }
      }
      if (pack==='terminal' && tool.name==='run_program') {
        assert.equal(tool.annotations.readOnlyHint,false)
        assert.equal(tool.annotations.openWorldHint,true)
        assert.deepEqual(tool.inputSchema.required,['executable'])
        const fields = tool.inputSchema.properties
        assert.equal(fields.executable.type,'string')
        assert.equal(fields.arguments.type,'array')
        assert.equal(fields.arguments.items.type,'string')
        assert.equal(fields.wait.type,'boolean')
        assert.equal(fields.stdin.type,'string')
        assert.equal(fields.cwd.type,'string')
        for (const key of ['pid','waited','exit_code','stdout','stderr']) assert.ok(tool.outputSchema.properties[key],key)
        await call('run_program',{},true)
      }
      if (pack==='uia') {
        const readOnly = ['list_windows','list_controls','find_control','read_control'].includes(tool.name)
        assert.equal(tool.annotations.readOnlyHint,readOnly)
        const hint = macro.tools['uia/'+tool.name]
        if (tool.name==='list_windows') {
          assert.equal(hint,undefined)
          continue
        }
        assert.equal(hint.macro,true)
        assert.equal(hint.editors.window_id,'window-picker')
        assert.ok(tool.inputSchema.required.includes('window_id'))
        if (tool.name!=='list_controls') {
          for (const field of ['name','automation_id','control_type','parent_name','parent_id'])
            assert.equal(tool.inputSchema.properties[field].type,'string')
        }
        if (tool.name==='set_control_value') {
          assert.ok(tool.inputSchema.required.includes('value'))
          assert.equal(tool.inputSchema.properties.value.type,'string')
        }
      }
      if (pack==='input' && tool.name!=='list_windows') {
        if(tool.name==='key_state'){
          assert.equal(tool.annotations.readOnlyHint,true)
          assert.deepEqual(macro.tools['input/key_state'].condition,{field:'pressed',equals:true})
          await call('key_state',{key:'not a key'},true)
          continue
        }
        assert.equal(tool.annotations.readOnlyHint,false)
        if(['input_track','screen_track'].includes(tool.name)){
          const {events,window_id,mode,backend}=tool.inputSchema.properties
          assert.equal(events.maxItems,512)
          if(tool.name==='input_track'){
            assert.equal(window_id.type,'string')
            assert.deepEqual(mode.enum,['foreground'])
            assert.deepEqual(backend.enum,['auto','sendinput'])
          }else assert.equal(window_id,undefined)
          await call(tool.name,{events:[]},true)
          continue
        }
        if(tool.name==='screen_mouse'){
          assert.deepEqual(tool.inputSchema.required,['action','x','y'])
          assert.equal(tool.inputSchema.properties.window_id,undefined)
          assert.deepEqual(tool.inputSchema.properties.action.enum,['click','move','drag','scroll'])
          await call('screen_mouse',{action:'drag',x:0,y:0},true)
          continue
        }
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
      await verifyTimeAndVariables(tools,macro,call)
      for (const [name,field,defaults] of [
        ['random_integer','value',{min:0,max:10}],['random_wait','milliseconds',{min_ms:500,max_ms:1000}]
      ]) {
        const tool = tools.find(t=>t.name===name)
        assert.equal(macro.tools['basic/'+name].macro,true)
        assert.equal(tool.annotations.readOnlyHint,true)
        for (const [key,value] of Object.entries(defaults)) assert.equal(tool.inputSchema.properties[key].default,value)
        assert.deepEqual(tool.outputSchema.required,[field])
        assert.equal(tool.outputSchema.properties[field].type,'integer')
      }
      assert.deepEqual(await call('random_integer',{min:-3,max:-3}),{value:-3})
      const random = await call('random_integer',{})
      assert.ok(Number.isInteger(random.value) && random.value>=0 && random.value<=10)
      assert.deepEqual(await call('random_wait',{min_ms:1,max_ms:1}),{milliseconds:1})
      await call('random_integer',{min:1,max:0},true)
      await call('random_wait',{min_ms:0},true)
      await call('random_wait',{max_ms:10001},true)
      assert.deepEqual(macro.flows['basic/repeat_count'],{branches:{body:'重复执行'},icon:'branch',loop:true})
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
      assert.deepEqual(macro.flows['basic/wait_condition'],{branches:{matched:'条件成立',timeout:'等待超时'},probe:true,icon:'clock'})
      assert.deepEqual(macro.flows['basic/while_condition'],{branches:{body:'重复执行'},probe:true,icon:'branch',loop:true})
      const start = {state:null,previous:null,result:null,matched:null,elapsedMs:0}
      for (const [tool,title] of [['wait_condition','等待条件'],['while_condition','条件循环']]) {
        const item = tools.find(t=>t.name===tool)
        assert.equal(item.title,title)
        assert.equal(item.annotations.readOnlyHint,true)
        assert(!Object.hasOwn(macro.tools,'basic/'+tool))
        assert.deepEqual(item.inputSchema.required,['_flow'])
        const {when,interval_ms,timeout_ms,_flow} = item.inputSchema.properties
        assert.deepEqual(when.enum,['matched','unmatched'])
        assert.equal(when.default,'matched')
        assert.equal(when.title,'目标状态')
        assert.equal(interval_ms.default,500)
        assert.equal(timeout_ms?.default,tool==='wait_condition' ? 10000 : undefined)
        assert.deepEqual(_flow.required,Object.keys(start))
        await call(tool,{_flow:{state:null,previous:null,result:null}},true)
        await call(tool,{_flow:start,interval_ms:0},true)
        assert.deepEqual(await call(tool,{_flow:start}),{op:'check'})
      }
      const waitFor = feedback => call('wait_condition',{when:'unmatched',timeout_ms:750,_flow:{...start,...feedback}})
      assert.deepEqual(await waitFor({matched:true}),{op:'wait',milliseconds:500})
      assert.deepEqual(await waitFor({elapsedMs:500}),{op:'check'})
      assert.deepEqual(await waitFor({matched:true,elapsedMs:510}),{op:'wait',milliseconds:240})
      assert.deepEqual(await waitFor({elapsedMs:750}),{op:'run',branch:'timeout'})
      assert.deepEqual(await waitFor({previous:'timeout',elapsedMs:760}),{op:'done'})
      assert.deepEqual(await waitFor({matched:false}),{op:'run',branch:'matched',useSample:true})
      assert.deepEqual(await waitFor({previous:'matched',result:{ok:true}}),{op:'done',useSample:true})
      const loop = feedback => call('while_condition',{interval_ms:125,_flow:{...start,...feedback}})
      assert.deepEqual(await loop({matched:true}),{op:'run',branch:'body',useSample:true})
      assert.deepEqual(await loop({previous:'body',result:{ok:true}}),{op:'wait',milliseconds:125})
      assert.deepEqual(await loop({elapsedMs:125}),{op:'check'})
      assert.deepEqual(await loop({matched:false,elapsedMs:130}),{op:'done',useSample:true})
      await call('calculate',{expression:'1/0'},true)
      const requestId = send('tools/call',{name:'wait',arguments:{milliseconds:10000}},++sequence)
      await request('ping')
      send('notifications/cancelled',{requestId,reason:'interop check'})
      // A cancelled request may have no response. Verify that the same
      // connection remains usable and exits before the 10 second wait.
      cancelled=requestId
      assert.deepEqual(await call('calculate',{expression:'(2+3)*4'}),{value:20})
    } else if (pack === 'data') {
      await verifyData(tools,macro,call)
    } else if (pack === 'conversation') {
      const plan = {steps:[{text:'检查结果',status:'in_progress'}]}
      const question = {question:'输出格式？',options:['文本','表格']}
      assert.deepEqual(await call('update_plan',plan),plan)
      assert.deepEqual(await call('ask_user',question),question)
      await call('ask_user',{...question,choice:'文本'},true)
    } else if (pack === 'files') {
      await verifyFiles(macro,call)
    } else if (pack === 'uia' || pack==='interaction' || pack==='http') {
      for (const tool of names) if (tool !== 'list_windows') await call(tool,{},true)
    } else {
      // Missing required fields fail validation before any desktop or shell operation.
      const probe = {desktop:'get_pixel_color',terminal:'run_command',input:'input_sequence',vision:'find_image',ocr:'read_text'}
      await call(probe[pack],{},true)
      if(pack==='terminal'){
        await call('close_process',{},true)
        // The test runner may be hidden from its child. The live MCP server
        // has a known PID and executable name throughout these calls.
        const pid=child.pid
        assert.equal((await call('process_exists',{pid})).exists,true)
        assert.equal((await call('process_exists',{pid,name:'unrelated.exe'})).exists,false)
      }
      if(pack==='desktop')await call('export_screenshot',{},true)
      if(pack==='vision')await call('find_combination',{targets:[]},true)
      if (pack==='ocr') assert.ok(Array.isArray((await call('list_ocr_languages',{})).languages))
    }
    child.stdin.end()
    assert.deepEqual(await closed,[0,null],name + ' must exit cleanly on EOF')
    console.log(name + ' OK (' + tools.length + ' tools)')
  } finally {
    if (child.exitCode === null && child.signalCode === null) child.kill()
  }
}

if (process.argv[1] && path.relative(process.argv[1],fileURLToPath(import.meta.url))==='') {
  for (const pack of Object.keys(packs)) await verifyPack(pack)
}
