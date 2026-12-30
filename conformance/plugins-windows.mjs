import {workspaceManagement} from './workspace-management.mjs'
import {aiFile} from './plugin-data.mjs'
import {policySource,trustFixtureMacro} from './windows.mjs'
// Full local plugin lifecycle with a real WebView, a loopback model and a disposable stdio service.
import assert from 'node:assert/strict'
import {once} from 'node:events'
import {existsSync, readFileSync} from 'node:fs'
import {mkdir, mkdtemp, readdir, rm, writeFile} from 'node:fs/promises'
import {createServer} from 'node:http'
import os from 'node:os'
import path from 'node:path'
import {assertBackgroundServices, getTargets, launch, reviewFixtureTools, setValue, until} from './windows.mjs'

async function fixture() {
  const {appendFileSync, statSync} = await import('node:fs')
  const {createInterface} = await import('node:readline')
  const {LOG, PLUGIN_ROOT, PLUGIN_DATA} = process.env
  const log = record => appendFileSync(LOG, JSON.stringify(record) + '\n')
  const instance = process.env.TRACE_INSTANCE ? process.env.PLUGIN_INSTANCE_ID : undefined
  log({cwd:process.cwd(), root:PLUGIN_ROOT, data:PLUGIN_DATA, arg:process.argv[2], env:process.env.PROBE,
    instance, dir:instance && process.env.PLUGIN_INSTANCE_DATA})
  if (!statSync(PLUGIN_DATA).isDirectory()) throw Error('Missing PLUGIN_DATA')
  for await (const line of createInterface({input:process.stdin})) {
    const {id, method, params} = JSON.parse(line)
    if (id === undefined) continue
    let result = {}
    if (method === 'initialize') result = {
      protocolVersion:'2025-11-25', capabilities:{tools:{}}, serverInfo:{name:'local-demo',version:'1.1.0'}
    }
    if (method === 'tools/list') result.tools = ['echo','chat_only'].map(name=>({
      name, description:name==='echo'?'回显测试':'对话专用回显',
      inputSchema:{type:'object',properties:{text:{type:'string'}},required:['text'],additionalProperties:false}
    }))
    if (method === 'tools/call') {
      log({name:params.name, args:params.arguments, instance})
      result = {content:[{type:'text',text:params.arguments.text}],structuredContent:params.arguments}
    }
    process.stdout.write(JSON.stringify({jsonrpc:'2.0',id,result})+'\n')
  }
}

const temp = await mkdtemp(path.join(os.tmpdir(),'rmt-plugins-'))
const home = path.join(temp,'测试 profile'), root = path.join(home,'plugins','demo')
const journal = path.join(temp,'events.jsonl'), port = 9378
const events = () => readFileSync(journal,'utf8').split('\n').filter(Boolean).map(line=>JSON.parse(line))
const instructions = 'This text belongs only to the requested skill body.'
const description = '概括用户的输入'
const command = '/demo:summarize 你好'
const schema = 'https://agent-plugins.org/schemas/1.1.0/'
const args = {text:'本机回显'}
let app, page, failure, turn = 0
const workspace=async id=>{
  page=await app.main.workspace('rmt-'+id)
  await wait('workspace '+id,element(role(id==='macro'?'home-macro-new':'composer'))+'?.disabled===false')
}
const start=async profile=>{
  app=await launch({home:profile,port})
  await workspace('chat')
}
async function toggleDemo(enabled){
  await workspaceManagement(app).toggle('demo',enabled)
  await workspace('chat')
}

function respond({messages,tools}) {
  const last = messages.at(-1)
  const answer = content => ({role:'assistant',content})
  const call = (id,name,input) => ({...answer(null),tool_calls:[
    {id,type:'function',function:{name,arguments:JSON.stringify(input)}}]})
  if (turn <= 2) {
    assert.equal(tools,undefined)
    assert.equal(last.role,'user')
    if (turn === 1) {
      assert.ok(last.content.includes('你好') && last.content.includes(instructions))
      return answer('已手动加载')
    }
    assert.ok(!JSON.stringify(messages).includes(instructions),'manual instructions leaked into later context')
    return answer('普通回答')
  }
  if (turn > 5) {
    assert.equal(tools.length,1)
    const echo = tools[0].function.name
    assert.ok(echo.endsWith('__echo'))
    if (last.role === 'user') return call('echo-'+turn,echo,{text:last.content})
    assert.equal(last.role,'tool')
    const value = JSON.parse(last.content)
    assert.equal(value.ok,true)
    return answer('已回显'+value.result.text)
  }
  assert.equal(tools.length,2)
  const [skill,echo] = ['skill__','__echo'].map(part=>tools.find(t=>t.function.name.includes(part))?.function)
  assert.ok(skill?.description.includes(description) && echo)
  assert.ok(!JSON.stringify(tools).includes(instructions),'catalog included full skill body')
  if (turn === 3) {
    assert.ok(!JSON.stringify(messages).includes(instructions))
    return call('skill',skill.name,{})
  }
  assert.equal(last.role,'tool')
  const value = JSON.parse(last.content)
  assert.equal(value.ok,true)
  if (turn === 4) {
    assert.equal(last.tool_call_id,'skill')
    assert.ok(value.result.instructions.includes(instructions))
    return call('external',echo.name,args)
  }
  assert.equal(turn,5)
  assert.equal(last.tool_call_id,'external')
  assert.deepEqual(value.result,args)
  return answer('插件调用完成')
}

