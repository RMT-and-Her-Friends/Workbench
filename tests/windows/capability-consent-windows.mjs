// Two real SDK callers, the same relay and the same independently built tool.
// All text and approvals belong to this disposable Windows profile.
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {createHash} from 'node:crypto'
import {copyFile,mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,root} from '../helpers/windows.mjs'

assert.match(process.env.RMT_ARCHITECTURE_DESKTOP||'',/^RmtArchitecture-/)
assert.equal(process.env.RMT_TEST_SUITE,'capability-consent')
assert.equal(process.env.RMT_REVIEW_FIXTURES,'1')
const port=9682,output=path.resolve('dist/capability-consent')
const archive=path.resolve('dist/rmt-plugin-kit-1.7.0.zip')
const base=await mkdtemp(path.join(os.tmpdir(),'rmt-capability-consent-'))
const home=path.join(base,'home'),kit=path.join(base,'kit')
const opts={cwd:base,encoding:'utf8',windowsHide:true}
const cli=(...args)=>JSON.parse(execFileSync(process.execPath,[path.join(kit,'rmt.mjs'),'--json',...args],opts))
const sha=async file=>createHash('sha256').update(await readFile(file)).digest('hex')
const tool={plugin:'offline-lines',server:'local',rawName:'unique_lines'}
const texts=['  主清单  ','  可选清单  ']
const evidence={windows:os.release(),node:process.version,activations:[],calls:[]}
const active=new Map()
const role=name=>'[data-role="'+name+'"]'
const q=selector=>'document.querySelector('+JSON.stringify(selector)+')'
let app,spec
const rpc=(method,params={})=>app.main.eval("import('./protocol.js').then(m=>m.request("+JSON.stringify(method)+','+JSON.stringify(params)+"))")
const consents=()=>rpc('tools.consents')
async function click(page,selector){
  const node=q(selector)
  await page.wait(node+'?.getClientRects().length&&!'+node+'.disabled&&!'+node+'.closest("[inert]")')
  await page.eval(node+'.click();true')
}

// The isolated plugin previews both destinations together. A refusal on one
// request leaves the other available. Only the host can approve either one.
async function client(ctx,name,inputs){
  const {h,mount}=ctx.views
  const service=await ctx.services.discover('relay',1)
  const open=h('button','',name),run=h('button','','处理两份清单'),close=h('button','','完成')
  const result=h('pre'),panel=h('dialog','',h('h2','','本机去重'),h('p','','relay.save · offline-lines · 仅交付 text'))
  const rows=inputs.map(text=>h('li','',text))
  panel.append(h('ul','',...rows),run,result,close)
  open.dataset.role='open-'+name
  run.dataset.role='run-'+name
  close.dataset.role='close-'+name
  result.dataset.role='result-'+name
  panel.dataset.role='panel-'+name
  let serial=0
  open.onclick=()=>panel.showModal()
  close.onclick=()=>panel.close()
  run.onclick=async()=>{
    run.disabled=true
    const outputs=[]
    for(const text of inputs){
      try{outputs.push(await service.call('save',{text}))}
      catch{outputs.push(null)}
    }
    result.textContent=JSON.stringify(outputs)
    result.dataset.events=String(++serial)
    run.disabled=false
  }
  mount('titlebar',open)
  mount('dialog',panel)
}

