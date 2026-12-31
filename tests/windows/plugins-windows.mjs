import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
import {workspaceManagement} from '../helpers/workspace-management.mjs'
import {trustFixtureMacro} from '../helpers/windows.mjs'
import assert from 'node:assert/strict'
import {existsSync, readFileSync} from 'node:fs'
import {mkdir, mkdtemp, rm, writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {getTargets, launch, reviewFixtureTools, until} from '../helpers/windows.mjs'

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
    if (method === 'tools/list') result.tools = ['echo','ordinary'].map(name=>({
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
const schema = 'https://agent-plugins.org/schemas/1.1.0/'
let app, page
const workspace=async id=>{
  page=await app.main.workspace('rmt-'+id)
  await wait('workspace '+id,element(role('home-macro-new'))+'?.disabled===false')
}
const start=async profile=>{
  app=await launch({home:profile,port})
  await workspace('macro')
}
async function toggleDemo(enabled){
  await workspaceManagement(app).toggle('demo',enabled)
  await workspace('macro')
}

const ui = expression => page.eval(expression)
const role = name => '[data-role="'+name+'"]'
const element = selector => `document.querySelector(${JSON.stringify(selector)})`
const visible = selector => `[...document.querySelectorAll(${JSON.stringify(selector)})].find(e=>!e.disabled && e.getClientRects().length)`
async function wait(label,expression) {
  await until(label,()=>ui(expression))
}
async function click(name,selector=role(name)) {
  await wait(name,'!!'+visible(selector))
  await ui(visible(selector)+'.click(); true')
}
try {
  await mkdir(root,{recursive:true})
  await writeFile(journal,'')
  await writeFile(path.join(root,'plugin.json'),JSON.stringify({
    $schema:schema+'plugin.schema.json',name:'demo',version:'1.1.0',
    extensions:{'local.rmt.workbench':{
      requires:{capabilities:['mcp.metadata.v1']},
      toolMetadata:{'local.rmt.actions.v1':{'local/echo':{macro:true,category:'示例'}}},
      toolAudiences:{'local/echo':['automation']}
    }}
  }))
  await writeFile(path.join(root,'server.mjs'),`await (${fixture.toString()})()\n`)
  await writeFile(path.join(root,'mcp.json'),JSON.stringify({$schema:schema+'mcp.schema.json',mcpServers:{
    unsupported:{type:'streamable-http',url:'https://example.invalid/mcp'},
    local:{type:'stdio',command:'node',args:['${PLUGIN_ROOT}/server.mjs','${PLUGIN_DATA}'],
      env:{LOG:journal,PROBE:'${PLUGIN_ROOT}|${PLUGIN_DATA}'}}
  }}))
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  await start(home)
  await toggleDemo(true)
  await workspace('macro')
  await click('macro-new')
  await click('macro-add')
  const echoAction = '[data-macro-tool$="__echo"]'
  await wait('declared macro action','!!'+visible(echoAction))
  assert.equal(await ui(element(echoAction)+'.closest("details").querySelector("summary span").textContent'),'示例')
  assert.ok(!await ui('!!'+element('[data-macro-tool$="__ordinary"]')),'undeclared tool must be absent from macro actions')
  await app.close(false)
  app=null
  await writeFile(path.join(root,'plugin.json'),JSON.stringify({
    $schema:schema+'plugin.schema.json',name:'demo',version:'1.2.0',
    extensions:{'local.rmt.workbench':{
      services:{separate:{instance:'isolated',concurrency:1}},
      requires:{capabilities:['mcp.metadata.v1']},
      toolMetadata:{'local.rmt.actions.v1':{'separate/echo':{macro:true}}},
      toolAudiences:{'separate/echo':['automation']}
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
  await mkdir(createMacroStore(isolated),{recursive:true})
  await writeFile(macroFile(isolated,'library.json'),JSON.stringify({version:1,items:[
    {id:'separate',kind:'macro',parent:null,name:'独立实例',steps}
  ]}))
  await start(isolated)
  await toggleDemo(true)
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
  assert.equal(starts.length,3,'一次发现与两次宏运行')
  assert.equal(new Set(starts.map(e=>e.instance)).size,3)
  const calls = trace.filter(e=>e.name)
  assert.deepEqual(calls.map(e=>e.instance),[1,1,2,2].map(i=>starts[i].instance))
  await until('isolated services released',()=>starts.every(e=>!existsSync(e.dir)))
  console.log('通过独立服务发现、两次宏执行与实例回收验证')
} finally {
  try { await app?.close(false) } finally {
    assert.equal(path.dirname(temp),path.resolve(os.tmpdir()))
    assert.ok(path.basename(temp).startsWith('rmt-plugins-'))
    await rm(temp,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
