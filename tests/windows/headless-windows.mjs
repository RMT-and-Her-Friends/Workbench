import {installBackground} from '../helpers/background-fixture.mjs'
// 在没有插件目录的宿主中，通过同一条标准输入连接完成多次查询。
import assert from 'node:assert/strict'
import {createInterface} from 'node:readline'
import {once} from 'node:events'
import {execFileSync,spawn,spawnSync} from 'node:child_process'
import {copyFileSync,cpSync,existsSync,writeFileSync,mkdirSync,mkdtempSync,readFileSync} from 'node:fs'
import os from 'node:os'
import path from 'node:path'

const root=mkdtempSync(path.join(os.tmpdir(),'rmt-no-ui-'))
const home=path.join(root,'home')
mkdirSync(home)
const source=path.dirname(process.env.RMT_WORKBENCH_EXE)
const pair=process.env.RMT_PACKAGE_PAIR
if(pair){
  const dir=process.env.RMT_MIN_DIR||path.join(pair,'minimal')
  const meta=JSON.parse(readFileSync(path.join(dir,'rmt-version.json')))
  assert.equal(meta.test,true)
  assert.equal(meta.distribution.shell,null)
  assert.match(meta.version,/^\d+\.\d+\.\d+[-.a-zA-Z0-9]*$/)
  assert.ok(['x64','x86','arm64'].includes(meta.arch))
  const zip=path.join(dir,'rmt-workbench-'+meta.version+'-windows-'+meta.arch+'.zip')
  execFileSync(path.join(process.env.SystemRoot,'System32','tar.exe'),['-xf',zip,'-C',root,'rmt-workbench.exe','vcruntime140.dll',...(meta.arch==='x86'?[]:['vcruntime140_1.dll']),'rmt-version.json'])
  // 旧完整安装遗留的受管目录不得在最小发行中被当成默认业务插件。
  cpSync(path.join(source,'plugins','rmt-basic'),path.join(root,'plugins','rmt-basic'),{recursive:true})
}else for(const file of ['rmt-workbench.exe','vcruntime140.dll','vcruntime140_1.dll']){
  if(existsSync(path.join(source,file)))copyFileSync(path.join(source,file),path.join(root,file))
}
const commands=['host.status','plugins.list','tasks.snapshot','host.exit']
const input=commands.map((method,id)=>JSON.stringify({id,method})).join('\n')+'\n'
const run=spawnSync(path.join(root,'rmt-workbench.exe'),['--headless'],{
  cwd:root,input,encoding:'utf8',timeout:12000,windowsHide:true,env:{...process.env,RMT_WORKBENCH_HOME:home}
})
if(run.error)throw run.error
assert.equal(run.status,0,run.stderr)
const results=run.stdout.trim().split(/\r?\n/).map(line=>JSON.parse(line))
assert.deepEqual(results.map(r=>r.id),[0,1,2,3])
assert.equal(results[0].result.mode,'headless')
assert.equal(results[0].result.minimal,!!pair)
assert.deepEqual(results[1].result,[])
if(pair)assert.ok(existsSync(path.join(root,'plugins','rmt-basic','plugin.json')))
assert.deepEqual(results[2].result.active,[])
assert.equal(results[3].result.exiting,true)
assert.equal(existsSync(path.join(home,'webview')),false)
console.log(pair?'最小宿主未加载或删除旧版遗留插件':'无界面宿主在缺少业务包和外壳时完成状态、插件、任务查询与退出')

function invoke(...args){
  return spawnSync(path.join(root,'rmt-workbench.exe'),['--headless',...args],{
    cwd:root,input:'',encoding:'utf8',timeout:12000,windowsHide:true,env:{...process.env,RMT_WORKBENCH_HOME:home}
  })
}
const discovery=invoke('commands.list','--json')
assert.equal(discovery.status,0,discovery.stderr)
const methods=JSON.parse(discovery.stdout).result
assert.ok(methods.some(m=>m.method==='services.list'&&!m.available))
assert.ok(methods.some(m=>m.method==='plugins.disable'&&m.available))
assert.match(invoke('commands.list').stdout,/host\.status/)
const unavailable=invoke('services.list','--json')
assert.equal(unavailable.status,1)
assert.match(JSON.parse(unavailable.stdout).error,/host\.start/)
assert.equal(existsSync(path.join(home,'webview')),false)

