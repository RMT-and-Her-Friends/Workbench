// This installation contains no chat workspace, AI, model, adapter or input
// service. A synthetic missing target can enter repair but can never be clicked.
import assert from 'node:assert/strict'
import {copyFile,cp,mkdir,mkdtemp,readdir,readFile,rm,writeFile} from 'node:fs/promises'
import {randomUUID} from 'node:crypto'
import os from 'node:os'
import path from 'node:path'
import {launch,setValue,until,policySource,trustFixtureMacro,getTargets} from '../helpers/windows.mjs'
import {createMacroStore,fixtureData,macroFile} from '../helpers/plugin-data.mjs'
import {workspaceManagement} from '../helpers/workspace-management.mjs'

assert.match(process.env.RMT_ARCHITECTURE_DESKTOP||'',/^RmtArchitecture-/)
assert.equal(process.env.RMT_TEST_DISTRIBUTION,'1')
assert.equal(process.env.RMT_REVIEW_FIXTURES,'1')
const base=await mkdtemp(path.join(os.tmpdir(),'rmt-advisors-')),home=path.join(base,'home'),appDir=path.join(base,'app')
const original=path.dirname(process.env.RMT_WORKBENCH_EXE)
const executable=path.join(appDir,'rmt-workbench.exe')
const port=9641
const packages=['rmt-workbench-ui.zip','rmt-macro.zip','rmt-macro-service','rmt-basic','rmt-desktop','rmt-uia'].sort()
const macro=(id,steps)=>({kind:'macro',name:id,id,parent:null,steps})
const demo=macro('demo',[{id:'first',kind:'variable',scope:'macro',op:'set',name:'数量',value:'private-value'},
  {id:'hidden',kind:'comment',note:'private-note'}])
const broken=macro('broken',[{id:'locate',kind:'target',scope:'window',windowTitle:'missing-'+randomUUID(),
  locators:[{type:'control',args:{name:'missing-'+randomUUID()}}]}])
const plugin='probe',root=path.join(home,'plugins',plugin)
const schema='https://agent-plugins.org/schemas/1.1.0/'
const tools=['edit','repair','organize','untrusted']
const table=fn=>Object.fromEntries(tools.map(name=>['desk/'+name,fn(name)]))
const fields=()=>({toolMetadata:{'local.rmt.macro-assistance.v1':table(name=>({purpose:name==='untrusted'?'edit':name}))},
  toolAudiences:table(()=>['interactive'])})
