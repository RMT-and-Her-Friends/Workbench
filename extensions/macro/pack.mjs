import { existsSync, mkdirSync, rmSync } from 'node:fs'
import { spawnSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import path from 'node:path'

const here = path.dirname(fileURLToPath(import.meta.url))
const root = path.resolve(here, '..', '..')
const packages = path.join(root, 'dist', 'packages')
const cargo = process.env.CARGO || (
  process.platform === 'win32' && existsSync(path.join(process.env.USERPROFILE, '.cargo', 'bin', 'cargo.exe'))
    ? path.join(process.env.USERPROFILE, '.cargo', 'bin', 'cargo.exe')
    : 'cargo'
)

mkdirSync(packages, { recursive: true })
for (const id of ['rmt.macro', 'rmt.macro.basic']) {
  const source = path.join(root, 'dist', 'extensions', id)
  if (!existsSync(path.join(source, 'extension.json'))) {
    throw new Error(`Missing built extension ${id}. Run "npm run build" first.`)
  }
  const output = path.join(packages, `${id}.rmtpkg`)
  // The Workbench packer deliberately refuses to overwrite an existing archive.
  rmSync(output, { force: true })
  const result = spawnSync(cargo, [
    'run', '--locked', '--no-default-features', '--bin', 'workbench-pack',
    '--', path.relative(root, source), path.relative(root, output),
  ], { cwd: root, stdio: 'inherit' })
  if (result.status !== 0) process.exit(result.status ?? 1)
}
