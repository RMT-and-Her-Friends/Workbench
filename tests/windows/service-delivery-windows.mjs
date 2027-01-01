// Generate all four plugins outside the repository. Only the shell is preinstalled.
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {createHash} from 'node:crypto'
import {copyFileSync,mkdirSync,mkdtempSync,readFileSync,rmSync,writeFileSync} from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,until} from '../helpers/windows.mjs'

assert.match(process.env.RMT_ARCHITECTURE_DESKTOP||'',/^RmtArchitecture-/)
assert.equal(process.env.RMT_REVIEW_FIXTURES,'1')
const archive=path.resolve('dist/rmt-plugin-kit-1.6.0.zip'),output=path.resolve('dist/service-delivery')
const digest=file=>createHash('sha256').update(readFileSync(file)).digest('hex')
const evidence={windows:os.release(),node:process.version,kit:digest(archive),packages:[],choices:[],reads:[]}
const base=mkdtempSync(path.join(os.tmpdir(),'rmt-service-delivery-')),port=9679
const home=path.join(base,'home'),dist=path.join(base,'app'),kit=path.join(base,'kit')
const opts={cwd:base,encoding:'utf8',windowsHide:true}
const cli=(...args)=>JSON.parse(execFileSync(process.execPath,[path.join(kit,'rmt.mjs'),'--json',...args],opts))
const role=id=>'[data-role="'+id+'"]'
const q=selector=>'document.querySelector('+JSON.stringify(selector)+')'
const button=side=>role('read-meter-'+side)
const idle='!document.querySelector(".updates-body").inert'
let app,ui
const rpc=(method,params={})=>ui.eval("import('./protocol.js').then(m=>m.request("+JSON.stringify(method)+','+JSON.stringify(params)+'))')
const installed=async side=>(await rpc('updates.status')).plugins.find(p=>p.name==='meter-'+side)
const need=async side=>(await installed(side)).serviceRequirements.find(n=>n.service==='meter')
async function click(selector){
  const node=q(selector)
  await ui.wait(node+'?.getClientRects().length&&!'+node+'.disabled&&!'+node+'.closest("[inert]")')
  await ui.eval(node+'.click();true')
}
async function install(side,version='1.0.0'){
  const name='meter-'+side,dir=path.join(base,side+'-'+version)
  const client=['left','right'].includes(side)
  assert.equal(cli('init',dir,client?'service-client':'service-provider').status,'created')
  const file=path.join(dir,'plugin.json'),doc=JSON.parse(readFileSync(file,'utf8'))
  doc.name=name
  doc.version=version
  doc.displayName=name
  const ext=doc.extensions['local.rmt.workbench']
  const main=path.join(dir,'main.mjs')
  if(side==='south')writeFileSync(main,readFileSync(main,'utf8').replace("'north'","'south'"))
  if(version==='1.0.1')ext.runtimeService.contract.requires=['meter.private']
  if(version==='1.1.0'){
    ext.requires.capabilities.push('tasks.admission.v1')
    ext.runtimeService.taskSource='meter'
    // This revision intentionally keeps a provider-owned task alive across a rebind.
    writeFileSync(main,`export function activate(ctx){
      let serial=0
      ctx.register('read',async()=>{
        if(!serial){
          const task=await ctx.tasks.admit({id:'reading',name:'North delivery',stop(){}})
          task.update({state:'running'})
        }
        return 'new-'+(++serial)
      })
    }`)
  }
  writeFileSync(file,JSON.stringify(doc))
  const checked=cli('check',dir),packed=cli('pack',dir)
  assert.equal(checked.status,'checked',JSON.stringify(checked))
  assert.equal(checked.execution,'notRun')
  assert.equal(packed.status,'packed',JSON.stringify(packed))
  assert.deepEqual(packed.project,checked.project)
  assert.equal(packed.file,name+'-'+doc.version+'.zip')
  const zip=path.join(dir,packed.file)
  assert.equal(digest(zip),packed.sha256)
  copyFileSync(zip,path.join(output,packed.file))
  await click(role('updates'))
  await ui.wait(idle+'&&!!'+q(role('updates-choose')))
  const dom=await ui.send('DOM.getDocument')
  const picker=await ui.send('DOM.querySelector',{nodeId:dom.result.root.nodeId,selector:role('updates-file')})
  await ui.send('DOM.setFileInputFiles',{nodeId:picker.result.nodeId,files:[zip]})
  await ui.wait(idle+'&&!!'+q(role('updates-trust')))
  assert.equal(await ui.eval(q(role('updates-trust'))+'.checked'),false)
  assert.ok((await ui.eval(q('.updates-body')+'.textContent')).includes(packed.sha256))
  await click(role('updates-confirm'))
  await ui.wait(idle+'&&!!'+q('[data-plugin="'+name+'"] '+role('updates-enable')))
  await click(role('updates-close'))
  const p=await installed(side)
  assert.ok(!p.enabled&&p.version===doc.version)
  evidence.packages.push({...checked.project,stamp:p.stamp,sha256:packed.sha256,contracts:checked.contracts})
  return p.stamp
}
async function toggle(side,enabled){
  const {name,stamp}=await installed(side)
  await ui.eval("import('./plugin-runtime.js').then(async m=>{m.publishCatalog(await m.changePlugin("+
    JSON.stringify({name,stamp,enabled})+'));return true})')
  assert.equal((await installed(side)).enabled,enabled)
}
async function choose(side,site,deny=false){
  const {selected,choices}=await need(side)
  const {plugin,stamp}=choices.find(p=>p.plugin==='meter-'+site)
  await click(role('updates'))
  await click('[data-plugin="meter-'+side+'"] '+role('updates-providers'))
  if(deny)app.denyNextReview('binding')
  await click('[data-candidate="'+plugin+'"] '+role('updates-bind'))
  await ui.wait(idle+'&&document.querySelector(".updates-status").textContent.length')
  const status=await ui.eval('document.querySelector(".updates-status").textContent')
  assert.match(status,deny?/未批准|取消/:/已选择/)
  await click(role('updates-close'))
  const current=(await need(side)).selected
  assert.deepEqual(current,deny?selected:{plugin,stamp})
  evidence.choices.push({side,selected,requested:{plugin,stamp},deny,current})
}
async function read(side,site,result){
  const target=q(button(side)),{name,stamp}=await installed(site)
  await ui.wait(target+'?.title.includes("注册结构已核对")')
  await click(button(side))
  await ui.wait(target+'?.textContent==='+JSON.stringify('读取已验证 · '+result))
  const title=await ui.eval(target+'.title')
  for(const part of ['meter-'+side+' → '+name,'sample.lab / meter v1',stamp,'本次读数　'+result])assert.ok(title.includes(part),title)
  const service=(await rpc('services.list')).find(s=>s.plugin===name&&s.stamp===stamp)
  assert.equal(service.registration,'verified')
  evidence.reads.push({side,name,stamp,result,instance:service.health.instance})
}
try{
  mkdirSync(kit)
  execFileSync('tar.exe',['-xf',archive,'-C',kit],opts)
  mkdirSync(output,{recursive:true})
  mkdirSync(path.join(dist,'plugins'),{recursive:true})
  const source=path.dirname(process.env.RMT_WORKBENCH_EXE)
  for(const file of ['rmt-workbench.exe','vcruntime140.dll','vcruntime140_1.dll','plugins/rmt-workbench-ui.zip'])
    copyFileSync(path.join(source,file),path.join(dist,file))
  assert.equal((await getTargets(port)).length,0)
  app=await launch({home,port,cwd:dist,executable:path.join(dist,'rmt-workbench.exe')})
  ui=app.main
  if(await ui.eval('document.body.classList.contains("collapsed")'))await click(role('sidebar-toggle'))
  const original=await install('north')
  for(const side of ['south','left','right'])await install(side)
  for(const side of ['north','south'])await toggle(side,true)
  await choose('left','north')
  await choose('right','south')
  for(const side of ['left','right'])await toggle(side,true)
  await read('left','north','north-1')
  await read('right','south','south-1')
  await toggle('north',false)
  await ui.wait('!'+q(button('left')))
  await read('right','south','south-2')
  await toggle('north',true)
  assert.equal((await installed('north')).stamp,original)
  await read('left','north','north-1')
  await toggle('north',false)
  await ui.wait('!'+q(button('left')))
  // The same identity and major version cannot grant a different operation scope.
  await install('north','1.0.1')
  await toggle('north',true)
  const missing=await need('left')
  assert.equal(missing.selected.stamp,original)
  assert.deepEqual(missing.choices.map(p=>p.plugin),['meter-south'])
  assert.ok(!await ui.eval('!!'+q(button('left'))))
  await click(role('updates'))
  await click('[data-plugin="meter-left"] '+role('updates-providers'))
  const warning=await ui.eval(q('.updates-body')+'.textContent')
  assert.match(warning,/原安装不可用，未改用其他提供方/)
  evidence.unavailable={selected:missing.selected,choices:missing.choices.map(p=>p.plugin)}
  await click(role('updates-close'))
  await toggle('north',false)
  const upgraded=await install('north','1.1.0')
  assert.notEqual(upgraded,original)
  await toggle('north',true)
  await read('right','south','south-3')
  assert.equal((await need('left')).selected.stamp,original)
  assert.ok(!await ui.eval('!!'+q(button('left'))))
  await toggle('left',false)
  await choose('left','north')
  await toggle('left',true)
  await read('left','north','new-1')
  const task=await until('provider task',async()=>(await rpc('tasks.snapshot')).active.find(t=>t.name==='North delivery'))
  assert.equal(task.source,'service:meter-north')
  await toggle('left',false)
  await choose('left','south',true)
  await choose('left','south')
  await toggle('left',true)
  await read('left','south','south-4')
  await read('right','south','south-5')
  const retained=(await rpc('tasks.snapshot')).active.find(t=>t.id===task.id)
  assert.equal(retained.source,task.source)
  assert.equal(new Set(evidence.reads.filter(r=>r.name==='meter-south').map(r=>r.instance)).size,1)
  assert.equal((await rpc('tasks.control',{...retained,action:'stop'})).dispatched,true)
  const ended=await until('provider stop',async()=>(await rpc('tasks.snapshot')).recent.find(t=>t.id===task.id))
  assert.equal(ended.source,task.source)
  assert.equal(ended.state,'stopped')
  evidence.task={id:task.id,source:task.source,afterSwitch:retained.source,state:ended.state}
  writeFileSync(path.join(output,'evidence.json'),JSON.stringify(evidence,null,2)+'\n')
  console.log('PASS independent service delivery, binding, stop, restore, upgrade and explicit switch',
    evidence.reads.map(r=>r.side+'='+r.result),evidence.task)
}catch(error){
  if(app)console.error(app.reviews.slice(-2),await ui.eval('document.body.innerText.slice(-900)').catch(()=>''),app.logs)
  throw error
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(base),path.resolve(os.tmpdir()))
    assert.ok(path.basename(base).startsWith('rmt-service-delivery-'))
    rmSync(base,{recursive:true,force:true,maxRetries:8,retryDelay:300})
  }
}
