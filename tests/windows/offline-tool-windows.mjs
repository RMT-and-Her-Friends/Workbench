// Build outside the repository, then install into an isolated shell-only copy.
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {createHash} from 'node:crypto'
import {copyFileSync,mkdirSync,mkdtempSync,readFileSync,rmSync,writeFileSync} from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,setValue} from '../helpers/windows.mjs'

assert.match(process.env.RMT_ARCHITECTURE_DESKTOP||'',/^RmtArchitecture-/)
assert.equal(process.env.RMT_REVIEW_FIXTURES,'1')
const archive=path.resolve('dist/rmt-plugin-kit-1.7.0.zip'),output=path.resolve('dist/offline-tool')
const digest=file=>createHash('sha256').update(readFileSync(file)).digest('hex')
const evidence={windows:os.release(),node:process.version,kit:digest(archive),calls:[]}
const base=mkdtempSync(path.join(os.tmpdir(),'rmt-offline-tool-'))
const kit=path.join(base,'kit'),home=path.join(base,'home'),dist=path.join(base,'app')
const opts={cwd:base,encoding:'utf8',windowsHide:true}
const cli=(...args)=>execFileSync(process.execPath,[path.join(kit,'rmt.mjs'),...args],opts)
const plugin='offline-lines',port=9678
let app
try{
  mkdirSync(kit)
  execFileSync('tar.exe',['-xf',archive,'-C',kit],opts)
  cli('init','project','tool')
  const checked=JSON.parse(cli('--json','check','project'))
  assert.equal(checked.status,'checked')
  assert.deepEqual(checked.tools,[{id:'unique_lines',status:'unauthorized'}])
  assert.equal(checked.execution,'notRun')
  evidence.check={status:checked.status,execution:checked.execution,tools:checked.tools}
  assert.equal(checked.project.name,plugin)
  assert.equal(checked.project.version,'1.0.0')
  assert.match(checked.project.revision,/^[a-f0-9]{64}$/)
  const packed=JSON.parse(cli('--json','pack','project'))
  assert.equal(packed.status,'packed')
  assert.deepEqual(packed.project,checked.project)
  assert.equal(packed.file,plugin+'-1.0.0.zip')
  const zip=path.join(base,'project',packed.file)
  assert.equal(digest(zip),packed.sha256)
  evidence.project=checked.project
  evidence.sha256=packed.sha256
  evidence.files=execFileSync('tar.exe',['-tf',zip],opts).trim().split(/\r?\n/).sort()
  for(const file of ['plugin.json','mcp.json'])assert.ok(evidence.files.includes(file))
  mkdirSync(path.join(dist,'plugins'),{recursive:true})
  const source=path.dirname(process.env.RMT_WORKBENCH_EXE)
  for(const file of ['rmt-workbench.exe','vcruntime140.dll','vcruntime140_1.dll','plugins/rmt-workbench-ui.zip'])
    copyFileSync(path.join(source,file),path.join(dist,file))
  assert.equal((await getTargets(port)).length,0)
  app=await launch({home,port,cwd:dist,executable:path.join(dist,'rmt-workbench.exe')})
  const ui=app.main
  const role=id=>'[data-role="'+id+'"]'
  const q=selector=>'document.querySelector('+JSON.stringify(selector)+')'
  async function click(selector){
    const node=q(selector)
    await ui.wait(node+'?.getClientRects().length&&!'+node+'.disabled&&!'+node+'.closest("[inert]")')
    await ui.eval(node+'.click();true')
  }
  const button=id=>click(role(id))
  await ui.send('Emulation.setDeviceMetricsOverride',{width:1280,height:720,deviceScaleFactor:1,mobile:false})
  await ui.wait('innerWidth===1280')
  if(await ui.eval('document.body.classList.contains("collapsed")'))await button('sidebar-toggle')
  await button('updates')
  await ui.wait('!!'+q(role('updates-choose'))+'&&!'+q('.updates-body')+'.inert')
  const dom=await ui.send('DOM.getDocument')
  const picker=await ui.send('DOM.querySelector',{nodeId:dom.result.root.nodeId,selector:role('updates-file')})
  await ui.send('DOM.setFileInputFiles',{nodeId:picker.result.nodeId,files:[zip]})
  await ui.wait('!!'+q(role('updates-trust')))
  assert.equal(await ui.eval(q(role('updates-trust'))+'.checked'),false)
  evidence.preview=await ui.eval(q('.updates-body')+'.textContent')
  for(const part of [plugin,packed.sha256,'mcp.json','清单声明工具','unique_lines','clean'])
    assert.ok(evidence.preview.includes(part),evidence.preview)
  await button('updates-trust')
  await button('updates-confirm')
  await ui.wait('!!'+q('[data-plugin="'+plugin+'"] '+role('updates-disable')))
  await button('updates-close')
  const publish=(method,params={})=>ui.eval("import('./protocol.js').then(async m=>{const data=await m.request("+
    JSON.stringify(method)+','+JSON.stringify(params)+');m.runtimeEvents.dispatchEvent(new CustomEvent("tools.changed",{detail:data}));return data})')
  const catalog=await publish('plugins.refresh')
  const {stamp,enabled}=catalog.plugins.find(p=>p.name===plugin)
  assert.ok(enabled)
  assert.ok(app.reviews.some(r=>r.kind==='enable'&&r.text.includes('内容指纹　'+stamp)))
  const tools=catalog.tools.filter(t=>t.plugin===plugin)
  assert.deepEqual(tools.map(t=>t.rawName),['unique_lines'])
  const {policyKey,definition}=tools[0]
  assert.ok(policyKey&&definition)
  Object.assign(evidence,{stamp,policyKey,definition})
  await publish('tools.policy',{plugin,stamp,source:'view',mode:'prompt',tool:policyKey,definition})
  await button('extensions')
  await click(role('extension-open')+'[data-plugin="'+plugin+'"][data-view="clean"]')
  const widget='#extension-page [data-tool="local/unique_lines"] '
  const text='甲\n乙\n甲'
  for(const allow of [false,true]){
    await ui.wait(q(widget+'[data-field=text]')+'?.getClientRects().length')
    await setValue(ui,widget+'[data-field=text]',text)
    await click(widget+role('widget-run'))
    await ui.wait(q('.ext-approval[open]')+'?.getClientRects().length')
    const identity=await ui.eval('[...document.querySelectorAll(".ext-approval dd")].map(e=>e.textContent)')
    assert.equal(identity[0],plugin)
    assert.equal(identity[2],'unique_lines')
    const args=JSON.parse(await ui.eval(q('.ext-approval pre')+'.textContent'))
    assert.deepEqual(args,{text})
    await button(allow?'extension-allow':'extension-deny')
    const status=q(widget+role('widget-status'))
    await ui.wait(status+'.dataset.kind!=="running"')
    const kind=await ui.eval(status+'.dataset.kind')
    const result=await ui.eval(q(widget+role('widget-result'))+'.textContent')
    assert.equal(kind,allow?'success':'error',await ui.eval(status+'.textContent'))
    assert.equal(result,allow?'甲\n乙':'')
    evidence.calls.push({identity,args,allow,kind,result})
  }
  mkdirSync(output,{recursive:true})
  copyFileSync(zip,path.join(output,packed.file))
  writeFileSync(path.join(output,'evidence.json'),JSON.stringify(evidence,null,2)+'\n')
  console.log('PASS offline-lines 1.0.0, prompt denied then allowed once',JSON.stringify(evidence))
}catch(error){
  if(app)console.error(app.reviews,await app.main.eval('document.body.innerText.slice(-900)').catch(()=>''),app.logs)
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(base),path.resolve(os.tmpdir()))
    assert.ok(path.basename(base).startsWith('rmt-offline-tool-'))
    rmSync(base,{recursive:true,force:true,maxRetries:8,retryDelay:300})
  }
}
