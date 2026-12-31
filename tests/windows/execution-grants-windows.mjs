// Confirm the platform's actual decisions in a private distribution-test
// profile. No service is started on the interactive desktop.
import assert from 'node:assert/strict'
import {existsSync} from 'node:fs'
import {mkdtemp,readFile,rm} from 'node:fs/promises'
import {createServer} from 'node:net'
import os from 'node:os'
import path from 'node:path'
import {launch} from '../helpers/windows.mjs'
import {workspaceManagement} from '../helpers/workspace-management.mjs'

assert.match(process.env.RMT_ARCHITECTURE_DESKTOP||'',/^RmtArchitecture-/)
const socket=createServer()
await new Promise((resolve,reject)=>socket.once('error',reject).listen(0,'127.0.0.1',resolve))
const {port}=socket.address()
await new Promise(resolve=>socket.close(resolve))
const temp=path.resolve(os.tmpdir())
const home=await mkdtemp(path.join(temp,'rmt-execution-'))
const preferences=async()=>JSON.parse(await readFile(path.join(home,'plugins.enabled.json'),'utf8'))
let app
const ui=expr=>app.main.eval(expr)
const call=(method,params={})=>ui("import('./protocol.js').then(m=>m.request("+JSON.stringify(method)+","+JSON.stringify(params)+").catch(e=>({failure:e.detail||e.message})))")
const wait=expr=>app.main.wait(expr,{timeout:12000})
const row=name=>'document.querySelector(".update-row[data-plugin='+name+']")'
async function click(role,scope='document'){
  const button=scope+'?.querySelector("[data-role='+role+']")'
  await wait(button+'?.getClientRects().length&&!'+button+'.disabled')
  await ui(button+'.click();true')
}
try{
  app=await launch({home,port,approveStartup:false})
  assert.equal(app.startupReviews.length,1,JSON.stringify(app.logs))
  const review=app.startupReviews[0]
  assert.equal(review.approved,false)
  const {plugins}=await call('tools.catalog')
  assert.ok(plugins.length>=6)
  assert.deepEqual(review.names,plugins.map(p=>p.name).sort(),JSON.stringify(app.logs))
  for(const p of plugins){
    assert.equal(p.enabled,false,p.name)
    assert.equal(p.pendingReview,'proposed',p.name)
    assert.ok(review.text.includes(p.name+' '+p.version+' · '+p.stamp.slice(0,12)))
  }
  for(const scope of ['API_KEY','后台启动','服务私有资料','全局快捷键','当前系统用户权限'])
    assert.ok(review.text.includes(scope),scope)
  assert.deepEqual(await call('services.list'),[])
  assert.equal(await ui("document.querySelectorAll('iframe[data-workspace]').length"),0)
  assert.ok(!existsSync(path.join(home,'plugin-files')))
  assert.ok(!existsSync(path.join(home,'plugin-data','v1-rmt-macro-service')))
  const original=await preferences()
  assert.match(original['rmt-macro-service'],/^pending\.v1\//)
  const fake=await call('plugins.approvePending',{items:plugins.map(({name,stamp})=>({name,stamp})),approved:true})
  assert.ok(fake.failure)
  assert.deepEqual(await preferences(),original)
  assert.equal(app.startupReviews.length,1)
  await app.close()
  console.log('PASS refusal leaves a usable shell, no services, no private service copy and no workspace activation')
  app=await launch({home,port})
  assert.equal(app.startupReviews.length,0,'must not nag after cancellation')
  await click('updates')
  await click('updates-stay-off',row('rmt-island'))
  await wait(row('rmt-island')+'?.textContent.includes("已停用")')
  await click('updates-close')
  assert.equal((await preferences())['rmt-island'],'off')
  await workspaceManagement(app).reviewPending()
  assert.equal(app.startupReviews.length,1,JSON.stringify(app.logs))
  assert.equal(app.startupReviews[0].approved,true)
  assert.deepEqual(app.startupReviews[0].names,review.names.filter(name=>name!=='rmt-island'))
  const accepted=await preferences()
  for(const p of (await call('tools.catalog')).plugins){
    assert.equal(p.enabled,p.name!=='rmt-island',p.name)
    assert.equal(p.pendingReview,null)
    assert.equal(accepted[p.name],!p.enabled?'off':(p.runtimeService?.background?'run-background.v1/':'run.v1/')+p.stamp)
  }
  await app.main.workspace('rmt-macro')
  await app.close()
  console.log('PASS explicit retry activates only the reviewed revisions and preserves an opt-out')
  app=await launch({home,port})
  assert.deepEqual(app.startupReviews,[])
  assert.deepEqual(await preferences(),accepted)
  assert.equal((await call('tools.catalog')).plugins.find(p=>p.name==='rmt-island').enabled,false)
  await workspaceManagement(app).toggle('rmt-island',true)
  assert.equal(app.reviews.filter(r=>r.kind==='enable'&&r.text.includes('rmt-island')).length,1)
  assert.match((await preferences())['rmt-island'],/^run\.v1\//)
  console.log('PASS exact receipts survive restart, individual enable still goes through a native decision')
}finally{
  await app?.close()
  if(path.dirname(home)===temp&&path.basename(home).startsWith('rmt-execution-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:220})
}
