import { existsSync } from 'node:fs'
import { spawnSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import path from 'node:path'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const quick = process.argv.includes('--quick')
const npm = process.platform === 'win32'
  ? path.join(path.dirname(process.execPath), 'npm.cmd')
  : 'npm'
const cargo = process.env.CARGO || (
  process.platform === 'win32' && existsSync(path.join(process.env.USERPROFILE, '.cargo', 'bin', 'cargo.exe'))
    ? path.join(process.env.USERPROFILE, '.cargo', 'bin', 'cargo.exe')
    : 'cargo'
)

function run(label, command, args) {
  process.stdout.write(`\n== ${label} ==\n`)
  const result = spawnSync(command, args, {
    cwd: root,
    stdio: 'inherit',
    // Windows npm is a .cmd shim and cannot be spawned without a shell.
    shell: /\.(cmd|bat)$/i.test(command),
  })
  if (result.error) throw result.error
  if (result.status !== 0) process.exit(result.status ?? 1)
}

run('TypeScript SDK + UI SDK + macro tests', npm, ['test'])
run('Rust unit tests', cargo, ['test', '--locked', '--workspace'])
run('Rust lint', cargo, ['clippy', '--locked', '--workspace', '--all-targets', '--', '-D', 'warnings'])
run('Build desktop debug binary', cargo, ['build', '--locked'])
if (!quick) {
  run('Build and pack macro packages', npm, ['run', 'release:macro'])
  run('Real Workbench macro E2E', npm, ['run', 'test:macro:e2e'])
  run('Build platform conformance fixture', npm, ['run', 'build:conformance'])
  run('Real Workbench platform conformance E2E', npm, ['run', 'test:conformance:e2e'])
}
process.stdout.write('\nverify: ok\n')
