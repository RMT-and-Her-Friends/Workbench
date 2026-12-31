import { spawnSync } from 'node:child_process'
import { appendFileSync,existsSync } from 'node:fs'
import path from 'node:path'
import { parseArgs } from 'node:util'
import { root,changes,docsOnly,pluginPath,readBaseJSON,select,cargoArgs } from './checks/test-scope.mjs'

const {values:flags}=parseArgs({options:{
  changed:{type:'boolean'},plugin:{type:'string'},plan:{type:'boolean'},
  quick:{type:'boolean'},release:{type:'boolean'},automation:{type:'boolean'}
}})
const {release,plan,changed}=flags
// Manual plugin runs cannot narrow the checks on a push or pull request.
const plugin=flags.plugin??(changed&&process.env.GITHUB_EVENT_NAME==='workflow_dispatch'
  ?process.env.RMT_CI_PLUGIN||undefined:undefined)

function run(command, ...args) {
  const result = spawnSync(command, args, { cwd: root, stdio: 'inherit', windowsHide: true })
  if (result.error) throw result.error
  if (result.status !== 0) process.exit(result.status ?? 1)
}

const files=plugin!==undefined?[pluginPath(plugin)]:
  changed?changes(process.env.RMT_TEST_BASE,process.env.GITHUB_ACTIONS):null
const scope=select(files,readBaseJSON(process.env.RMT_TEST_BASE||'HEAD'))
const cargo=process.env.CARGO||'cargo'
// The workflow plans before installing a Rust toolchain. Only the actual
// test step needs Cargo to expand the reverse dependency graph.
if(plan&&process.env.GITHUB_OUTPUT){
  const docs=docsOnly(files)
  console.log(docs?'仅文档':scope.all?'全部模块':'按改动选测',scope.check.length,'个脚本',scope.tests.length,'个测试文件')
  appendFileSync(process.env.GITHUB_OUTPUT,'docs_only='+docs+'\nrust='+!!scope.rust.length+'\n')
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
  'tools/checks/check-scripts.mjs',...scope.check)
if(scope.tests.length)run(process.execPath,'--test',...scope.tests)
if(targets.length){
  run(process.execPath,'tools/check-service-boundaries.mjs')
  run(cargo,'fmt',...(targets[0]==='--workspace'?['--all']:targets),'--','--check')
  run(cargo,'test',...targets,'--locked','--all-targets')
  run(cargo,'clippy',...targets,'--locked','--all-targets','--','-D','warnings')
}
if (!flags.quick&&!changed&&plugin===undefined) {
  run(cargo, 'build', '--workspace', '--locked', ...(release ? ['--release'] : []))
  run(process.execPath,'tools/stage-plugins.mjs','--verify-pins',...(release ? ['--release'] : []))
  const output=path.resolve(root,process.env.CARGO_TARGET_DIR||'target',release?'release':'debug')
  process.env.RMT_WORKBENCH_EXE=path.join(output,process.platform==='win32'?'rmt-workbench.exe':'rmt-workbench')
  run(process.execPath,'tests/integration/mcp-interop.mjs',...(release ? [] : ['--debug']))
  if (process.platform === 'win32') {
    run(process.execPath, 'tests/windows/source-policy-windows.mjs')
    run(process.execPath, 'tests/windows/macro-upgrade-windows.mjs')
    run(process.execPath, 'tests/windows/onboarding-windows.mjs')
    run(process.execPath, 'tests/windows/task-center-windows.mjs')
    run(process.execPath, 'tests/windows/task-plugin-windows.mjs')
    run(process.execPath, 'tests/windows/workspace-plugins-windows.mjs')
    run(process.execPath, 'tests/windows/commands-windows.mjs')
    run(process.execPath, 'tests/windows/journal-windows.mjs')
    run(process.execPath, 'tests/windows/action-windows.mjs')
    run(process.execPath, 'tests/windows/expand-windows.mjs')
    run(process.execPath, 'tests/windows/history-windows.mjs')
    run(process.execPath, 'tests/windows/batch-windows.mjs')
    run(process.execPath, 'tests/windows/group-windows.mjs')
    run(process.execPath, 'tests/windows/find-windows.mjs')
    run(process.execPath, 'tests/windows/palette-windows.mjs')
    run(process.execPath, 'tests/windows/plugins-windows.mjs')
    run(process.execPath, 'tests/windows/compatibility-windows.mjs')
    run(process.execPath, 'tests/windows/updates-windows.mjs')
    if(existsSync(path.join(root,'packs/browser/node_modules/playwright-core/package.json')))
      run(process.execPath, 'tests/windows/plugin-runtime-windows.mjs')
    else console.log('SKIP plugin runtime E2E needs optional browser dependencies')
    run(process.execPath, 'tests/windows/views-windows.mjs')
    run(process.execPath, 'tests/windows/parallel-macros-windows.mjs')
    run(process.execPath, 'tests/windows/flows-windows.mjs')
    run(process.execPath, 'tests/windows/conditions-windows.mjs')
    run(process.execPath, 'tests/windows/debug-windows.mjs')
    run(process.execPath, 'tests/windows/variables-windows.mjs')
    run(process.execPath, 'tests/windows/data-windows.mjs')
    run(process.execPath, 'tests/windows/workflow-windows.mjs')
    run(process.execPath, 'tests/windows/window-tools-windows.mjs')
    run(process.execPath, 'tests/windows/system-actions-windows.mjs')
    run(process.execPath, 'tests/windows/calendar-windows.mjs')
    run(process.execPath, 'tests/windows/phase2-windows.mjs')
    run(process.execPath, 'tests/windows/timeline-windows.mjs')
    run(process.execPath, 'tests/windows/versions-windows.mjs')
    run(process.execPath, 'tests/windows/reference-baseline-windows.mjs')
    run(process.execPath, 'tests/windows/reference-flows-windows.mjs')
    run(process.execPath, 'tests/windows/recovery-windows.mjs')
    run(process.execPath, 'tests/windows/trigger-gate-windows.mjs')
    run(process.execPath, 'tests/windows/packages-windows.mjs')
    run(process.execPath, 'tests/windows/package-dependencies-windows.mjs')
    run(process.execPath, 'tests/windows/launcher-windows.mjs')
    run(process.execPath, 'tests/windows/p1-desktop-windows.mjs')
    run(process.execPath, 'tests/windows/p1-services-windows.mjs')
    run(process.execPath, 'tests/windows/interaction-windows.mjs')
    run(process.execPath, 'tests/windows/p2-windows.mjs')
    run(process.execPath, 'tests/windows/variable-links-windows.mjs')
    run(process.execPath, 'tests/windows/control-windows.mjs')
    run(process.execPath, 'tests/windows/calls-windows.mjs')
    run(process.execPath, 'tests/windows/tasks-windows.mjs')
    run(process.execPath, 'tests/windows/errors-windows.mjs')
    run(process.execPath, 'tests/windows/uia-windows.mjs')
    run(process.execPath, 'tests/windows/organize-windows.mjs')
    // Real mouse and keyboard input is opt-in, even for a private fixture.
    if (flags.automation) {
      run(process.execPath, 'tests/windows/record-windows.mjs')
    }
    run(process.execPath, 'tests/windows/single-instance-windows.mjs')
  }
}
