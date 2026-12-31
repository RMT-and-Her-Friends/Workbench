// Isolated WebView, plugin directory and library. No macro is ever run.
import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import {createServer} from 'node:net'
import os from 'node:os'
import path from 'node:path'
import {launch,reviewShot} from '../helpers/windows.mjs'

async function fixture(){
  const {createInterface}=await import('node:readline')
  const {appendFileSync}=await import('node:fs')
  for await(const line of createInterface({input:process.stdin})){
    const {id,method}=JSON.parse(line)
    if(id===undefined)continue
    let result={}
    if(method==='initialize')result={protocolVersion:'2025-11-25',capabilities:{tools:{}},
      serverInfo:{name:'scanner',version:'1.0.0'}}
    if(method==='tools/list')result.tools=[{name:'read',title:'读取编号',description:'本机测试',
      inputSchema:{type:'object',properties:{}}}]
    if(method==='tools/call')appendFileSync(process.env.LOG,'unexpected call')
    process.stdout.write(JSON.stringify({jsonrpc:'2.0',id,result})+'\n')
  }
}

const socket=createServer()
await new Promise((resolve,reject)=>socket.once('error',reject).listen(0,'127.0.0.1',resolve))
const {port}=socket.address()
await new Promise(resolve=>socket.close(resolve))
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-import-deps-'))
const schema='https://agent-plugins.org/schemas/1.1.0/'
const plugin=path.join(home,'plugins','scanner'),log=path.join(home,'calls.log')
const file=path.join(createMacroStore(home),'library.json')
const disk=async()=>JSON.parse(await readFile(macroFile(home,'library.json'),'utf8'))
const original={version:1,items:[{kind:'macro',id:'local',name:'核对编号',parent:null,steps:[]}]}
const tool=(id,plugin,server)=>({kind:'tool',id,plugin,server,rawName:'read',
  definition:'0'.repeat(64),args:{},disabled:true})
const data={version:1,format:'rmt-workbench-library',name:'同事的宏',roots:['main'],items:[
  {kind:'macro',id:'main',name:'核对编号',parent:null,triggers:[{kind:'startup',id:'auto',enabled:true}],
    steps:[tool('step1','scanner','scanner/live'),tool('step2','scanner','scanner/down'),
      tool('step3','uninstalled','uninstalled'),{kind:'return',id:'done',value:1}]}
]}
let app
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
const q=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const role=name=>'[data-role="'+name+'"]'
const deps=role('package-dependencies')
const row=state=>deps+' [data-state="'+state+'"]'
async function click(selector){
  const el=q(selector)
  await wait(el+'?.getClientRects().length && !'+el+'.disabled && !'+el+'.closest("[inert]")')
  await ui(el+'.focus();'+el+'.click();true')
}
async function manage(state){
  await click(row(state)+' '+role('package-manage'))
  await wait('!!'+q('#updates[open]')+' && !'+q('.updates-body')+'.inert')
  assert.ok(await ui(q('#macro-pop')+'.open'))
}
async function back(){
  await click(role('updates-close'))
  await wait('!'+q('#updates')+'.open && !'+q(role('action-confirm'))+'.disabled')
  assert.ok(await ui(q('#macro-pop')+'.open && '+q('.mp-steps')+'.open'))
  assert.ok(await ui(q(deps)+'.contains(document.activeElement)'))
  assert.match(await ui(q('.mp-check')+'.textContent'),/已复检/)
  assert.match(await ui(q('#macro-pop')+'.textContent'),/核对编号 → 核对编号 2/)
  assert.deepEqual(await disk(),original)
}
try{
  await mkdir(plugin,{recursive:true})
  await mkdir(path.dirname(file))
  await writeFile(file,JSON.stringify(original))
  await writeFile(log,'')
  await writeFile(path.join(plugin,'plugin.json'),JSON.stringify({$schema:schema+'plugin.schema.json',name:'scanner',version:'1.0.0',
    extensions:{'local.rmt.workbench':{
      requires:{capabilities:['mcp.metadata.v1']},
      toolMetadata:{'local.rmt.actions.v1':{'live/read':{macro:true}}},
      toolAudiences:{'live/read':['automation']}
    }}
  }))
  await writeFile(path.join(plugin,'mcp.json'),JSON.stringify({$schema:schema+'mcp.schema.json',mcpServers:{
    live:{type:'stdio',command:'node',args:['${PLUGIN_ROOT}/live.mjs'],env:{LOG:log}},
    down:{type:'stdio',command:'node',args:['${PLUGIN_ROOT}/down.mjs']}
  }}))
  await writeFile(path.join(plugin,'live.mjs'),'await ('+fixture.toString()+')()\n')
  await writeFile(path.join(plugin,'down.mjs'),'process.exit(1)\n')
  app=await launch({home,port})
  await wait('!'+q(role('macro-import'))+'.disabled')
  await ui('(()=>{const input='+q(role('macro-bundle'))+',t=new DataTransfer();t.items.add(new File(['+
    JSON.stringify(JSON.stringify(data))+'],"shared.macro.json"));input.files=t.files;input.dispatchEvent(new Event("change"));return true})()')
  await wait('!!'+q(row('disabled'))+' && !!'+q(row('missing')))
  await click('.mp-steps summary')
  await manage('missing')
  assert.ok(await ui('!!'+q(role('updates-choose'))))
  await back()
  await manage('disabled')
  await click('.update-row[data-plugin="scanner"] '+role('updates-enable'))
  assert.match(await ui(q('.updates-body')+'.textContent'),/信任并启用/)
  await click(role('updates-confirm'))
  await wait('!!'+q('.update-row[data-plugin="scanner"] '+role('updates-disable'))+' && !'+q('.updates-body')+'.inert')
  await back()
  assert.match(await ui(q(row('offline'))+'.textContent'),/scanner\/down/)
  assert.match(await ui(q(row('changed'))+'.textContent'),/scanner\/live/)
  await click(row('changed')+' .mp-changes summary')
  await reviewShot(app,'14-import')
  assert.match(await ui(q('.mp-changes[open]')+'.innerText'),/核对编号 2 · 步骤 1/)
  await manage('offline')
  await back()
  await click(role('package-recheck'))
  await wait('!'+q(role('package-recheck'))+'.disabled')
  assert.ok(await ui('!!'+q('.mp-changes[open]')))
  await click(role('action-confirm'))
  await wait('!'+q('#macro-pop')+'.open || '+q('.ma-preview>.ma-warning')+'?.textContent')
  assert.equal(await ui(q('#macro-pop')+'.open'),false,await ui(q('#macro-pop')+'.textContent'))
  const saved=(await disk()).items[1]
  assert.equal(saved.name,'核对编号 2')
  assert.equal(saved.triggers[0].enabled,false)
  for(const step of saved.steps.slice(0,3)){
    assert.equal(step.definition,'0'.repeat(64))
    assert.equal(step.disabled,true)
  }
  assert.equal(await readFile(log,'utf8'),'')
  console.log('PASS package preview survives plugin management, checks exact services and preserves definitions and disabled steps')
}catch(error){
  if(app)console.error(await ui('[...document.querySelectorAll("dialog[open]")].map(d=>d.innerText)').catch(()=>null))
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),os.tmpdir())
    assert.ok(path.basename(home).startsWith('rmt-import-deps-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
