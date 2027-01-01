// The review fixture is restricted to test builds with a temporary profile.
// Keep its build artifacts separate from both normal debug and release output.
import {spawnSync} from 'node:child_process'
import {mkdirSync,readFileSync} from 'node:fs'
import path from 'node:path'
import {parseArgs} from 'node:util'
import {architectureTarget,root} from './checks/test-scope.mjs'

if(process.platform!=='win32')throw Error('工作台窗口验收需要 Windows 和 WebView2')
const {values:flags}=parseArgs({options:{
  isolated:{type:'boolean'},'desktop-check':{type:'boolean'},suite:{type:'string'},'checks-only':{type:'boolean'},
  'close-without-tray':{type:'boolean'},'upgrade-from':{type:'string'},'upgrade-to':{type:'string'},'online-upgrade':{type:'boolean'},'minimal-upgrade':{type:'boolean'},'full-upgrade':{type:'boolean'}
}})
// Build scripts are executable files. A Windows checkout can have a low
// integrity label that propagates to target/. Use a per-checkout temp cache
// without changing permissions on source files or the user's regular target.
const target=architectureTarget(flags.isolated)
if(!flags.isolated)console.log('Architecture cache',target)
const temp=path.join(target,'tmp')
mkdirSync(temp,{recursive:true})
const env={...process.env,CARGO_TARGET_DIR:target,TEMP:temp,TMP:temp,
  CARGO_BUILD_JOBS:'1',RUST_TEST_THREADS:'1',CARGO_PROFILE_DEV_DEBUG:'0'}
const node=process.execPath
function execute(command,...args){
  console.log('RUN',path.basename(command),...args)
  const result=spawnSync(command,args,{cwd:root,env,stdio:'inherit',windowsHide:true})
  if(result.error)throw result.error
  return result.status??1
}
function run(...args){
  const code=execute(...args)
  if(code!==0)process.exit(code)
}

// windowsHide alone only hides the console. A real WebView can still take
// focus, so put the entire process tree on a private, non-input desktop.
// A long-running manual/soak check must not lock the ordinary test launcher.
const suffix=env.RMT_TASK_ROUNDS?'-rounds':env.RMT_PHYSICAL_DIR?'-physical':env.RMT_BACKGROUND_SECONDS?'-background':''
const desktop=path.join(target,'ArchitectureDesktop'+suffix+'.exe')
const cargo=env.CARGO||'cargo'
if(!flags.isolated){
  const compiler=path.join(env.SystemRoot,'Microsoft.NET','Framework64','v4.0.30319','csc.exe')
  run(compiler,'/nologo','/utf8output','/target:exe','/out:'+desktop,path.join(root,'tests','helpers','ArchitectureDesktop.cs'))
  env.RMT_ARCHITECTURE_MODE=flags['desktop-check']?'check':flags['checks-only']?'checks':
    flags['close-without-tray']?'no-tray':'normal'
  if(flags['upgrade-from']||flags['upgrade-to']){
    if(!flags['upgrade-from']||!flags['upgrade-to'])throw Error('请同时提供起始和目标测试包目录')
    if(flags['full-upgrade']&&flags['minimal-upgrade'])throw Error('请分别运行两种发行验收')
    env.RMT_ARCHITECTURE_MODE=flags['full-upgrade']?'full-upgrade':flags['minimal-upgrade']?'minimal-upgrade':flags['online-upgrade']?'online-upgrade':'upgrade'
    env.RMT_TEST_PREVIOUS=path.resolve(flags['upgrade-from'])
    env.RMT_TEST_CANDIDATE=path.resolve(flags['upgrade-to'])
  }
  if(flags.suite)env.RMT_TEST_SUITE=flags.suite
  else delete env.RMT_TEST_SUITE
  run(desktop,node)
  process.exit(0)
}
run(desktop,'--check')
if(env.RMT_ARCHITECTURE_MODE==='check')process.exit(0)
if(['upgrade','online-upgrade','minimal-upgrade','full-upgrade'].includes(env.RMT_ARCHITECTURE_MODE)){
  Object.assign(env,{RMT_TEST_DISTRIBUTION:'1',RMT_REVIEW_FIXTURES:'1'})
  const mode=env.RMT_ARCHITECTURE_MODE
  let suite='distribution-upgrade'
  if(mode==='upgrade')suite='upgrade-recovery'
  if(mode==='online-upgrade'){
    suite=env.RMT_TEST_SUITE||'platform-upgrade'
    if(!['distribution','platform-upgrade'].includes(suite))throw Error('未知在线升级场景 '+suite)
  }
  env.RMT_TEST_SUITE=suite
  run(node,'tests/distribution/'+suite+'-windows.mjs',env.RMT_TEST_PREVIOUS,env.RMT_TEST_CANDIDATE)
  process.exit(0)
}
if(env.RMT_ARCHITECTURE_MODE==='checks'){
  run(node,'tools/verify.mjs','--quick')
  const host=['--locked','-p','rmt-workbench','--bin','rmt-workbench']
  run(cargo,'check',...host,'--no-default-features')
  run(cargo,'clippy',...host,'--features','architecture-e2e','--','-D','warnings')
  run(cargo,'test',...host,'--features','architecture-e2e','review::fixture::')
  process.exit(0)
}
run(node,'tools/check-service-boundaries.mjs')
// Build fault-injection services separately. Restage the ordinary build before UI tests.
if(!env.RMT_TEST_SUITE)run(node,'tests/integration/commit-recovery.mjs')
run(cargo,'build','--workspace','--locked','--features','architecture-e2e')
run(node,'tools/stage-plugins.mjs')
const exe=path.join(target,'debug','rmt-workbench.exe')
const binary=readFileSync(exe)
if(!binary.includes('RMT-DISTRIBUTION-TEST-V1')||!binary.includes('RMT-ARCHITECTURE-REVIEW-V1'))
  throw Error('需要带有独立审批测试通道的调试构建，已停止窗口验收')
