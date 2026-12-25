import { existsSync } from 'node:fs'
import { cp, mkdir, rm, stat } from 'node:fs/promises'
import { spawnSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import path from 'node:path'
import * as esbuild from 'esbuild'

const here = path.dirname(fileURLToPath(import.meta.url))
const root = path.resolve(here, '..')
const fixture = path.join(here, 'fixture')
const id = 'test.conformance'
const out = path.join(root, 'dist', 'extensions', id)
const build = path.join(root, 'dist', '.build')
const pkgDir = path.join(root, 'dist', 'packages')
const pkg = path.join(pkgDir, `${id}.rmtpkg`)
const platform = `${process.platform}-${process.arch}`
if (platform !== 'win32-x64') throw new Error('Conformance fixture currently targets Windows x86_64 only.')

for (const file of [
  path.join(root, 'sdk-ts', 'dist', 'index.js'),
  path.join(root, 'sdk-ui', 'dist', 'index.js'),
  path.join(root, 'node_modules', 'lexe', 'vendor', 'lexe-windows-x64.exe'),
]) {
  if (!existsSync(file)) throw new Error(`Missing build input ${path.relative(root, file)}. Run npm run build:sdk && npm run build:ui first.`)
}

await rm(out, { recursive: true, force: true })
await mkdir(path.join(out, 'ui'), { recursive: true })
await cp(path.join(fixture, 'extension.json'), path.join(out, 'extension.json'))
await cp(path.join(fixture, 'i18n'), path.join(out, 'i18n'), { recursive: true })
for (const name of ['index.html', 'style.css']) {
  await cp(path.join(fixture, 'ui', name), path.join(out, 'ui', name))
}
await cp(path.join(root, 'sdk', 'workbench.js'), path.join(out, 'ui', 'workbench.js'))
await esbuild.build({
  entryPoints: [path.join(fixture, 'src', 'ui.ts')],
  outfile: path.join(out, 'ui', 'app.js'),
  bundle: true,
  format: 'esm',
  platform: 'browser',
  target: 'es2022',
  legalComments: 'none',
  logLevel: 'warning',
})

await mkdir(build, { recursive: true })
const backendBundle = path.join(build, `${id}.backend.mjs`)
await esbuild.build({
  entryPoints: [path.join(fixture, 'src', 'backend.ts')],
  outfile: backendBundle,
  bundle: true,
  format: 'esm',
  platform: 'node',
  target: 'es2022',
  legalComments: 'none',
  logLevel: 'warning',
})
const exe = path.join(out, 'bin', 'windows-x86_64', 'conformance-backend.exe')
await mkdir(path.dirname(exe), { recursive: true })
const lexe = path.join(root, 'node_modules', 'lexe', 'vendor', 'lexe-windows-x64.exe')
const compiled = spawnSync(lexe, ['compile', backendBundle, exe, '--executable'], { stdio: 'inherit' })
if (compiled.status !== 0) throw new Error('Lexe compile failed')
await rm(backendBundle, { force: true })

await mkdir(pkgDir, { recursive: true })
await rm(pkg, { force: true })
const cargo = process.env.CARGO || (
  existsSync(path.join(process.env.USERPROFILE, '.cargo', 'bin', 'cargo.exe'))
    ? path.join(process.env.USERPROFILE, '.cargo', 'bin', 'cargo.exe')
    : 'cargo'
)
const packed = spawnSync(cargo, [
  'run', '--locked', '--no-default-features', '--bin', 'workbench-pack', '--',
  path.relative(root, out), path.relative(root, pkg),
], { cwd: root, stdio: 'inherit' })
if (packed.status !== 0) throw new Error('workbench-pack failed')
const size = await stat(exe)
process.stdout.write(`built ${id}: backend ${(size.size / 1024 / 1024).toFixed(1)} MiB -> ${path.relative(root, out)}\n`)