const provider = createServer(async (req,res)=>{
  try {
    assert.equal(req.url,'/v1/chat/completions')
    const parts = []
    for await (const part of req) parts.push(part)
    ++turn
    const message = respond(JSON.parse(Buffer.concat(parts)))
    res.writeHead(200,{'Content-Type':'application/json'})
    res.end(JSON.stringify({choices:[{index:0,message,finish_reason:message.tool_calls?'tool_calls':'stop'}]}))
  } catch (error) { failure ??= error; res.writeHead(400).end() }
})

const ui = expression => page.eval(expression)
const role = name => '[data-role="'+name+'"]'
const element = selector => `document.querySelector(${JSON.stringify(selector)})`
const visible = selector => `[...document.querySelectorAll(${JSON.stringify(selector)})].find(e=>!e.disabled && e.getClientRects().length)`
async function wait(label,expression) {
  await until(label,()=>failure || ui(expression))
  if (failure) throw failure
}
async function click(name,selector=role(name)) {
  await wait(name,'!!'+visible(selector))
  await ui(visible(selector)+'.click(); true')
}
async function send(value,expected) {
  await setValue(page,role('composer'),value)
  await click('send')
  if (expected) await complete(expected)
}
const complete = expected => wait(expected,`!${visible(role('stop'))} &&
    document.querySelector('.messages article:last-child')?.textContent.includes(${JSON.stringify(expected)})`)
const skillBox = 'input[data-tool^="@skill/"]', echoBox = 'input[data-tool$="__echo"]'
const echoPolicy = 'select[data-role="tool-policy"][data-tool$="__echo"]'
const skillHint = 'button[data-skill="/demo:summarize"]'
async function plugins() {
  if (!await ui("!!document.querySelector('#tool-menu:popover-open')")) await click('tool-manage')
  await ui(`${element('details'+role('plugins'))}.open=true; true`)
}
const hide = () => ui("document.querySelector('#tool-menu').hidePopover(); true")

async function echo(text,approval) {
  const before = events()
  await send(text)
  if (approval) {
    await wait('approval for '+text,'!!'+visible(role(approval)))
    assert.deepEqual(events(),before,'fixture ran before approval')
    await click(approval)
  }
  await complete('已回显'+text)
  assert.deepEqual(events().slice(before.length),[{name:'echo',args:{text}}])
}

