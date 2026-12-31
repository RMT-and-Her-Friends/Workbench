import { spawnSync } from 'node:child_process'
import { appendFileSync,existsSync } from 'node:fs'
import path from 'node:path'
import { parseArgs } from 'node:util'
import { root,changes,pluginPath,select,cargoArgs } from './test-scope.mjs'

const {values:flags}=parseArgs({options:{
  changed:{type:'boolean'},plugin:{type:'string'},plan:{type:'boolean'},
  quick:{type:'boolean'},release:{type:'boolean'},automation:{type:'boolean'}
}})
const {release,plugin,plan,changed}=flags

function run(command, ...args) {
  const result = spawnSync(command, args, { cwd: root, stdio: 'inherit', windowsHide: true })
  if (result.error) throw result.error
  if (result.status !== 0) process.exit(result.status ?? 1)
}

const files=plugin!==undefined?[pluginPath(plugin)]:
  changed?changes(process.env.RMT_TEST_BASE,process.env.GITHUB_ACTIONS):null
const scope=select(files)
const cargo=process.env.CARGO||'cargo'
// The workflow plans before installing a Rust toolchain. Only the actual
// test step needs Cargo to expand the reverse dependency graph.
if(plan&&process.env.GITHUB_OUTPUT){
  appendFileSync(process.env.GITHUB_OUTPUT,'rust='+!!scope.rust.length+'\n')
  process.exit(0)
}
const targets=cargoArgs(scope,cargo)
const label=scope.all?'全部模块':plugin||'变更范围'
console.log(label+' · 语法 '+scope.check.length+' 个文件 · JS '+scope.tests.length+' 个测试文件 · Rust '+(targets.join(' ')||'跳过'))
if(plan){
  console.log(scope.tests.join('\n'))
  process.exit(0)
}
if(scope.check.length)run(process.execPath,'--experimental-vm-modules','--disable-warning=ExperimentalWarning',
  'tools/check-scripts.mjs',...scope.check)
