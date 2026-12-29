import { spawnSync } from 'node:child_process'
import { existsSync,readdirSync } from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const root = fileURLToPath(new URL('../', import.meta.url))
const release = process.argv.includes('--release')

function run(command, ...args) {
  const result = spawnSync(command, args, { cwd: root, stdio: 'inherit', windowsHide: true })
  if (result.error) throw result.error
  if (result.status !== 0) process.exit(result.status ?? 1)
}

function checkScripts(dir) {
  for (const entry of readdirSync(path.join(root,dir), {withFileTypes:true})) {
    const file=path.join(dir,entry.name)
    if (entry.isDirectory() && entry.name!=='node_modules' && entry.name!=='target') checkScripts(file)
    if (entry.isFile() && /\.m?js$/.test(entry.name)) run(process.execPath,'--check',file)
  }
}
for (const dir of ['ui','conformance','tools','sdk','packs']) checkScripts(dir)
run(process.execPath,'--test','conformance/ci-result.test.mjs','conformance/service-sdk.test.mjs','conformance/organize-rules.test.mjs',
  'conformance/tool-definition.test.mjs','conformance/tool-selection.test.mjs','conformance/drafts.test.mjs',
  'conformance/contributions.test.mjs','conformance/source-policy.test.mjs',
  'conformance/editor-state.test.mjs','conformance/workbench-state.test.mjs','conformance/commands.test.mjs',
  'conformance/windows-runtime.test.mjs','conformance/release-keys.test.mjs',
  'conformance/widgets.test.mjs','conformance/text-utils.test.mjs','conformance/view-actions.test.mjs',
  'conformance/action-compose.test.mjs','conformance/action-links.test.mjs','conformance/palette.test.mjs',
  'conformance/task-service.test.mjs','conformance/workbench-sdk.test.mjs','conformance/service-contracts.test.mjs','conformance/package-ui.test.mjs','conformance/clipboard-links.test.mjs',
  'conformance/expand.test.mjs','conformance/history.test.mjs','conformance/fields.test.mjs','conformance/window-binding.test.mjs','conformance/calendar.test.mjs',
  'conformance/assist.test.mjs','conformance/launcher.test.mjs','packs/browser/runtime.test.mjs','packs/browser/records.test.mjs',
  'conformance/package-graph.test.mjs','conformance/package-resources.test.mjs',
  'conformance/version-diff.test.mjs','conformance/plugin-impact.test.mjs',
  'conformance/legacy-import.test.mjs','conformance/legacy-steps.test.mjs',
  'conformance/timeline.test.mjs','conformance/playback.test.mjs',
  'conformance/selection.test.mjs','conformance/paste-check.test.mjs','conformance/groups.test.mjs',
  'conformance/step-find.test.mjs','conformance/variable-links.test.mjs','conformance/variable-rename.test.mjs',
  'conformance/replace-fields.test.mjs','conformance/replace-change.test.mjs')
const cargo = process.env.CARGO || 'cargo'
run(cargo, 'fmt', '--all', '--', '--check')
run(cargo, 'test', '--workspace', '--locked', '--all-targets')
run(cargo, 'clippy', '--workspace', '--locked', '--all-targets', '--', '-D', 'warnings')
if (!process.argv.includes('--quick')) {
  run(cargo, 'build', '--workspace', '--locked', ...(release ? ['--release'] : []))
  run(process.execPath,'tools/stage-plugins.mjs',...(release ? ['--release'] : []))
  run(process.execPath,'conformance/mcp-interop.mjs',...(release ? [] : ['--debug']))
  if (process.platform === 'win32') {
    process.env.RMT_WORKBENCH_EXE = path.join(root, 'target', release ? 'release' : 'debug', 'rmt-workbench.exe')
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
    run(process.execPath, 'conformance/library-find-windows.mjs')
    run(process.execPath, 'conformance/replace-windows.mjs')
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
    if (process.argv.includes('--automation')) {
      run(process.execPath, 'conformance/automation-windows.mjs')
      run(process.execPath, 'conformance/record-windows.mjs')
    }
    run(process.execPath, 'conformance/single-instance-windows.mjs')
  }
}
