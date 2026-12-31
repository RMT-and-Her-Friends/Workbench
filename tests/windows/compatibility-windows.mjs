// Two launches, one private plugin. No account data, model or desktop inputs.
import {fixtureData,macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {policySource,getTargets,launch,promptMacroTools,trustFixtureMacro,until} from '../helpers/windows.mjs'

const home=await mkdtemp(path.join(os.tmpdir(),'rmt-compat-')),port=9486
const schema='https://agent-plugins.org/schemas/1.1.0/'
const read=async()=>JSON.parse(await readFile(macroFile(home,'library.json'),'utf8'))
const ui=expression=>editor.eval(expression)
const query=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const role=name=>'[data-role="'+name+'"]'
async function click(name,selector=role(name)){
  const e=query(selector)
  await until(name,()=>ui(e+'?.getClientRects().length && !'+e+'.disabled'))
  await ui(e+'.click();true')
}
const request=(method,params=null)=>ui("import('./protocol.js').then(({request})=>request("+
  JSON.stringify(method)+','+JSON.stringify(params)+'))')
async function plugins(){
  await ui('document.querySelector("#tool-menu").showPopover();'+query(role('plugins'))+'.open=true;true')
}
async function start(){
  app=await launch({home,port})
  editor=await app.main.workspace('rmt-macro')
  await editor.wait(query(role('macro-check-tools'))+'?.disabled===false')
  if(await ui('document.body.classList.contains("collapsed")'))await click('sidebar-toggle')
}
async function server(){
  const {createInterface}=await import('node:readline')
  const {existsSync,appendFileSync}=await import('node:fs')
  const {join}=await import('node:path')
  const writes=join(process.env.PLUGIN_DATA,'writes')
  for await(const line of createInterface({input:process.stdin})){
    const {id,method}=JSON.parse(line)
    if(id===undefined)continue
    let result={}
    if(method==='initialize')result={protocolVersion:'2025-11-25',capabilities:{tools:{}},serverInfo:{name:'probe',version:'1.2.3'}}
    if(method==='tools/list')result.tools=[{
      name:'echo',title:existsSync(join(process.env.PLUGIN_DATA,'rename'))?'回显新标题':'回显',
      annotations:{readOnlyHint:false,openWorldHint:false,destructiveHint:existsSync(join(process.env.PLUGIN_DATA,'risk'))},
      inputSchema:{type:'object',properties:{text:{type:'string'}},required:['text'],additionalProperties:false}
    }]
    if(method==='tools/call'){
      if(existsSync(writes)){
        appendFileSync(writes,'W')
        result={isError:true,content:[{type:'text',text:'cleanup failed'}],_meta:{'local.rmt/effect':'applied'}}
      }else result={content:[],structuredContent:{ok:true}}
    }
    process.stdout.write(JSON.stringify({id,jsonrpc:'2.0',result})+'\n')
  }
}
let app,editor
try{
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  for(const name of ['probe','future']){
    const dir=path.join(home,'plugins',name)
    await mkdir(dir,{recursive:true})
    const requires=name==='future'?{capabilities:['missing.feature']}:
      {host:'>=0.5.0',capabilities:['mcp.metadata.v1','mcp.errorEffect']}
    await writeFile(path.join(dir,'plugin.json'),JSON.stringify({
      $schema:schema+'plugin.schema.json',name,version:'1.2.3',
      extensions:{'local.rmt.workbench':{
        requires,
        toolMetadata:{'local.rmt.actions.v1':{'sample/echo':{macro:true}}},
        toolAudiences:{'sample/echo':['automation']}
      }}
    }))
    await writeFile(path.join(dir,'mcp.json'),JSON.stringify({
      $schema:schema+'mcp.schema.json',mcpServers:{sample:{type:'stdio',command:'node',args:['probe.mjs']}}
    }))
    await writeFile(path.join(dir,'probe.mjs'),'await ('+server.toString()+')()\n')
  }
  await start()
  await plugins()
  assert.ok(await ui(query('.host-capabilities')+".textContent.includes('mcp.metadata.v1')"))
  assert.ok(await ui(query('.host-capabilities')+".textContent.includes('mcp.errorEffect')"))
  const blocked=query('button[data-plugin="future"][data-role="plugin-enable"]')
  assert.ok(await ui(blocked+'.disabled && '+blocked+".closest('.plugin-row').textContent.includes('missing.feature')"))
  await app.main.eval(`import('./protocol.js').then(async ({request})=>{
    const {stamp}=(await request('plugins.refresh')).plugins.find(p=>p.name==='probe')
    await request('plugins.setEnabled',{name:'probe',stamp,enabled:true})
  })`)
  await promptMacroTools(app.main,'probe')
  await until('plugin ready',()=>ui('!!'+query('button[data-plugin="probe"][data-role="plugin-disable"]')))
  const binding=async()=>{
    const tool=(await request('plugins.refresh')).tools.find(t=>t.plugin==='probe')
    assert.ok(!Object.hasOwn(tool,'macroDefinition'))
    const binding=(await request('macro.catalog',{})).find(b=>b.definition===tool.definition)
    assert.ok(binding)
    return {...tool,...binding}
  }
  const old=await binding()
  // The v1 hash cannot prove the original write risk. Only a saved full
  // definition or v2 contract can migrate this external write automatically.
  assert.ok(!Object.hasOwn(old,'legacyDefinition'))
  assert.match(old.macroDefinition,/^v2:[0-9a-f]{64}$/)
  await app.close()
  app=null
  const node={id:'legacy',kind:'tool',plugin:'probe',server:old.server,rawName:'echo',title:'回显',
    definition:old.definition,args:{text:'保留原参数'},failure:{retries:2,delayMs:10}}
  const item=(id,step)=>({kind:'macro',parent:null,id,name:id,steps:[step]})
  const unsigned=structuredClone(node)
  delete unsigned.definition
  const original={version:1,items:[item('exact',node),item('unknown',{...node,definition:'unknown'}),item('unsigned',unsigned)]}
  await mkdir(macroFile(home),{recursive:true})
  await writeFile(macroFile(home,'library.json'),JSON.stringify(original))
  await start()
  await plugins()
  await click('macro-check-tools')
  await until('migration preview',()=>ui('!!'+query(role('macro-migrate-tools'))))
  assert.deepEqual(await read(),original)
  assert.ok(await ui(query('#macro-pop')+".textContent.includes('需手动检查')"))
  // A concurrent writer must win. The in-memory preview remains retryable.
  const competing=structuredClone(original)
  competing.items[0].name='外部修改'
  await writeFile(macroFile(home,'library.json'),JSON.stringify(competing))
  await click('macro-migrate-tools')
  await until('revision conflict',()=>ui(query('.toast')+".textContent.includes('磁盘上的宏库已变更')"))
  assert.deepEqual(await read(),competing)
  await writeFile(macroFile(home,'library.json'),JSON.stringify(original))
  await plugins()
  await click('macro-check-tools')
  await click('macro-migrate-tools')
  await until('migrated',async()=>(await read()).items[0].steps[0].definition===old.macroDefinition)
  const expected=structuredClone(original)
  expected.items[0].steps[0].definition=old.macroDefinition
  assert.deepEqual(await read(),expected)
  const previous=(await request('macro.versions')).versions.find(v=>v.reason==='bulk')
  assert.ok(previous)
  assert.deepEqual((await request('macro.version',{id:previous.id})).items,original.items)
  await writeFile(path.join(fixtureData(home,'probe'),'rename'),'')
  const renamed=await binding()
  assert.notEqual(renamed.definition,old.definition)
  assert.equal(renamed.macroDefinition,old.macroDefinition)
  await click('open migrated macro','[data-macro-id="exact"]')
  const {revision}=await request('macro.open')
  const {rows}=await request('macro.permissions',{revision})
  assert.ok(rows.every(r=>!r.trusted),'repairing a reference must never trust a legacy macro')
  await trustFixtureMacro(ui,'exact')
  await click('macro-run')
  await click('macro-once')
  await until('completed',()=>ui(query(role('macro-status'))+'.dataset.state==="success"'))
  console.log('PASS host requirements, preview, revision conflict, legacy snapshot, changed title and approved execution')
  const data=fixtureData(home,'probe')
  const stamp=(await request('plugins.refresh')).plugins.find(p=>p.name==='probe').stamp
  const source=await policySource(app.main)
  await request('tools.policy',{plugin:'probe',stamp,tool:renamed.policyKey,definition:renamed.definition,source,mode:'approve'})
  assert.equal((await binding()).policies[source].approval,false)
  await trustFixtureMacro(ui,'unsigned')
  const rejected=await ui(`import('./protocol.js').then(({request})=>request('macro.run',{
    id:'10000000-0000-4000-8000-000000000001',macroId:'unsigned',args:{},revision:${JSON.stringify(revision)},repair:false
  }).then(()=>'',e=>e.detail))`)
  assert.match(rejected,/定义已变化/)
  console.log('PASS an unsigned plugin action still requires review after granting the current tool')
  const markers=path.join(data,'writes')
  await writeFile(markers,'')
  await click('macro-run')
  await click('repair-retry')
  await until('review before retry',()=>ui(query(role('repair-confirm'))+'?.getClientRects().length'))
  assert.equal(await readFile(markers,'utf8'),'W')
  await click('repair-confirm')
  await until('explicit retry',async()=>await readFile(markers,'utf8')==='WW')
  await click('repair-fail')
  await until('ended',()=>ui('!'+query(role('macro-repair'))))
  assert.equal(await readFile(markers,'utf8'),'WW')
  await writeFile(path.join(data,'risk'),'')
  const changed=await binding()
  assert.ok(!Object.hasOwn(changed,'legacyDefinition'))
  assert.notEqual(changed.definition,renamed.definition)
  assert.equal(changed.policies[source].approval,true)
  console.log('PASS applied write is retried only after review, new destructive hint revokes approval')
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-compat-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