async function prepare(){
  await mkdir(kit)
  execFileSync('tar.exe',['-xf',archive,'-C',kit],opts)
  assert.equal(cli('init','project','tool').status,'created')
  const file=path.join(base,'project','plugin.json')
  const doc=JSON.parse(await readFile(file,'utf8'))
  doc.extensions['local.rmt.workbench'].delegatedOutputs={'local/unique_lines':['text']}
  await writeFile(file,JSON.stringify(doc))
  const packed=cli('pack','project')
  assert.equal(packed.status,'packed')
  const zip=path.join(base,'project',packed.file)
  assert.equal(await sha(zip),packed.sha256)
  Object.assign(evidence,{kit:await sha(archive),project:packed.project,sha256:packed.sha256})
  const dir=path.join(home,'plugins',tool.plugin)
  await mkdir(dir,{recursive:true})
  execFileSync('tar.exe',['-xf',zip,'-C',dir],opts)
  await mkdir(output,{recursive:true})
  await copyFile(zip,path.join(output,packed.file))

  const config=JSON.parse(await readFile(path.join(root,'tests/fixtures/delegation.json'),'utf8'))
  const {contract}=config.relay.runtimeService
  contract.toolSets.send.tools=[tool]
  contract.operations.save.delegation.remember='exact'
  contract.operations.save.result={type:'object',properties:{text:{type:'string'}},required:['text']}
  for(const name of ['relay','client-a','client-b']){
    const folder=path.join(home,'plugins',name)
    const extension=config[name]
    extension.requires.capabilities.push('tools.scopedConsent.v1')
    await mkdir(folder)
    if(name==='relay'){
      await copyFile(path.join(root,'tests/fixtures/delegation.mjs'),path.join(folder,'server.mjs'))
      await copyFile(path.join(root,'sdk/service.mjs'),path.join(folder,'service.mjs'))
    }else{
      extension.frontend.toolDelegations={relay:{save:{tool,deliver:['text'],remember:'exact'}}}
      extension.frontend.views.push('dialog')
      await writeFile(path.join(folder,'main.js'),client.toString()+'\nexport const activate=ctx=>client(ctx,'+
        JSON.stringify(name)+','+JSON.stringify(texts)+')\n')
    }
    await writeFile(path.join(folder,'plugin.json'),JSON.stringify({
      $schema:doc.$schema,name,version:'1.0.0',extensions:{'local.rmt.workbench':extension}
    }))
  }
}

async function enable(name){
  const data=await rpc('plugins.refresh')
  const plugin=data.plugins.find(p=>p.name===name)
  assert.ok(plugin,JSON.stringify(data.pluginWarnings))
  const {stamp,version}=plugin
  await rpc('plugins.setEnabled',{name,stamp,enabled:true})
  const review=app.reviews.find(r=>r.kind==='enable'&&r.text.includes('插件　'+name+'\n')&&r.text.includes('内容指纹　'+stamp))
  assert.ok(review,name)
  assert.ok(!review.text.includes('完整参数'))
  active.set(name,stamp)
  evidence.activations.push({name,stamp,version,review:review.text})
}

async function run(caller,choices){
  const page=app.main
  await click(page,role('open-'+caller))
  const panel=q(role('panel-'+caller))
  await page.wait(panel+'.open')
  assert.deepEqual(await page.eval('[...'+panel+'.querySelectorAll("li")].map(n=>n.textContent)'),texts)
  const before=app.reviews.length
  const result=q(role('result-'+caller))
  const events=await page.eval('Number('+result+'.dataset.events||0)')
  const callerStamp=active.get(caller)
  for(const [i,choice] of choices.entries()){
    if(['reuse','blocked'].includes(choice))continue
    app.capabilities.push({caller,callerStamp,providerStamp:active.get('relay'),stamp:active.get(tool.plugin),
      definition:spec.definition,text:texts[i],choice})
  }
  await click(page,role('run-'+caller))
  await page.wait('Number('+result+'.dataset.events)==='+String(events+1))
  const actual=JSON.parse(await page.eval(result+'.textContent'))
  const reviews=app.reviews.slice(before)
  assert.equal(app.capabilities.length,0,JSON.stringify({caller,choices,reviews,actual}))
  assert.deepEqual(reviews.map(r=>[r.kind,r.matched,r.approved,r.remember]),
    choices.filter(c=>c!=='reuse'&&c!=='blocked').map(c=>['capability',true,c!=='deny',c==='remember']),JSON.stringify(reviews))
  assert.deepEqual(actual,choices.map((choice,i)=>['deny','blocked'].includes(choice)?null:{text:texts[i].trim()}))
  evidence.calls.push({caller,callerStamp,choices,actual,reviews})
  await click(page,role('close-'+caller))
  await page.wait('!'+panel+'.open')
}

