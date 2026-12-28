// Package the same release executables for the workbench and standalone clients.
import {execFileSync} from 'node:child_process'
import {mkdirSync} from 'node:fs'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {stageOptional} from './stage-optional.mjs'
import {stagePlugins} from './stage-plugins.mjs'
import {machine} from './windows-runtime.mjs'

if (process.platform !== 'win32') throw new Error('Build these archives on Windows')
const cwd = fileURLToPath(new URL('../', import.meta.url))
const optional = process.argv.includes('--optional')
const {output,host,packs} = optional ? stageOptional('release') : stagePlugins('release')
const dist = path.join(cwd,'dist')
const tar = path.join(process.env.SystemRoot,'System32','tar.exe')
const plugins = path.join(dist,'plugins')
mkdirSync(plugins,{recursive:true})

const arch = machine(path.join(output,host?.exe ?? packs[0].exe))
function bundle(pkg, dir, entries) {
  const zip = path.join(dir,`${pkg.name}-${pkg.version}-windows-${arch}.zip`)
  execFileSync(tar,['-a','-cf',zip,...entries],{cwd,windowsHide:true})
  console.log(path.relative(cwd,zip))
}
// The staging tree can also contain developer plugins and private files.
// Always archive the explicit generated files, never the whole directory.
if (optional) {
  for (const pack of packs) bundle(pack,plugins,['-C',pack.dir,...pack.files])
  process.exit(0)
}
const entries = ['README.md','packs/README.md','-C',output,host.exe,...host.runtime]
for (const pack of packs) {
  if (machine(path.join(pack.dir,'bin',pack.exe)) !== arch) throw new Error('Mixed architectures for ' + pack.name)
  bundle(pack,plugins,['-C',path.join(cwd,'packs'),'README.md','-C',pack.dir,...pack.files])
  entries.push(...pack.files.map(file => 'plugins/' + pack.name + '/' + file))
}
bundle(host,dist,entries)
