// Full local plugin lifecycle with a real WebView, a loopback model and a disposable stdio service.
import assert from 'node:assert/strict'
import {once} from 'node:events'
import {readFileSync} from 'node:fs'
import {mkdir, mkdtemp, readdir, rm, writeFile} from 'node:fs/promises'
import {createServer} from 'node:http'
import os from 'node:os'
import path from 'node:path'
import {assertBackgroundServices, getTargets, launch, setValue, until} from './windows.mjs'

async function fixture() {
  const {appendFileSync, statSync} = await import('node:fs')
  const {createInterface} = await import('node:readline')
  const {LOG, PLUGIN_ROOT, PLUGIN_DATA} = process.env
  const log = record => appendFileSync(LOG, JSON.stringify(record) + '\n')
  log({cwd:process.cwd(), root:PLUGIN_ROOT, data:PLUGIN_DATA, arg:process.argv[2], env:process.env.PROBE})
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
      log({name:params.name, args:params.arguments})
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
let app, failure, turn = 0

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

const ui = expression => app.main.eval(expression)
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
  await setValue(app.main,role('composer'),value)
  await click('send')
  if (expected) await complete(expected)
}
const complete = expected => wait(expected,`!${visible(role('stop'))} &&
    document.querySelector('.messages article:last-child')?.textContent.includes(${JSON.stringify(expected)})`)
const plugin = action => 'button[data-plugin="demo"]'+role('plugin-'+action)
const skillBox = 'input[data-tool^="skill__"]', echoBox = 'input[data-tool$="__echo"]'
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
  app = await launch({home,port})
  await click('settings')
  await wait('settings opened','!!'+visible(role('base')))
  await setValue(app.main,role('base'),'http://127.0.0.1:'+provider.address().port+'/v1')
  await setValue(app.main,role('model'),'local-plugins')
  await click('save-settings')
  await wait('settings closed','!'+visible(role('save-settings')))
  await plugins()
  await wait('plugin discovered disabled','!!'+visible(plugin('enable')))
  const trust = await ui(element(plugin('enable'))+'.closest(".plugin-row").textContent')
  assert.ok(trust.includes('信任并启用') && trust.includes(root) && trust.includes('local') && trust.includes('当前用户权限'))
  assert.deepEqual(events(),[])
  assert.ok(!await ui(`!!${element(skillBox+','+echoBox)}`))
  await click('trust demo',plugin('enable'))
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

  await click('macro-new')
  await click('macro-add')
  const echoAction = '[data-macro-tool$="__echo"]'
  await wait('declared macro action','!!'+visible(echoAction))
  assert.equal(await ui(element(echoAction)+'.closest("details").querySelector("summary span").textContent'),'示例')
  assert.ok(!await ui('!!'+element('[data-macro-tool$="__chat_only"]')),'undeclared tool must be absent from macro actions')
  await click('new chat',role('new-chat')+','+role('new-chat-compact'))
  await wait('return from macro editor','!!'+visible(role('composer')))
  assert.deepEqual(events(),[started],'browsing actions must not call the plugin')
  console.log('PASS plugin tools in chat and explicit per-tool macro actions')

  await setValue(app.main,role('composer'),'/概括')
  await click('manual skill',skillHint)
  assert.equal(await ui(element(role('composer'))+'.value'),'/demo:summarize ')
  assert.equal(turn,0)
  await send(command,'已手动加载')
  await send('下一轮','普通回答')
  await click('tool-toggle')
  await click('tool-manage')
  assert.ok(!await ui(`${element(skillBox)}.checked || ${element(echoBox)}.checked`))
  await hide()
  await click('tool-toggle')
  await click('tool-manage')
  await click('skill',skillBox)
  await click('external',echoBox)
  await hide()
  await send('启用技能并调用回显')
  await wait('external approval','!!'+visible(role('allow-once')))
  assert.equal(turn,4,'loading skill must not prompt or grant execution rights')
  assert.equal(events().length,1,'tool ran before approval')
  await click('allow-once')
  await complete('插件调用完成')
  assert.deepEqual(events().slice(1),[{name:'echo',args}])
  console.log('PASS manual skill without tools, automatic skill on demand, separate MCP approval')

  assert.equal((await app.close()).code,0)
  app = undefined
  const chats = path.join(home,'ai','chats')
  const saved = (await readdir(chats)).filter(file=>file.endsWith('.json'))
  assert.equal(saved.length,1)
  const history = readFileSync(path.join(chats,saved[0]),'utf8')
  assert.ok(history.includes(command) && !history.includes(instructions))
  app = await launch({home,port})
  await plugins()
  await wait('enabled after restart','!!'+visible(plugin('disable')))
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
  app = await launch({home,port})
  await click('tool-manage')
  await wait('persisted tool policy',`${element(echoPolicy)}?.value === 'approve'`)
  await click('external',echoBox)
  await hide()
  await echo('重启后沿用授权')
  await click('tool-manage')
  await ui(`${element(echoPolicy)}.dataset.beforeChange = 'true'`)
  await setValue(app.main,echoPolicy,'prompt','change')
  await wait('prompt policy applied',`${element(echoPolicy)}?.value === 'prompt' &&
    !${element(echoPolicy)}.dataset.beforeChange && ${element(echoBox)}.checked`)
  await hide()
  await echo('恢复每次询问','allow-once')
  await plugins()
  await setValue(app.main,echoPolicy,'deny','change')
  await wait('denied tool cannot be selected',`${element(echoBox)}?.disabled && !${element(echoBox)}.checked`)
  console.log('PASS chat-scoped approval, persistent permission across restart, revocation and blocked selection')

  await click('disable demo',plugin('disable'))
  await wait('disabled components',`!!${element(plugin('enable'))} && !${element(skillBox+','+echoBox)}`)
  await hide()
  await setValue(app.main,role('composer'),'/')
  assert.ok(!await ui('!!'+element(skillHint)))
  assert.equal(turn,15)
  assert.equal((await app.close()).code,0)
  app = undefined
  console.log('PASS compact history, remembered plugin, stable data path, live disable without replay')
} finally {
  provider.close()
  provider.closeAllConnections()
  try { await app?.close(false) } finally {
    assert.equal(path.dirname(temp),path.resolve(os.tmpdir()))
    assert.ok(path.basename(temp).startsWith('rmt-plugins-'))
    await rm(temp,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