let app,page
const ui=expr=>page.eval(expr)
const wait=expr=>page.wait(expr,{timeout:8500})
const role=name=>'[data-role="'+name+'"]'
const q=selector=>'document.querySelector('+JSON.stringify(selector)+')'
async function click(name){
  const el=q(name.startsWith('[')?name:role(name))
  await wait(el+'?.getClientRects().length&&!'+el+'.disabled&&!'+el+'.closest("[inert]")')
  await ui(el+'.click();true')
}
const rpc=(method,data)=>"import('./protocol.js').then(({request})=>request("+JSON.stringify(method)+','+JSON.stringify(data)+'))'
const call=(op,data)=>ui(rpc('macro.'+op,data))
const rejected=async(op,data)=>assert.ok(await ui(rpc('macro.'+op,data)+'.then(()=>false,()=>true)'),op+' should reject')
const advisors=async purpose=>(await call('advisors',{purpose,id:randomUUID()})).plugins
const focus=async()=>{
  page=await app.main.workspace('rmt-macro')
  await wait(q(role('home-macro-new'))+'?.disabled===false')
}
const requests=async()=>JSON.parse('['+(await readFile(path.join(fixtureData(home,plugin),'requests.jsonl'),'utf8')).trim().split('\n').join(',')+']')
const stored=async()=>JSON.parse(await readFile(macroFile(home,'library.json'),'utf8')).items
async function grant(mode){
  const source=await policySource(app.main,'macro','interactive')
  await app.main.eval(`import('./protocol.js').then(async({request})=>{
    const {plugins,tools}=await request('tools.catalog')
    const {stamp}=plugins.find(p=>p.name==='probe')
    for(const t of tools.filter(t=>t.plugin==='probe')){
      const receipt=await request('tools.policy',{plugin:'probe',stamp,tool:t.policyKey,definition:t.definition,source:${JSON.stringify(source)},mode:${JSON.stringify(mode)}})
      const {publishCatalog}=await import('./plugin-runtime.js')
      publishCatalog(receipt)
    }
  })`)
}
try{
  await mkdir(path.join(appDir,'plugins'),{recursive:true})
  for(const f of ['rmt-workbench.exe','vcruntime140.dll','vcruntime140_1.dll'])await copyFile(path.join(original,f),path.join(appDir,f))
  for(const f of packages)await cp(path.join(original,'plugins',f),path.join(appDir,'plugins',f),{recursive:true})
  assert.deepEqual((await readdir(path.join(appDir,'plugins'))).sort(),packages)
  await mkdir(root,{recursive:true})
  await mkdir(createMacroStore(home))
  await writeFile(macroFile(home,'library.json'),JSON.stringify({version:1,items:[demo,broken]}))
  await copyFile('tests/fixtures/local-advisor.mjs',path.join(root,'server.mjs'))
  await writeFile(path.join(root,'plugin.json'),JSON.stringify({$schema:schema+'plugin.schema.json',name:plugin,version:'1.0.0',
    extensions:{'local.rmt.workbench':fields()}}))
  await writeFile(path.join(root,'mcp.json'),JSON.stringify({$schema:schema+'mcp.schema.json',
    mcpServers:{desk:{type:'stdio',command:'node',args:['${PLUGIN_ROOT}/server.mjs']}}}))
  assert.equal((await getTargets(port)).length,0)
  app=await launch({home,port,executable})
  await focus()
  assert.deepEqual(await advisors('edit'),[])
  await workspaceManagement(app).toggle(plugin,true)
  await focus()
  assert.deepEqual((await advisors('edit')).map(p=>p.title),['本地建议 edit'],'auto accepts only declared local reads')
  await grant('prompt')
  assert.deepEqual(await advisors('edit'),[],'mandatory prompts must not be bypassed by a local advisor')
  await grant('approve')
  const sources={}
  for(const purpose of tools.slice(0,3)){
    const offered=await advisors(purpose)
    assert.deepEqual(offered.map(p=>[p.plugin,p.title]),[[plugin,'本地建议 '+purpose]])
    sources[purpose]=offered[0].id
  }
  console.log('PASS isolated macro workspace and three local advisors without AI, with independent interactive grants')
  const context={events:[{index:1,action:'move',source:'screen',gapMs:0},{index:2,action:'move',source:'screen',gapMs:1}],
    candidates:[{id:'move-1-2',kind:'move',start:1,end:2,title:'精简移动'}]}
  const organize=()=>({id:randomUUID(),purpose:'organize',provider:sources.organize,context})
  const order=organize(),proposal=await call('suggest',order)
  assert.deepEqual(proposal.suggestions,[{id:'move-1-2',reason:'重复动作'}])
  const adoption={id:order.id,ticket:proposal.ticket,selection:['move-1-2']}
  await rejected('adoptSuggestion',{...adoption,ticket:'forged'})
  assert.deepEqual(await call('adoptSuggestion',adoption),{recording:[{id:'move-1-2',start:1,end:2}]})
  await rejected('adoptSuggestion',adoption)
  const next=organize(),second=await call('suggest',next)
  await grant('prompt')
  await grant('approve')
  await rejected('adoptSuggestion',{...adoption,id:next.id,ticket:second.ticket})
  await rejected('suggest',organize())
  console.log('PASS candidate identity, one-use adoption, revoke and grant again invalidate pending choices')
  // Feed synthetic events to the same preview used when the recorder stops.
  // No recording hook or input device is opened. The backend sees aliases.
  await ui(`Promise.all([import('https://modules.invalid/packs/plugin/record.js'),import('https://modules.invalid/packs/plugin/steps.js')]).then(([{preview},{recordingTools,toolNode}])=>{
    const dialog=document.createElement('dialog'),body=document.createElement('div'),footer=document.createElement('footer')
    const err=document.createElement('p');err.className='mt-error'
    dialog.append(body,err,footer);document.body.append(dialog);dialog.showModal()
    const tool=recordingTools().find(t=>t.plugin==='rmt-uia'&&t.rawName==='set_control_value')
    const events=['sample-first','sample-last','sample-excluded'].map((value,i)=>{
      const step=toolNode(tool,'draft')
      step.args={window_id:{$window:'Hidden-window-title'},name:'Hidden-field-name',value}
      return {selected:i!==2,gapMs:0,variants:[{source:'text',label:'替换',step}]}
    })
    const dispose=preview({body,footer,discard:document.createElement('button'),draft:{events,warnings:[]},
      uuid:()=>crypto.randomUUID(),insert(nodes,original){window.recorded={nodes,original};dispose();dialog.close();dialog.remove()}})
    return true
  })`)
  const tab='[...document.querySelectorAll(".mr-modes button")].find(n=>n.textContent.includes("probe"))'
  await wait('!!'+tab)
  await ui(tab+'.click();true')
  await click('organize-send')
  await click('organize-accept')
  assert.equal(await ui('!!window.recorded'),false)
  await click('record-insert')
  await wait('!!window.recorded')
  const recording=await ui('window.recorded')
  assert.equal(recording.nodes.length,1)
  assert.equal(recording.nodes[0].args.value,'sample-last')
  assert.equal(recording.original.length,2)
  assert.doesNotMatch(JSON.stringify(await requests()),/sample-first|sample-last|sample-excluded|Hidden-field-name|Hidden-window-title/)
  console.log('PASS recording UI keeps excluded actions and private fields out of the request, applies the selected range only')
  await click('[data-macro-id=demo]')
  const status=text=>wait(q(role('assist-status'))+'?.textContent.includes('+JSON.stringify(text)+')')
  const send=async text=>{
    await setValue(page,role('assist-text'),text)
    await click('assist-send')
  }
  await click('macro-assist')
  await setValue(page,role('assist-mode'),'inspect','change')
  await wait('document.querySelector(".mx-links")?.textContent.includes("宏.数量")')
  await send('inspect')
  await status('只读说明')
  await setValue(page,role('assist-mode'),'draft','change')
  await send('invalid')
  await status('未应用')
  await send('新增等待')
  await status('追加等待')
  assert.equal((await stored())[0].steps.length,2)
  await click('assist-apply')
  const steps=await until('macro publication',async()=>{
    const steps=(await stored())[0].steps
    if(steps.length===3)return steps
  })
  assert.equal(steps[2].args.milliseconds,24)
  assert.ok(steps[2].definition)
  await click('macro-undo')
  await until('undo',async()=>(await stored())[0].steps.length===2)
  await click('macro-redo')
  await until('redo',async()=>(await stored())[0].steps.length===3)
  await ui('document.querySelector("[data-node-id=first] [data-role=macro-expand]").dispatchEvent(new MouseEvent("click",{bubbles:true,ctrlKey:true}));true')
  await click('macro-assist')
  await wait(q(role('assist-mode'))+'.value==="edit"')
  await send('改数值')
  await status('局部调整')
  assert.equal((await stored())[0].steps[0].value,'private-value')
  await click('assist-apply')
  await until('selected value only',async()=>(await stored())[0].steps[0].value===12)
  assert.equal((await stored())[0].steps[1].note,'private-note')
  console.log('PASS inspection, invalid proposal, inert draft, approved edit, stored binding, undo and redo')
  await click('macro-assist')
  await send('delay')
  await until('delayed local invocation',async()=> (await requests()).some(r=>r.args.context.instruction==='delay'))
  await click('assist-cancel')
  await status('已取消')
  await click('assist-close')
  await click('[data-macro-id=broken]')
  await trustFixtureMacro(ui,'broken')
  await click('macro-run')
  await click('repair-assist')
  await click('repair-send')
  await click('repair-accept')
  await wait(q(role('repair-apply'))+'?.getClientRects().length')
  assert.deepEqual((await stored())[1].steps[0].locators,broken.steps[0].locators)
  await click('repair-fail')
  await wait('!'+q(role('macro-repair')))
  const calls=await requests()
  assert.ok(calls.some(c=>c.name==='repair'))
  assert.ok(calls.every(c=>Object.keys(c.args).join()==='context'))
  assert.doesNotMatch(JSON.stringify(calls),/private-value|private-note|failureTicket|macroDefinition|data:image|selectors|untrusted/)
  assert.deepEqual((await stored())[1].steps[0].locators,broken.steps[0].locators)
  console.log('PASS cancelled edit and repair on an absent synthetic window, no automatic retry or write, data projection only')
  await workspaceManagement(app).toggle(plugin,false)
  await focus()
  assert.deepEqual(await advisors('edit'),[])
  assert.deepEqual((await readdir(path.join(appDir,'plugins'))).sort(),packages)
  console.log('PASS provider removal leaves independent local macro functions available')
}catch(error){
  console.error('Advisors',error)
  if(page)console.error('Macro UI',await ui('document.body.innerText.slice(-650)').catch(()=>'<closed>'))
  if(app)console.error('Process',app.logs.stderr?.slice(-480))
  throw error
}finally{
  await app?.close()
  await rm(base,{recursive:true,force:true,maxRetries:12,retryDelay:150})
}