{
  const target={scope:'platform',operation:'host.status'}
  const arg={target:'状态'}
  const [catalog,bind,direct,through,removed,after]=exchangeCommands([['commands.list'],['commands.alias',{name:'状态',target}],['commands.invoke',{target}],['commands.invoke',arg],['commands.alias',{name:'状态',target:null}],['commands.invoke',arg]])
  assert.deepEqual(catalog.result.find(item=>item.method==='host.status').target,target)
  assert.equal(bind.error,undefined)
  assert.equal(through.result.mode,'headless')
  assert.deepEqual(direct.result,through.result)
  assert.ok(removed.result)
  assert.ok(after.error)
  console.log('平台完整目标、中文别名、解除别名均通过')
}
// 普通独立插件仅安装到本次临时资料。管理入口必须先给出可核对的安装修订。
const name='text-utils'
cpSync(new URL('../../packs/examples/text-utils/',import.meta.url),path.join(home,'plugins',name),{recursive:true})
function exchangeCommands(frames){
  const input=frames.map(([method,params],id)=>JSON.stringify({id,method,params})).join('\n')+'\n'
  const processResult=spawnSync(path.join(root,'rmt-workbench.exe'),['--headless'],{
    cwd:root,input,encoding:'utf8',timeout:12000,windowsHide:true,env:{...process.env,RMT_WORKBENCH_HOME:home}
  })
  assert.equal(processResult.status,0,processResult.stderr)
  return processResult.stdout.trim().split(/\r?\n/).map(line=>JSON.parse(line))
}
function manage(...frames){
  return exchangeCommands(frames).map(reply=>{
    assert.ok(!reply.error,reply.error)
    return reply.result
  })
}
const [review]=manage(['plugins.inspect',{name}])
assert.equal(review.name,name)
assert.match(review.stamp,/^[0-9a-f]{64}$/)
const [decision,after]=manage(['plugins.disable',{name,stamp:review.stamp}],['plugins.list'])
assert.equal(decision.enabled,false)
assert.equal(after.find(p=>p.name===name).enabled,false)
assert.equal(JSON.parse(readFileSync(path.join(home,'plugins.enabled.json')))[name],'off')
assert.equal(manage(['plugins.inspect',{name}])[0].enabled,false)
assert.ok(existsSync(path.join(home,'plugins',name,'plugin.json')))
assert.equal(existsSync(path.join(home,'webview')),false)
console.log('无界面查看独立安装、按修订停用、同会话及重启后核对通过')

// 完全离线的管理入口能核对和撤回旧安装的工具批准，无需重新启动插件。
const policy=path.join(home,'plugins.permissions.json')
const mode=modes=>({deny:false,restricted:[],unresolved:[],modes})
const entry={stamp:review.stamp,default:mode({view:'approve'}),tools:{
  'local/echo':{definition:'a'.repeat(64),policy:mode({view:'writes'})}
}}
writeFileSync(policy,JSON.stringify({version:3,plugins:{[name]:entry}}))
const [saved]=manage(['tools.approvals'])
assert.equal(saved.length,2)
const selected=saved.find(row=>row.tool==='local/echo')
assert.equal(selected.stamp,review.stamp)
assert.equal(selected.source,'view')
assert.equal(selected.mode,'writes')
const [revoked,remaining]=manage(['tools.revoke',selected],['tools.approvals'])
assert.equal(revoked.mode,'prompt')
assert.deepEqual(remaining,saved.filter(row=>!row.tool))
assert.deepEqual(manage(['tools.approvals'])[0],remaining)
const updated=JSON.parse(readFileSync(policy)).plugins[name]
assert.deepEqual(updated.default,entry.default)
assert.equal(updated.tools['local/echo'].policy.modes.view,'prompt')
assert.equal(existsSync(path.join(home,'webview')),false)
console.log('无界面核对和撤回单项授权，重启保留插件默认策略')

