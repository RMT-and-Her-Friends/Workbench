// 在没有插件目录的宿主中，通过同一条标准输入连接完成多次查询。
import assert from 'node:assert/strict'
import {execFileSync,spawnSync} from 'node:child_process'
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

// 普通独立插件仅安装到本次临时资料。管理入口必须先给出可核对的安装修订。
const name='text-utils'
cpSync(new URL('../packs/examples/text-utils/',import.meta.url),path.join(home,'plugins',name),{recursive:true})
function manage(...frames){
  const input=frames.map(([method,params],id)=>JSON.stringify({id,method,params})).join('\n')+'\n'
  const processResult=spawnSync(path.join(root,'rmt-workbench.exe'),['--headless'],{
    cwd:root,input,encoding:'utf8',timeout:12000,windowsHide:true,env:{...process.env,RMT_WORKBENCH_HOME:home}
  })
  assert.equal(processResult.status,0,processResult.stderr)
  return processResult.stdout.trim().split(/\r?\n/).map(line=>{
    const reply=JSON.parse(line)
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