if(scope.tests.length)run(process.execPath,'--test',...scope.tests)
if(targets.length){
  run(process.execPath,'tools/check-service-boundaries.mjs')
  run(cargo,'fmt',...(targets[0]==='--workspace'?['--all']:targets),'--','--check')
  run(cargo,'test',...targets,'--locked','--all-targets')
  run(cargo,'clippy',...targets,'--locked','--all-targets','--','-D','warnings')
}
if (!flags.quick&&!changed&&plugin===undefined) {
  // 旧组合只在单独的验收输出中构建。产品与验收不能复用插件目录或宿主内置清单。
  process.env.CARGO_TARGET_DIR=path.resolve(root,process.env.CARGO_TARGET_DIR||'target','compatibility-tests')
  run(cargo, 'build', '--workspace', '--locked', ...(release ? ['--release'] : []))
  run(process.execPath,'tools/stage-plugins.mjs','--verify-pins',...(release ? ['--release'] : []))
  const output=path.resolve(root,process.env.CARGO_TARGET_DIR||'target',release?'release':'debug')
  process.env.RMT_WORKBENCH_EXE=path.join(output,process.platform==='win32'?'rmt-workbench.exe':'rmt-workbench')
  run(process.execPath,'conformance/native-cancellation.mjs',...(release ? ['--release'] : []))
  run(process.execPath,'conformance/mcp-interop.mjs',...(release ? [] : ['--debug']))
  if (process.platform === 'win32') {
    run(process.execPath,'conformance/stage-previous.mjs',...(release ? ['--release'] : []))
    run(process.execPath, 'conformance/ai-windows.mjs')
    run(process.execPath, 'conformance/ai-tools-windows.mjs')
    run(process.execPath, 'conformance/ai-recovery-windows.mjs')
    run(process.execPath, 'conformance/scope-baseline-windows.mjs')
    run(process.execPath, 'conformance/source-policy-windows.mjs')
    run(process.execPath, 'conformance/delivery-windows.mjs')
    run(process.execPath, 'conformance/upgrade-windows.mjs')
    run(process.execPath, 'conformance/macro-upgrade-windows.mjs')
    run(process.execPath, 'conformance/onboarding-windows.mjs')
    run(process.execPath, 'conformance/drafts-windows.mjs')
    run(process.execPath, 'conformance/task-center-windows.mjs')
    run(process.execPath, 'conformance/task-plugin-windows.mjs')
    run(process.execPath, 'conformance/workspace-plugins-windows.mjs')
    run(process.execPath, 'conformance/commands-windows.mjs')
    run(process.execPath, 'conformance/mcp-windows.mjs')
    run(process.execPath, 'conformance/journal-windows.mjs')
    run(process.execPath, 'conformance/action-windows.mjs')
    run(process.execPath, 'conformance/expand-windows.mjs')
    run(process.execPath, 'conformance/history-windows.mjs')
    run(process.execPath, 'conformance/batch-windows.mjs')
    run(process.execPath, 'conformance/group-windows.mjs')
    run(process.execPath, 'conformance/find-windows.mjs')
    run(process.execPath, 'conformance/palette-windows.mjs')
    run(process.execPath, 'conformance/plugins-windows.mjs')
    run(process.execPath, 'conformance/compatibility-windows.mjs')
    run(process.execPath, 'conformance/updates-windows.mjs')
    if(existsSync(path.join(root,'packs/browser/node_modules/playwright-core/package.json')))
      run(process.execPath, 'conformance/plugin-runtime-windows.mjs')
    else console.log('SKIP plugin runtime E2E needs optional browser dependencies')
    run(process.execPath, 'conformance/views-windows.mjs')
    run(process.execPath, 'conformance/parallel-macros-windows.mjs')
    run(process.execPath, 'conformance/flows-windows.mjs')
    run(process.execPath, 'conformance/conditions-windows.mjs')
    run(process.execPath, 'conformance/debug-windows.mjs')
    run(process.execPath, 'conformance/variables-windows.mjs')
    run(process.execPath, 'conformance/data-windows.mjs')
    run(process.execPath, 'conformance/workflow-windows.mjs')
    run(process.execPath, 'conformance/window-tools-windows.mjs')
    run(process.execPath, 'conformance/system-actions-windows.mjs')
    run(process.execPath, 'conformance/calendar-windows.mjs')
    run(process.execPath, 'conformance/phase2-windows.mjs')
    run(process.execPath, 'conformance/timeline-windows.mjs')
    run(process.execPath, 'conformance/versions-windows.mjs')
    run(process.execPath, 'conformance/reference-baseline-windows.mjs')
    run(process.execPath, 'conformance/reference-flows-windows.mjs')
    run(process.execPath, 'conformance/recovery-windows.mjs')
    run(process.execPath, 'conformance/trigger-gate-windows.mjs')
    run(process.execPath, 'conformance/packages-windows.mjs')
    run(process.execPath, 'conformance/package-dependencies-windows.mjs')
    run(process.execPath, 'conformance/launcher-windows.mjs')
    run(process.execPath, 'conformance/assist-windows.mjs')
    run(process.execPath, 'conformance/p1-desktop-windows.mjs')
    run(process.execPath, 'conformance/p1-services-windows.mjs')
    run(process.execPath, 'conformance/interaction-windows.mjs')
    run(process.execPath, 'conformance/p2-windows.mjs')
    run(process.execPath, 'conformance/variable-links-windows.mjs')
    run(process.execPath, 'conformance/control-windows.mjs')
    run(process.execPath, 'conformance/calls-windows.mjs')
    run(process.execPath, 'conformance/tasks-windows.mjs')
    run(process.execPath, 'conformance/errors-windows.mjs')
    run(process.execPath, 'conformance/uia-windows.mjs')
    run(process.execPath, 'conformance/organize-windows.mjs')
    // Real mouse and keyboard input is opt-in, even for a private fixture.
    if (flags.automation) {
      run(process.execPath, 'conformance/automation-windows.mjs')
      run(process.execPath, 'conformance/record-windows.mjs')
    }
    run(process.execPath, 'conformance/single-instance-windows.mjs')
  }
}
