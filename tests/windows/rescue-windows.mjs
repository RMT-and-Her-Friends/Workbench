// 程序目录内没有外壳、任务中心或任何业务插件。所有数据和进程都在验收目录内。
import assert from 'node:assert/strict'
import {copyFileSync,existsSync,mkdirSync,mkdtempSync,readFileSync,writeFileSync} from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import {installBackground} from '../helpers/background-fixture.mjs'
import {launch,until} from '../helpers/windows.mjs'

assert.match(process.env.RMT_ARCHITECTURE_DESKTOP||'',/^RmtArchitecture-/)
const dir=mkdtempSync(path.join(os.tmpdir(),'rmt-rescue-'))
const home=path.join(dir,'profile')
mkdirSync(home)
const source=path.dirname(process.env.RMT_WORKBENCH_EXE)
for(const file of ['rmt-workbench.exe','vcruntime140.dll','vcruntime140_1.dll'])
  if(existsSync(path.join(source,file)))copyFileSync(path.join(source,file),path.join(dir,file))
const executable=path.join(dir,'rmt-workbench.exe')
const plugin=installBackground(home)
const policy=path.join(home,'plugins.permissions.json')
const mode=modes=>({deny:false,restricted:[],unresolved:[],modes})
const original={stamp:'a'.repeat(64),default:mode({view:'approve'}),tools:{}}
writeFileSync(policy,JSON.stringify({version:3,plugins:{'previous-tool':original}}))
const app=await launch({home,port:9568,executable,recovery:true})
const ui=expr=>app.main.eval(expr)
const call=(method,params={})=>ui("import('./protocol.js').then(m=>m.request("+JSON.stringify(method)+","+JSON.stringify(params)+"))")
const click=async selector=>{
  const element='document.querySelector('+JSON.stringify(selector)+')'
  await app.main.wait(element+'?.disabled===false')
  await ui(element+'.click();true')
}
try{
  assert.equal((await call('updates.status')).ui.recovery,true)
  assert.equal(await ui("!!document.querySelector('#approvals button')"),true,'无外壳时仍须能管理已保存的授权')
  await click('#approvals button')
  await click('#approvals [data-confirm]')
  await until('核对工具授权撤回',async()=>JSON.parse(readFileSync(policy)).plugins['previous-tool'].default.modes.view==='prompt')
  const entry=(await call('tools.catalog')).plugins.find(p=>p.name===plugin)
  await call('plugins.setEnabled',{name:plugin,stamp:entry.stamp,enabled:true})
  const active=async()=>(await call('tasks.snapshot')).active
  const held=await until('等待服务启动',async()=>(await active()).find(t=>t.name==='离线传输验证'))
  await click('#refresh')
  await app.main.wait("document.querySelector('#tasks').textContent.includes('离线传输验证')")
  await app.main.wait("document.querySelector('#services').textContent.includes('echo') && !document.querySelector('#refresh').disabled")
  await click('#tasks button')
  await until('等待原任务停止',async()=>!(await active()).some(t=>t.id===held.id&&t.source===held.source))
  await app.main.wait("!document.querySelector('#tasks button')")
  const service=async()=>(await call('services.list')).find(s=>s.name==='echo')
  const original=(await service()).health.instance
  assert.ok(original)
  await click('#services button')
  await click('#services [data-cancel]')
  await app.main.wait("!document.querySelector('#services [data-cancel]')")
  assert.equal((await service()).health.instance,original)
  assert.deepEqual(await active(),[])
  await click('#services button')
  await click('#services [data-confirm]')
  await until('恢复后出现新的服务连接',async()=>{
    const {health,background}=await service()
    return health.instance&&health.instance!==original&&background==='ready'
  })
  assert.equal(app.reviews.filter(r=>r.kind==='recovery').length,1)
  assert.deepEqual(await active(),[],'重新连接不能重放已完成的后台任务')
  await app.main.wait("document.querySelector('#services').textContent.includes('响应正常')")
  console.log('恢复页撤回授权、停止任务、取消恢复及经可信确认重连通过，原任务未重放')
}finally{
  await app.close()
}