try {
  const skill = path.join(root,'skills','summarize')
  await mkdir(skill,{recursive:true})
  await writeFile(journal,'')
  await writeFile(path.join(root,'plugin.json'),JSON.stringify({
    $schema:schema+'plugin.schema.json',name:'demo',version:'1.1.0',
    extensions:{'local.rmt.workbench':{tools:{'local/echo':{macro:true,category:'示例'}}}}
  }))
  await writeFile(path.join(skill,'SKILL.md'),`---\nname: summarize\ndescription: ${description}\n---\n${instructions}\n`)
  await writeFile(path.join(root,'server.mjs'),`await (${fixture.toString()})()\n`)
  await writeFile(path.join(root,'mcp.json'),JSON.stringify({$schema:schema+'mcp.schema.json',mcpServers:{
    unsupported:{type:'streamable-http',url:'https://example.invalid/mcp'},
    local:{type:'stdio',command:'node',args:['${PLUGIN_ROOT}/server.mjs','${PLUGIN_DATA}'],
      env:{LOG:journal,PROBE:'${PLUGIN_ROOT}|${PLUGIN_DATA}'}}
  }}))
  provider.listen(0,'127.0.0.1')
  await once(provider,'listening')
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  await start(home)
  await click('settings')
  await wait('settings opened','!!'+visible(role('base')))
  await setValue(page,role('base'),'http://127.0.0.1:'+provider.address().port+'/v1')
  await setValue(page,role('model'),'local-plugins')
  await click('save-settings')
  await wait('settings closed','!'+visible(role('save-settings')))
  await plugins()
  assert.deepEqual(events(),[])
  assert.ok(!await ui(`!!${element(skillBox+','+echoBox)}`))
  await hide()
  await toggleDemo(true)
  assert.ok(app.reviews.some(row=>row.kind==='enable'&&row.text.includes('插件　demo')))
  await plugins()
  await wait('enabled components',`!!${element(skillBox)} && !!${element(echoBox)}`)
  const [started] = events()
  assert.equal(started.cwd,root)
  assert.equal(started.root,root)
  assert.ok(path.isAbsolute(started.data) && started.data !== root)
  assert.equal(started.arg,started.data)
  assert.equal(started.env,root+'|'+started.data)
  assertBackgroundServices(app,true)
  assert.ok(await ui('!!'+visible('input[data-tool$="__chat_only"]')),'ordinary tool remains selectable in chat')
  await hide()
  console.log('PASS opt-in, portable stdio variables and working directory, unsupported transport isolated')

  await workspace('macro')
  await click('macro-new')
  await click('macro-add')
  const echoAction = '[data-macro-tool$="__echo"]'
  await wait('declared macro action','!!'+visible(echoAction))
  assert.equal(await ui(element(echoAction)+'.closest("details").querySelector("summary span").textContent'),'示例')
  assert.ok(!await ui('!!'+element('[data-macro-tool$="__chat_only"]')),'undeclared tool must be absent from macro actions')
  await workspace('chat')
  await click('new chat',role('new-chat')+','+role('new-chat-compact'))
  await wait('return from macro editor','!!'+visible(role('composer')))
  assert.deepEqual(events(),[started],'browsing actions must not call the plugin')
  console.log('PASS plugin tools in chat and explicit per-tool macro actions')

  await setValue(page,role('composer'),'/概括')
  await click('manual skill',skillHint)
  assert.equal(await ui(element(role('composer'))+'.value'),'/demo:summarize ')
  assert.equal(turn,0)
  const skillReviews=()=>app.reviews.filter(r=>r.kind==='skills')
  app.denyNextReview('skills')
  await send(command)
  await until('declined skill request',()=>skillReviews().length===1)
  await wait('draft after denial',element(role('send'))+'.disabled===false')
  assert.equal(await ui(element(role('composer'))+'.value'),command)
  assert.equal(turn,0)
  await send(command,'已手动加载')
  assert.equal(skillReviews().length,2)
  assert.ok(skillReviews()[1].text.includes('手选使用'))
  await send('/demo:summarize 下一轮','普通回答')
  assert.equal(skillReviews().length,2,'plain text may not request skills')
  await click('tool-toggle')
  await click('tool-select-all')
  assert.ok(!await ui(`${element(skillBox)}.checked || ${element(echoBox)}.checked`))
  await click('tool-clear')
  await click('skill',skillBox)
  await click('external',echoBox)
  await wait('skill scope refreshed',element(skillBox)+'?.checked && !'+element(skillBox)+'.disabled')
  await hide()
  await send('启用技能并调用回显')
  await wait('external approval','!!'+visible(role('allow-once')))
  assert.equal(turn,4)
  assert.equal(skillReviews().length,3)
  assert.ok(skillReviews()[2].text.includes('允许自动选择'))
  assert.ok(skillReviews().every(r=>!r.text.includes(instructions)))
  assert.equal(events().length,1,'tool ran before approval')
  await click('allow-once')
  await complete('插件调用完成')
  assert.deepEqual(events().slice(1),[{name:'echo',args}])
  console.log('PASS manual skill without tools, automatic skill on demand, separate MCP approval')

  assert.equal((await app.close()).code,0)
  app = undefined
  const chats = aiFile(home,'chats')
  const saved = (await readdir(chats)).filter(file=>file.endsWith('.json'))
  assert.equal(saved.length,1)
  const history = readFileSync(path.join(chats,saved[0]),'utf8')
  assert.ok(history.includes(command) && !history.includes(instructions))
  await start(home)
  await plugins()
  await wait('enabled after restart','!!'+visible(echoBox))
  assert.deepEqual(events().slice(2),[started])
  assert.equal(turn,5)
  await click('external',echoBox)
  await hide()
  await echo('仅此对话','allow-chat')
  await echo('同一对话的第二次调用')
  await click('new chat',role('new-chat')+','+role('new-chat-compact'))
  await click('tool-manage')
  await click('external',echoBox)
  await hide()
  await echo('新对话重新确认','allow-always')
  assert.equal((await app.close()).code,0)
  app = undefined
  await start(home)
  await click('tool-manage')
  await wait('persisted tool policy',`${element(echoPolicy)}?.value === 'approve'`)
  await click('external',echoBox)
  await hide()
  await echo('重启后沿用授权')
  await click('tool-manage')
  await ui(`${element(echoPolicy)}.dataset.beforeChange = 'true'`)
  await setValue(page,echoPolicy,'prompt','change')
  await wait('prompt policy applied',`${element(echoPolicy)}?.value === 'prompt' &&
    !${element(echoPolicy)}.dataset.beforeChange && ${element(echoBox)}.checked`)
  await hide()
  await echo('恢复每次询问','allow-once')
  await plugins()
  await setValue(page,role('policy-source'),'global','change')
  await setValue(page,echoPolicy,'deny','change')
  await wait('global denial persisted',`!${element(role('tool-refresh'))}.disabled && ${element(echoPolicy)}?.value === 'deny' && !${element(echoPolicy)}.disabled`)
  await setValue(page,role('policy-source'),await policySource(app.main,'ai','interactive'),'change')
  await wait('denied tool cannot be selected',`${element(echoBox)}?.disabled && !${element(echoBox)}.checked`)
  console.log('PASS chat-scoped approval, persistent permission across restart, revocation and blocked selection')

  await hide()
  await toggleDemo(false)
  await plugins()
  await wait('disabled components',`!${element(skillBox+','+echoBox)}`)
  await hide()
  await setValue(page,role('composer'),'/')
  assert.ok(!await ui('!!'+element(skillHint)))
  assert.equal(turn,15)
  assert.equal((await app.close()).code,0)
  app = undefined
  console.log('PASS compact history, remembered plugin, stable data path, live disable without replay')

  // Switch to a separate service key so the previous explicit denial remains intact.
  await writeFile(path.join(root,'plugin.json'),JSON.stringify({
    $schema:schema+'plugin.schema.json',name:'demo',version:'1.2.0',
    extensions:{'local.rmt.workbench':{
      services:{separate:{instance:'isolated',concurrency:1}},
      tools:{'separate/echo':{macro:true}}
    }}
  }))
  await writeFile(path.join(root,'mcp.json'),JSON.stringify({$schema:schema+'mcp.schema.json',mcpServers:{
    separate:{type:'stdio',command:'node',args:['server.mjs'],env:{LOG:journal,TRACE_INSTANCE:'1'}}
  }}))
  const steps = ['第一步','第二步'].map((text,i)=>({
    id:'step'+i,kind:'tool',plugin:'demo',server:'demo/separate',rawName:'echo',args:{text}
  }))
  const isolated=path.join(temp,'isolated')
  const {cp}=await import('node:fs/promises')
  await cp(root,path.join(isolated,'plugins','demo'),{recursive:true})
  await mkdir(path.join(isolated,'macros'),{recursive:true})
  await writeFile(path.join(isolated,'macros','library.json'),JSON.stringify({version:1,items:[
    {id:'separate',kind:'macro',parent:null,name:'独立实例',steps}
  ]}))
  await start(isolated)
  await click('settings')
  await wait('settings opened','!!'+visible(role('base')))
  await setValue(page,role('base'),'http://127.0.0.1:'+provider.address().port+'/v1')
  await setValue(page,role('model'),'local-plugins')
  await click('save-settings')
  await wait('settings closed','!'+visible(role('save-settings')))
  await toggleDemo(true)
  await plugins()
  await wait('isolated service policy visible',`${element('[data-server="demo/separate"]')}?.textContent.includes('独立 · 按需启动 · 并发上限 1')`)
  await click('external',echoBox)
  await hide()
  await send('独立对话')
  await click('allow-once')
  await complete('已回显独立对话')
  await workspace('macro')
  await click('open isolated macro','[data-macro-id="separate"]')
  await reviewFixtureTools(page,steps)
  await trustFixtureMacro(ui,'separate')
  for (let i=0;i<2;i++) {
    await click('macro-run')
    await wait('macro completed',element(role('macro-status'))+'.dataset.state==="success"')
  }
  const trace = events().filter(e=>e.instance)
  const starts = trace.filter(e=>e.dir)
  assert.equal(starts.length,4,'one discovery, one AI turn and two macro runs')
  assert.equal(new Set(starts.map(e=>e.instance)).size,4)
  const calls = trace.filter(e=>e.name)
  assert.deepEqual(calls.map(e=>e.instance),[1,2,2,3,3].map(i=>starts[i].instance))
  await until('isolated services released',()=>starts.every(e=>!existsSync(e.dir)))
  console.log('PASS isolated MCP service discovery, AI turn, two macro runs and instance cleanup')
} finally {
  provider.close()
  provider.closeAllConnections()
  try { await app?.close(false) } finally {
    assert.equal(path.dirname(temp),path.resolve(os.tmpdir()))
    assert.ok(path.basename(temp).startsWith('rmt-plugins-'))
    await rm(temp,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
