// Local project definition. A user or test harness grants the exact installed
// plugin stamp. Nothing in a plugin manifest can authorize a process.
import {realpathSync,readFileSync,readdirSync,mkdirSync} from 'node:fs'
import {execFileSync} from 'node:child_process'
import {fileURLToPath} from 'node:url'
import path from 'node:path'
import assert from 'node:assert/strict'
import {createServer} from 'node:net'

const cwd=realpathSync(fileURLToPath(new URL('../',import.meta.url)))
export function project(){
  return {cwd,stages:['build','test','package','accept'].map(name=>({
    name,exe:realpathSync(process.execPath),args:['tools/workbench-project.mjs',name],
    artifacts:name==='accept'?['app/rmt-workbench.exe','app/rmt-version.json']:[]
  }))}
}
async function stage(action){
  const output=process.env.RMT_BUILD_OUTPUT
  if(!output||path.resolve(process.env.CARGO_TARGET_DIR||'')!==path.join(output,'target'))throw Error('需要独立输出目录')
  // The spreadsheet conformance suite creates files beside its test binary.
  // Use a project-local target outside the application's protected data tree.
  const id=path.basename(output)
  if(!/^[a-f0-9]+-[a-f0-9]+-[a-f0-9]+$/i.test(id))throw Error('无效构建编号')
  const target=path.join(cwd,'target','project-'+id)
  mkdirSync(target,{recursive:true})
  if(realpathSync(target)!==target)throw Error('构建目录不能为目录链接')
  const env={...process.env,CARGO_TARGET_DIR:target,TEMP:target,TMP:target}
  for(const k of ['WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS','RMT_WORKBENCH_HOME','RMT_WORKBENCH_EXE','WEBVIEW2_USER_DATA_FOLDER'])delete env[k]
  const run=(exe,...args)=>execFileSync(exe,args,{cwd,env,stdio:'inherit',windowsHide:true})
  switch(action){
    case 'build':return run('cargo','build','--workspace','--locked','--features','distribution-test')
    case 'test':return run(process.execPath,'tools/verify.mjs','--quick')
    case 'package':
      // Cargo's test targets may have regenerated the default binaries.
      await stage('build')
      return run(process.execPath,'tools/package-windows.mjs','--debug','--test','--minimal')
    case 'accept':break
    default:throw Error('未知项目阶段')
  }
  const packages=path.join(output,'packages'),dir=path.join(output,'app')
  const zip=readdirSync(packages).find(n=>/^rmt-workbench-[\w.-]+\.zip$/.test(n))
  mkdirSync(dir)
  run(path.join(process.env.SystemRoot,'System32/tar.exe'),'-xf',path.join(packages,zip),'-C',dir)
  const {version,test}=JSON.parse(readFileSync(path.join(dir,'rmt-version.json')))
  assert.equal(test,true)
  const socket=createServer()
  await new Promise(resolve=>socket.listen(0,'127.0.0.1',resolve))
  const {port}=socket.address()
  await new Promise(resolve=>socket.close(resolve))
  const home=path.join(output,'acceptance')
  process.env.RMT_TEST_DISTRIBUTION="1"
  process.env.RMT_WORKBENCH_EXE=path.join(dir,"rmt-workbench.exe")
  const {launch}=await import('../tests/helpers/windows.mjs')
  const executable=path.join(dir,'rmt-workbench.exe')
  const app=await launch({home,executable,port})
  try{
    const image=execFileSync('pwsh.exe',['-NoProfile','-Command','(Get-Process -Id '+app.child.pid+').Path'],{encoding:'utf8',windowsHide:true}).trim()
    assert.equal(realpathSync(image),realpathSync(executable))
    const data=await app.main.eval("import('./protocol.js').then(m=>m.request('tools.catalog'))")
    assert.equal(data.host.version,version)
    assert.equal(path.resolve(data.pluginDir),path.resolve(home,'plugins'))
    console.log(JSON.stringify({image,version,home}))
  }finally{await app.close()}
}
if(process.argv[1]&&path.resolve(process.argv[1])===fileURLToPath(import.meta.url)){
  if(process.argv[2])await stage(process.argv[2])
  else console.log(JSON.stringify(project(),null,2))
}
