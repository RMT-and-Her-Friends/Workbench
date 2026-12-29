// The review fixture is restricted to test builds with a temporary profile.
// Keep its build artifacts separate from both normal debug and release output.
import {spawnSync} from 'node:child_process'
import {createHash} from 'node:crypto'
import {tmpdir} from 'node:os'
import {mkdirSync,readFileSync} from 'node:fs'
import path from 'node:path'
import {parseArgs} from 'node:util'
import {root} from './test-scope.mjs'

if(process.platform!=='win32')throw Error('工作台窗口验收需要 Windows 和 WebView2')
const {values:flags}=parseArgs({options:{
  isolated:{type:'boolean'},'desktop-check':{type:'boolean'},'checks-only':{type:'boolean'},
  'close-without-tray':{type:'boolean'}
}})
// Build scripts are executable files. A Windows checkout can have a low
// integrity label that propagates to target/. Use a per-checkout temp cache
// without changing permissions on source files or the user's regular target.
const cache='rmt-architecture-'+createHash('sha256').update(root).digest('hex').slice(0,12)
const target=flags.isolated?process.env.CARGO_TARGET_DIR:path.join(tmpdir(),cache)
if(!target||!path.isAbsolute(target)||path.basename(target)!==cache)
  throw Error('缺少独立构建目录')
if(!flags.isolated)console.log('Architecture cache',target)
const temp=path.join(target,'tmp')
mkdirSync(temp,{recursive:true})
const env={...process.env,CARGO_TARGET_DIR:target,TEMP:temp,TMP:temp,
  CARGO_BUILD_JOBS:'1',RUST_TEST_THREADS:'1',CARGO_PROFILE_DEV_DEBUG:'0'}
const node=process.execPath
function run(command,...args){
  console.log('RUN',path.basename(command),...args)
  const result=spawnSync(command,args,{cwd:root,env,stdio:'inherit',windowsHide:true})
  if(result.error)throw result.error
  if(result.status!==0)process.exit(result.status??1)
}

// windowsHide alone only hides the console. A real WebView can still take
// focus, so put the entire process tree on a private, non-input desktop.
const desktop=path.join(target,'ArchitectureDesktop.exe')
const cargo=env.CARGO||'cargo'
if(!flags.isolated){
  const compiler=path.join(env.SystemRoot,'Microsoft.NET','Framework64','v4.0.30319','csc.exe')
  run(compiler,'/nologo','/utf8output','/target:exe','/out:'+desktop,path.join(root,'conformance','ArchitectureDesktop.cs'))
  env.RMT_ARCHITECTURE_MODE=flags['desktop-check']?'check':flags['checks-only']?'checks':
    flags['close-without-tray']?'no-tray':'normal'
  run(desktop,node)
  process.exit(0)
}
run(desktop,'--check')
if(env.RMT_ARCHITECTURE_MODE==='check')process.exit(0)
if(env.RMT_ARCHITECTURE_MODE==='checks'){
  run(node,'tools/verify.mjs','--quick')
  const host=['--locked','-p','rmt-workbench','--bin','rmt-workbench']
  run(cargo,'check',...host,'--no-default-features')
  run(cargo,'clippy',...host,'--features','architecture-e2e','--','-D','warnings')
  run(cargo,'test',...host,'--features','architecture-e2e','review::fixture::')
  process.exit(0)
}
run(node,'tools/check-service-boundaries.mjs')
run(cargo,'build','--workspace','--locked','--features','architecture-e2e')
run(node,'tools/stage-plugins.mjs')
const exe=path.join(target,'debug','rmt-workbench.exe')
const binary=readFileSync(exe)
if(!binary.includes('RMT-DISTRIBUTION-TEST-V1')||!binary.includes('RMT-ARCHITECTURE-REVIEW-V1'))
  throw Error('需要带有独立审批测试通道的调试构建，已停止窗口验收')
Object.assign(env,{RMT_WORKBENCH_EXE:exe,RMT_TEST_DISTRIBUTION:'1',RMT_REVIEW_FIXTURES:'1'})
run(node,'conformance/native-cancellation.mjs')
run(node,'conformance/mcp-interop.mjs','--debug')
for(const name of ['service-scheduling','service-replacement','platform','workspace-plugins',
  'recovery','drafts','task-center','trigger-gate','macro-access','source-policy','journal']){
  const args=[]
  if(name==='drafts'&&env.RMT_ARCHITECTURE_MODE==='no-tray')args.push('--close-without-tray')
  if(name==='task-center')args.push('--reconnect','--panel-only')
  run(node,'conformance/'+name+'-windows.mjs',...args)
}