// 一次性批准真实第三方安装。关闭恢复窗口后，由无界面宿主运行同一份已授权的服务。
const {launch,until}=await import('../helpers/windows.mjs')
const executable=path.join(root,'rmt-workbench.exe')
const serviceName=installBackground(home)
const app=await launch({executable,home,port:9497,recovery:true})
try{
  const plugin=(await app.main.eval("import('./protocol.js').then(m=>m.request('tools.catalog'))")).plugins.find(p=>p.name===serviceName)
  assert.ok(plugin)
  await app.main.eval("import('./protocol.js').then(m=>m.request('plugins.setEnabled',"+JSON.stringify({name:serviceName,stamp:plugin.stamp,enabled:true})+"))")
}finally{await app.close()}
const child=spawn(executable,['--headless'],{cwd:root,windowsHide:true,timeout:35000,
  env:{...process.env,RMT_WORKBENCH_HOME:home},stdio:['pipe','pipe','inherit']})
const done=once(child,'exit')
const stream=createInterface({input:child.stdout})[Symbol.asyncIterator]()
let serial=0
async function exchange(method,params){
  const id=++serial
  child.stdin.write(JSON.stringify({id,method,params})+'\n')
  const line=await stream.next()
  assert.equal(line.done,false)
  const reply=JSON.parse(line.value)
  assert.equal(reply.id,id)
  return reply
}
async function ask(method,params){
  const reply=await exchange(method,params)
  assert.ok(!reply.error,reply.error)
  return reply.result
}
try{
  assert.equal((await ask('host.start')).running,true)
  const available=await ask('commands.list')
  assert.ok(available.some(m=>m.method==='services.list'&&m.available))
  assert.ok(available.some(m=>m.method==='plugins.disable'&&!m.available))
  const services=await ask('services.list')
  assert.ok(services.some(s=>s.name==='echo'||s.id==='echo'),JSON.stringify(services))
  const job=await until('等待后台服务登记任务',async()=>(await ask('tasks.snapshot')).active.find(t=>t.name==='离线传输验证'))
  assert.equal(job.native,true)
  await until('等待原服务初始化回执',async()=>(await ask('services.list')).some(s=>s.plugin===serviceName&&s.background==='ready'))
  const commands=(await ask('commands.list')).find(m=>m.method==='commands.invoke')?.commands
  assert.ok(commands,'应通过命令目录发现已获批准服务的只读操作')
  const fromEcho=commands.filter(c=>c.target.plugin===serviceName)
  assert.deepEqual(fromEcho.map(c=>c.target.operation),['query'])
  const [{target}]=fromEcho
  assert.equal(target.publisher,'example.org')
  assert.equal(target.contractId,'echo')
  assert.equal(target.service,'echo')
  const params={text:'独立服务'}
  assert.deepEqual(await ask('commands.invoke',{target,params}),{text:'已收到 独立服务'})
  await ask('commands.alias',{name:'回声',target})
  assert.deepEqual(await ask('commands.invoke',{target:'回声',params}),{text:'已收到 独立服务'})
  assert.match((await exchange('commands.invoke',{target,params:{text:7}})).error,/参数/)
  assert.ok((await exchange('commands.invoke',{target:{...target,operation:'say'},params})).error)
  console.log('独立服务只读命令经契约发现、调用和参数校验通过')
  const second=invoke('host.status','--json')
  assert.ifError(second.error)
  assert.equal(second.status,1)
  assert.match(second.stderr,/已有宿主正在使用此账户/)
  assert.ok((await ask('tasks.snapshot')).active.some(t=>t.id===job.id&&t.source===job.source))
  console.log('第二个管理进程被拒绝，原会话的后台任务仍在运行')
  assert.equal((await ask('tasks.control',{id:job.id,source:job.source,action:'stop'})).dispatched,true)
  await until('等待后台任务结束',async()=>!(await ask('tasks.snapshot')).active.some(t=>t.id===job.id))
  await ask('host.exit')
  console.log('无界面宿主按已批准的安装启动真实服务，任务登记、定向停止和退出通过')
}finally{
  child.stdin.end()
  const [code]=await done
  assert.equal(code,0)
}
