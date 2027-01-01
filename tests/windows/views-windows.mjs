// Run the example as an untrusted community plugin in a private profile.
// No model, desktop input, published signing key or host data needed.
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {mkdtemp,rm} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,root,setValue} from '../helpers/windows.mjs'

const home=await mkdtemp(path.join(os.tmpdir(),'rmt-views-')),port=9488
const plugin='text-utils'
const role=name=>'[data-role="'+name+'"]'
const q=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const page='#extension-page',panel='#extension-panel',side='#side-extension'
const stat=page+' '+role('widget-tool')
const tool=name=>panel+' [data-tool="local/'+name+'"]'
const open=id=>role('widget-open')+'[data-view="'+id+'"]'
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
const shown=selector=>q(selector)+'?.getClientRects().length'
async function click(selector){
  const el=q(selector)
  await wait(shown(selector)+' && !'+el+'.disabled && !'+el+'.closest("[inert]")')
  await ui(el+'.click();true')
}
const button=name=>click(role(name))
const workbench=()=>click('.workspace-tabs button:not([data-workspace])')
async function choose(id){
  await button(await ui('document.body.classList.contains("collapsed")')?'extensions-compact':'extensions')
  await click(role('extension-open')+'[data-plugin="'+plugin+'"][data-view="'+id+'"]')
}
async function resize(width){
  const response=await app.main.send('Emulation.setDeviceMetricsOverride',{width,height:720,deviceScaleFactor:1,mobile:false})
  assert.ok(!response.error)
  await wait('innerWidth==='+width)
}
function call(method,params={},publish=false){
  return ui("import('./protocol.js').then(async m=>{const data=await m.request("+
    JSON.stringify(method)+','+JSON.stringify(params)+');'+
    (publish?'m.runtimeEvents.dispatchEvent(new CustomEvent("tools.changed",{detail:data}));':'')+'return data})')
}
async function execute(section,text,approve=true){
  await setValue(app.main,section+' [data-field=text]',text)
  await click(section+' '+role('widget-run'))
  if(!approve){
    await wait(shown('.ext-approval[open]'))
    assert.equal(await ui(q('.ext-approval dd')+'.textContent'),plugin)
    assert.deepEqual(JSON.parse(await ui(q('.ext-approval pre')+'.textContent')),{text})
    await button('extension-deny')
  }else assert.ok(!await ui(shown('.ext-approval[open]')))
  await wait(q(section+' '+role('widget-status'))+'.dataset.kind!=="running"')
  const result=await ui(q(section+' '+role('widget-status'))+'.dataset.kind')
  assert.equal(result,approve?'success':'error',await ui(q(section)+'.innerText'))
}
let app
try{
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  const archive=path.join(home,'text-utils.zip')
  execFileSync(path.join(process.env.SystemRoot,'System32','tar.exe'),
    ['-a','-cf',archive,'plugin.json','mcp.json','server.mjs'],{cwd:path.join(root,'packs','examples',plugin),windowsHide:true})
  app=await launch({home,port})
  await resize(1280)
  await workbench()
  if(await ui('document.body.classList.contains("collapsed")'))await button('sidebar-toggle')
  assert.ok(await ui(q(role('extensions'))+'.hidden'))
  await button('updates')
  await wait(shown(role('updates-choose'))+' && !'+q('.updates-body')+'.inert')
  const dom=await app.main.send('DOM.getDocument')
  const picker=await app.main.send('DOM.querySelector',{nodeId:dom.result.root.nodeId,selector:role('updates-file')})
  const upload=await app.main.send('DOM.setFileInputFiles',{nodeId:picker.result.nodeId,files:[archive]})
  assert.ok(!upload.error)
  await button('updates-trust')
  await button('updates-confirm')
  await wait(shown('.update-row[data-plugin="'+plugin+'"] '+role('updates-disable')))
  await button('updates-close')
  const catalog=await call('plugins.refresh',{},true)
  const stamp=catalog.plugins.find(p=>p.name===plugin).stamp
  const spec=catalog.tools.find(t=>t.plugin===plugin && t.rawName==='text_stats')
  assert.ok(spec?.definition)
  assert.ok(['ui.pages','ui.sidebars','ui.panels','ui.toolActions'].every(c=>catalog.host.capabilities.includes(c)))
  await button('extensions')
  await setValue(app.main,role('extension-search'),'文本统计')
  assert.equal(await ui('document.querySelectorAll('+JSON.stringify(role('extension-open'))+').length'),1)
  await click(role('extension-open'))
  await wait(shown(stat))
  assert.ok(!await ui(shown('main')))
  const input='甲\n乙\n甲'
  const viewPolicy=mode=>call('tools.policy',{plugin,stamp,source:'view',mode,tool:spec.policyKey,definition:spec.definition},true)
  await viewPolicy('prompt')
  await execute(stat,input,false)
  assert.equal(await ui(q(stat+' '+role('widget-result'))+'.textContent'),'')
  await viewPolicy('inherit')
  await execute(stat,input)
  assert.ok(await ui(q(stat+' dt')+'.parentElement.innerText.includes("lines")'))
  assert.equal(await ui('[...document.querySelectorAll("#extension-page dt")].find(e=>e.textContent==="lines").nextElementSibling.textContent'),'3')
  console.log('PASS explicit trust, catalog, page search, one-use approval, decline, structured result')

  await click(page+' '+open('clean'))
  await execute(tool('unique_lines'),input)
  assert.equal(await ui(q(tool('unique_lines')+' pre')+'.textContent'),'甲\n乙')
  await execute(tool('duplicate_lines'),input)
  assert.deepEqual((await ui('[...document.querySelectorAll("#extension-panel tbody td")].map(x=>x.textContent)')).sort(),['2','甲'])
  await click(panel+' '+open('overview'))
  assert.ok(!await ui(q(panel)+'.open'))
  assert.equal(await ui(q(stat+' textarea')+'.value'),input)
  await click(page+' '+role('extension-close'))
  console.log('PASS panel navigation, local text and table, retained page form')

  const editor=await app.main.workspace('rmt-macro')
  const create=q(role('home-macro-new'))
  const active=q('[data-macro-id][aria-current=true]')+'?.dataset.macroId'
  await editor.wait(create+'?.disabled===false')
  await editor.eval(create+'.click();true')
  await editor.wait(shown('#macro-workspace')+'&&'+active)
  const macroId=await editor.eval(active)
  await workbench()
  await choose('quick')
  await wait(shown(side+' '+open('overview')))
  assert.ok(await ui('document.querySelector(".side-tabs").scrollWidth <= document.querySelector(".side-tabs").clientWidth+1'))
  await resize(760)
  await wait(q('#workbench-side')+'.hidden')
  await button('sidebar-toggle')
  await choose('quick')
  await execute(side+' '+role('widget-tool'),input)
  assert.ok(await ui(shown(side+' dl')))
  assert.ok(await ui(q(side)+'.scrollWidth <= '+q(side)+'.clientWidth+1'))
  await click(side+' '+open('overview'))
  await wait(shown(page))
  await wait(q('#workbench-side')+'.hidden')
  await click(page+' '+role('extension-close'))
  await click('button[data-workspace="rmt-macro"]')
  await wait(shown('iframe[data-workspace="rmt-macro"]'))
  await editor.wait(shown('#macro-workspace'))
  assert.equal(await editor.eval(active),macroId)
  await resize(1280)
  await workbench()
  if(await ui('document.body.classList.contains("collapsed")'))await button('sidebar-toggle')
  await wait('!'+shown(page))
  await choose('overview')
  console.log('PASS independent sidebar, round trip from macro editor')

  // The ticket belongs to this exact definition and policy. No automatic retry
  // if the host revokes it while the user is reviewing the modal.
  const args={text:'核对权限'}
  await viewPolicy('prompt')
  const ticket=await call('views.prepare',{plugin,stamp,view:'overview',block:0,definition:spec.definition,args})
  await setValue(app.main,stat+' textarea',input)
  await click(stat+' '+role('widget-run'))
  await wait(shown('.ext-approval'))
  await call('tools.policy',{plugin,stamp,source:'global',mode:'deny'},true)
  await wait('!'+q('.ext-approval'))
  await assert.rejects(call('views.run',{ticket:ticket.ticket,confirmed:true}))
  await wait(shown(stat+' [data-kind=unavailable]'))
  await call('tools.policy',{plugin,stamp,source:'global',mode:'inherit'},true)
  await wait(shown(stat+' textarea'))
  await setValue(app.main,stat+' textarea',input)
  await click(stat+' '+role('widget-run'))
  await wait(shown('.ext-approval'))
  await call('plugins.setEnabled',{name:plugin,stamp,enabled:false},true)
  await wait('!'+q('.ext-approval')+' && '+q(page)+'.hidden && '+q(role('extensions-tab'))+'.hidden')
  assert.ok(await ui(q(role('extensions'))+'.hidden'))
  assert.ok(!await ui('!!'+q('.view-widgets')))
  console.log('PASS revocation invalidates tickets, disabling plugin removes all its forms and pending prompts')
}catch(error){
  if(app)console.error(await ui('document.body.innerText.slice(-1050)').catch(()=>''),app.logs)
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-views-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