async function revoke(entry){
  const page=await app.main.workspace('rmt-macro')
  await page.wait(q(role('home-macro-new'))+'?.disabled===false')
  if(await page.eval('document.body.classList.contains("collapsed")'))await click(page,role('sidebar-toggle'))
  await click(page,role('security'))
  await click(page,'.security button[data-tab=consents]')
  const row='.security [data-caller="client-a"][data-consent-id="'+entry.id+'"]'
  await page.wait('!!'+q(row))
  await click(page,row+' summary')
  evidence.revoke=await page.eval(q(row)+'.innerText')
  for(const value of [tool.plugin,tool.rawName,entry.digest,entry.stamp,entry.callerStamp,entry.providerStamp,entry.definition])
    assert.ok(evidence.revoke.includes(value),evidence.revoke)
  await click(page,row+' '+role('consent-revoke'))
  await page.wait('!'+q(row))
  await click(page,role('security-done'))
  await click(app.main,'.workspace-tabs button:not([data-workspace])')
}

try{
  assert.equal((await getTargets(port)).length,0)
  await prepare()
  app=await launch({home,port})
  for(const name of [tool.plugin,'relay','client-a','client-b'])await enable(name)
  spec=(await rpc('tools.catalog')).tools.find(t=>t.plugin===tool.plugin&&t.rawName===tool.rawName)
  assert.ok(spec?.definition&&spec.policyKey)
  assert.deepEqual(await consents(),[])
  for(const name of ['client-a','client-b']){
    await app.main.wait('!!'+q(role('open-'+name)))
    assert.ok(await app.main.eval(q('iframe[title="'+name+'"]')+'?.contentDocument===null'))
  }
  await run('client-a',['remember','deny'])
  const [primary]=await consents()
  assert.equal(primary.caller,'client-a')
  assert.equal(primary.callerStamp,active.get(primary.caller))
  assert.equal(primary.providerStamp,active.get('relay'))
  assert.equal(primary.stamp,active.get(tool.plugin))
  assert.equal(primary.definition,spec.definition)
  assert.deepEqual(primary.inputs,['text'])
  assert.deepEqual(primary.deliver,['text'])
  await run('client-a',['reuse','once'])
  await run('client-b',['deny','once'])
  assert.deepEqual(await consents(),[primary])
  await run('client-b',['remember','deny'])
  await run('client-a',['reuse','remember'])
  evidence.saved=await consents()
  assert.equal(evidence.saved.length,3)
  assert.equal(new Set(evidence.saved.map(r=>r.id)).size,3)
  assert.equal(new Set(evidence.saved.map(r=>r.digest)).size,2)
  for(const text of texts)assert.ok(!JSON.stringify(evidence.saved).includes(text.trim()))
  await app.close()
  app=await launch({home,port})
  await run('client-a',['reuse','reuse'])
  await revoke(primary)
  const remaining=await consents()
  assert.deepEqual(remaining,evidence.saved.filter(r=>r.id!==primary.id))
  await run('client-a',['deny','reuse'])
  await run('client-b',['reuse','deny'])

  const name='client-b'
  await rpc('plugins.setEnabled',{name,stamp:active.get(name),enabled:false})
  const file=path.join(home,'plugins',name,'plugin.json')
  const updated=JSON.parse(await readFile(file,'utf8'))
  updated.version='1.0.1'
  await writeFile(file,JSON.stringify(updated))
  const previous=active.get(name)
  await enable(name)
  assert.notEqual(active.get(name),previous)
  assert.ok(!(await consents()).some(row=>row.callerStamp===previous))
  await run(name,['deny','deny'])
  await run('client-a',['deny','reuse'])
  await rpc('tools.policy',{plugin:tool.plugin,stamp:active.get(tool.plugin),tool:spec.policyKey,
    definition:spec.definition,source:'global',mode:'deny'})
  await run('client-a',['blocked','blocked'])
  await writeFile(path.join(output,'evidence.json'),JSON.stringify(evidence,null,2)+'\n')
  console.log('通过：两个独立调用方、两份目标、拒绝与单次允许、按范围记住、重启、指定撤回、修订变更和全局禁用')
}catch(error){
  if(app)console.error(app.reviews.slice(-4),await app.main.eval('document.body.innerText.slice(-900)').catch(()=>''),app.logs)
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(base),path.resolve(os.tmpdir()))
    assert.ok(path.basename(base).startsWith('rmt-capability-consent-'))
    await rm(base,{recursive:true,force:true,maxRetries:8,retryDelay:300})
  }
}