Object.assign(env,{RMT_WORKBENCH_EXE:exe,RMT_TEST_DISTRIBUTION:'1',RMT_REVIEW_FIXTURES:'1'})
const suites=['headless','rescue','execution-grants','independent-plugin','delegation','operation-evidence','errors','service-scheduling','service-bindings','workspace-resilience','service-replacement','platform','compact-shell','workspace-plugins',
  'recovery','task-center','task-plugin','trigger-gate','macro-access','macro-snapshot','macro-archive','macro-providers','macro-move','macro-upgrade','source-policy','journal','compatibility','flows','plugins','local-advisors']
// 这些用例已有常规验证入口，也允许在独立桌面按需单跑，避免默认重复执行。
const standalone=['organize','agent-delivery','agent-macro','typed-workspace','task-delivery','install-preview','update-recovery','offline-tool','service-delivery','action-delivery','import-diagnostics','capability-consent','scheduled-archive','headless-tasks','views','conditions','calls','parallel-macros','p2','build-service']
const suite=env.RMT_TEST_SUITE
const selected=suite?suite.split(','):suites
for(const name of selected)if(!suites.includes(name)&&!standalone.includes(name))throw Error('未知验收场景 '+name)
if(!suite){
  run(node,'tests/integration/mcp-interop.mjs','--debug')
}
const failed=[]
for(const name of selected){
  // A review fixture may only recognize the exact scenario in this process.
  env.RMT_TEST_SUITE=name
  const args=[]
  if(name==='platform'){
    run(cargo,'build','--locked','-p','rmt-service-sdk','--example','admitted_task')
    run(node,'tests/integration/native-admission.mjs')
  }
  if(name==='task-center')args.push('--reconnect','--panel-only')
  if(execute(node,'tests/windows/'+name+'-windows.mjs',...args)!==0)failed.push(name)
  if(name==='delegation'){
    run(cargo,'build','--locked','-p','rmt-service-sdk','--example','delegated_relay')
    if(execute(node,'tests/windows/delegation-windows.mjs','--native')!==0)failed.push('delegation (Rust)')
  }
}
if(failed.length)throw Error('验收失败 '+failed.join(', '))
