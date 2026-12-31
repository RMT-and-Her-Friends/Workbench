import assert from 'node:assert/strict'
import {execFileSync,spawn} from 'node:child_process'
import {createHash} from 'node:crypto'
import {once} from 'node:events'
import {existsSync,mkdirSync,mkdtempSync,readFileSync,readdirSync,rmSync,writeFileSync} from 'node:fs'
import {tmpdir,release} from 'node:os'
import path from 'node:path'
import {createInterface} from 'node:readline'

const temp=mkdtempSync(path.join(tmpdir(),'rmt-trial-test-'))
const kit=path.join(temp,'kit'),studio=path.join(temp,'studio'),control=path.join(temp,'control')
const source=path.join(temp,'项目'),cli=path.join(kit,'rmt.mjs')
const archive='dist/rmt-plugin-kit-1.1.0-windows.zip'
const digest=file=>createHash('sha256').update(readFileSync(file)).digest('hex')
const evidence={windows:release(),node:process.version,kit:digest(archive),runs:[]}
const save=(file,data)=>writeFileSync(file,JSON.stringify(data,null,2))
const exec=(...args)=>execFileSync(process.execPath,[cli,...args],{cwd:temp,windowsHide:true})
const snapshot=()=>readdirSync(control,{recursive:true,withFileTypes:true}).filter(e=>e.isFile()).map(e=>{
  const file=path.join(e.parentPath,e.name)
  return [path.relative(control,file),digest(file)]
}).sort()
function unpack(zip,dir){
  mkdirSync(dir)
  execFileSync('tar.exe',['-xf',zip,'-C',dir],{windowsHide:true})
}
const env={...process.env,RMT_WORKBENCH_HOME:control,RMT_AI_KEY:'fixture',
  RMT_INPUT_TEST:'fixture',WEBVIEW2_USER_DATA_FOLDER:path.join(control,'webview')}
let proc,lines,exit
function start(exe,args,environment=env){
  proc=spawn(exe,args,{cwd:temp,env:environment,windowsHide:true,stdio:['pipe','pipe','inherit']})
  exit=once(proc,'exit')
  lines=createInterface({input:proc.stdout})[Symbol.asyncIterator]()
}
async function next(){
  let timer
  try{
    const timeout=new Promise((_,reject)=>{timer=setTimeout(()=>reject(Error('等待试运行回执超时')),45000)})
    for(;;){
      const {value,done}=await Promise.race([lines.next(),timeout])
      assert.ok(!done,'缺少回执')
      if(value.startsWith('{'))return JSON.parse(value)
    }
  }finally{clearTimeout(timer)}
}
const send=data=>proc.stdin.write(JSON.stringify(data)+'\n')
const previous=new Set()
function record(step,result){
  console.log(step,result)
  evidence.runs.push({step,...result})
  if(result.session){
    assert.match(result.session,/^rmt-ui-trial-[a-f0-9]{32}$/)
    for(const id of previous)assert.ok(!existsSync(path.join(tmpdir(),id)),'旧试运行尚未清理')
    previous.add(result.session)
    const profile=path.join(tmpdir(),result.session,'profile')
    assert.ok(existsSync(path.join(profile,'webview')))
    assert.ok(!existsSync(path.join(profile,'macros')))
  }
}
async function meter(step,title){
  const result=await next()
  record(step,result)
  assert.equal(result.stage,'已激活')
  assert.equal(result.mounts,1)
  assert.equal(result.visible,1)
  assert.deepEqual(result.plugins,[{name:'task-meter',displayName:title,version:'1.0.0',loaded:true,stage:'已激活',subscriptions:1}])
}
async function end(){
  proc.stdin.end()
  assert.equal((await exit)[0],0)
  for(const id of previous)assert.ok(!existsSync(path.join(tmpdir(),id)))
}
try{
  unpack(archive,kit)
  unpack('dist/plugin-studio-1.4.0.zip',studio)
  for(const file of ['plugins/task-meter/plugin.json','macros/library.json','permissions.json','triggers.json']){
    mkdirSync(path.dirname(path.join(control,file)),{recursive:true})
    save(path.join(control,file),{fixture:true})
  }
  evidence.before=snapshot()
  exec('init',source)
  const main=path.join(source,'main.js'),manifest=path.join(source,'plugin.json')
  const code=readFileSync(main,'utf8'),doc=JSON.parse(readFileSync(manifest))
  start(process.execPath,[cli,'trial',source])
  await meter('源码目录','任务计数')
  doc.displayName='重载后的计数'
  save(manifest,doc)
  proc.stdin.write('\n')
  await meter('标题重载',doc.displayName)
  writeFileSync(main,'export function activate(){throw Error("invalid fixture")}')
  proc.stdin.write('\n')
  const failed=await next()
  record('无效入口',failed)
  assert.equal(failed.stage,'激活失败')
  assert.equal(failed.mounts,0)
  writeFileSync(main,code)
  proc.stdin.write('\n')
  await meter('修复重载',doc.displayName)
  proc.stdin.write('q\n')
  await end()
  exec('pack',source)
  const zip=path.join(source,'task-meter-1.0.0.zip')
  evidence.zip=digest(zip)
  start(process.execPath,[cli,'trial',zip,path.join(kit,'examples/blank')])
  const withDependency=await next()
  record('ZIP 与指定测试依赖',withDependency)
  assert.equal(withDependency.stage,'已激活')
  assert.deepEqual(withDependency.plugins.map(p=>p.name).sort(),['draft-board','task-meter'])
  assert.equal(withDependency.plugins.find(p=>p.name==='task-meter').displayName,doc.displayName)
  assert.equal(withDependency.mounts,2)
  assert.equal(withDependency.visible,2)
  await end()

  const service=path.join(studio,'bin/packager.exe')
  start(service,['--serve'],{SystemRoot:env.SystemRoot,TEMP:env.TEMP,TMP:env.TMP,PATH:env.PATH})
  send({service:'studiozip',api:1})
  assert.equal((await next()).op,'ready')
  const files={'plugin.json':JSON.stringify(doc),'main.js':code}
  send({id:1,method:'studiozip.trial',params:{files}})
  const reply=await next()
  assert.ok(reply.value,JSON.stringify(reply))
  record('开发助手服务',reply.value)
  assert.equal(reply.value.stage,'已激活')
  send({id:2,method:'studiozip.stop',params:{}})
  assert.equal((await next()).value,true)
  send({shutdown:true})
  await end()

  doc.extensions['local.rmt.workbench'].frontend.permissions.push('tasks.control')
  save(manifest,doc)
  exec('pack',source)
  start(process.execPath,[cli,'trial',zip])
  const denied=await next()
  record('额外权限',denied)
  assert.equal(denied.stage,'受阻')
  assert.match(denied.detail,/权限/)
  doc.extensions['local.rmt.workbench'].runtimeService={api:1,script:'main.js'}
  save(manifest,doc)
  execFileSync('tar.exe',['-a','-cf',zip,'plugin.json','main.js'],{cwd:source,windowsHide:true})
  proc.stdin.write('\n')
  const native=await next()
  record('本机入口',native)
  assert.equal(native.stage,'受阻')
  assert.match(native.detail,/本机程序/)
  await end()
  evidence.after=snapshot()
  assert.deepEqual(evidence.after,evidence.before)
  save('dist/plugin-trial-evidence.json',evidence)
  console.log('PASS 临时安装已清理，对照环境未变化')
}finally{
  proc?.stdin.end()
  if(exit)await exit
  rmSync(temp,{recursive:true,force:true})
}
