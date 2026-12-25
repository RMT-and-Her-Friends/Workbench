import { existsSync, readdirSync } from 'node:fs'
import { cp, mkdir, readdir, rm, stat } from 'node:fs/promises'
import { spawnSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import path from 'node:path'
import * as esbuild from 'esbuild'

const here = path.dirname(fileURLToPath(import.meta.url))
const root = path.resolve(here, '..', '..')
const outputRoot = path.join(root, 'dist', 'extensions')
const buildRoot = path.join(root, 'dist', '.build')
const sdkEntry = path.join(root, 'sdk-ts', 'dist', 'index.js')
const workbenchBridge = path.join(root, 'sdk', 'workbench.js')

const platformTarget = {
  'win32-x64': 'windows-x86_64',
  'linux-x64': 'linux-x86_64',
  'linux-arm64': 'linux-aarch64',
  'darwin-x64': 'macos-x86_64',
  'darwin-arm64': 'macos-aarch64',
}[`${process.platform}-${process.arch}`]

if (!platformTarget) throw new Error(`Unsupported build host: ${process.platform}-${process.arch}`)
if (!existsSync(sdkEntry)) throw new Error('TypeScript SDK is not built. Run "npm run build:sdk" first.')
if (platformTarget !== 'windows-x86_64') {
  throw new Error('This release currently ships Windows x86_64 extension binaries and custom UI only.')
}

function lexeBinary() {
  const vendor = path.join(root, 'node_modules', 'lexe', 'vendor')
  const platformName = process.platform === 'win32' ? 'windows' : process.platform === 'darwin' ? 'darwin' : 'linux'
  const name = `lexe-${platformName}-${process.arch}`
  if (existsSync(vendor)) {
    const match = readdirSync(vendor).find(entry => entry.toLowerCase().startsWith(name.toLowerCase()))
    if (match) return path.join(vendor, match)
  }
  return null
}

async function compileExecutable(bundleFile, outputFile) {
  await mkdir(path.dirname(outputFile), { recursive: true })
  const compiler = lexeBinary()
  if (!compiler) throw new Error('Lexe compiler binary is missing. Run npm install.')
  const result = spawnSync(compiler, ['compile', bundleFile, outputFile, '--executable'], { stdio: 'inherit' })
  if (result.status !== 0) throw new Error(`Lexe compile failed for ${path.basename(outputFile)}`)
  if (!(await stat(outputFile)).size) throw new Error('Lexe produced an empty executable')
}

async function buildExtension({ id, dir, binary, ui = null }) {
  const source = path.join(here, dir)
  const out = path.join(outputRoot, id)
  await rm(out, { recursive: true, force: true })
  await mkdir(out, { recursive: true })
  await cp(path.join(source, 'extension.json'), path.join(out, 'extension.json'))
  await cp(path.join(source, 'i18n'), path.join(out, 'i18n'), { recursive: true })
  const schema = path.join(source, 'schema')
  if (existsSync(schema)) await cp(schema, path.join(out, 'schema'), { recursive: true })

  await mkdir(buildRoot, { recursive: true })
  const bundle = path.join(buildRoot, `${id}.backend.mjs`)
  await esbuild.build({
    entryPoints: [path.join(source, 'src', 'backend.ts')],
    outfile: bundle,
    bundle: true,
    format: 'esm',
    platform: 'node',
    target: 'es2022',
    legalComments: 'none',
    logLevel: 'warning',
  })
  const executableName = platformTarget.startsWith('windows-') ? `${binary}.exe` : binary
  const executable = path.join(out, 'bin', platformTarget, executableName)
  await compileExecutable(bundle, executable)

  if (ui) {
    const uiSource = path.join(source, 'ui')
    const uiOut = path.join(out, 'ui')
    await mkdir(uiOut, { recursive: true })
    for (const name of await readdir(uiSource)) {
      if (name === 'app.js' || name === 'workbench.js') continue
      await cp(path.join(uiSource, name), path.join(uiOut, name), { recursive: true })
    }
    await cp(workbenchBridge, path.join(uiOut, 'workbench.js'))
    await esbuild.build({
      entryPoints: [path.join(source, ui.entry)],
      outfile: path.join(uiOut, 'app.js'),
      bundle: true,
      format: 'esm',
      platform: 'browser',
      target: 'es2022',
      legalComments: 'none',
      logLevel: 'warning',
    })
  }

  const info = await stat(executable)
  process.stdout.write(`built ${id}: ${executableName} ${(info.size / 1024 / 1024).toFixed(1)} MiB -> ${path.relative(root, out)}\n`)
}

await rm(outputRoot, { recursive: true, force: true })
await rm(buildRoot, { recursive: true, force: true })

await buildExtension({ id: 'rmt.macro', dir: 'rmt.macro', binary: 'rmt-macro', ui: { entry: 'src/ui.ts' } })
await buildExtension({ id: 'rmt.macro.basic', dir: 'rmt.macro.basic', binary: 'rmt-macro-basic' })

await rm(buildRoot, { recursive: true, force: true })
