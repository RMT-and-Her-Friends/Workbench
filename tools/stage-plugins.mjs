// Generate the same Agent Plugins 1.1.0 packages for development and release.
import {execFileSync} from 'node:child_process'
import {copyFileSync, existsSync, lstatSync, mkdirSync, readFileSync, writeFileSync} from 'node:fs'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {machine,runtimeFiles} from './windows-runtime.mjs'

const root = fileURLToPath(new URL('../', import.meta.url))
const schema = 'https://agent-plugins.org/schemas/1.1.0/'
const windows = process.platform === 'win32'
const builtins = JSON.parse(readFileSync(path.join(root,'packs','bundled.json'),'utf8'))
  .filter(({platform}) => platform === 'all' || (windows && platform === 'windows'))
  .sort((a,b) => a.stageOrder - b.stageOrder)

// Only update known artifacts. Refuse links into another plugin or user data.
export function directory(parent, name) {
  const dir = path.join(parent,name)
  const stat = lstatSync(dir,{throwIfNoEntry:false})
  if (!stat) mkdirSync(dir)
  else if (!stat.isDirectory()) throw new Error('Expected a plugin directory: ' + dir)
  return dir
}

export function destination(dir, name) {
  const file = path.join(dir,name)
  const stat = lstatSync(file,{throwIfNoEntry:false})
  if (stat && (!stat.isFile() || stat.nlink !== 1)) throw new Error('Unsafe output: ' + file)
  return file
}

export function stagePlugins(profile) {
  return stageNative(profile, 'plugins', builtins)
}

export function stageNative(profile, folder, packages) {
  const metadata = JSON.parse(execFileSync(process.env.CARGO || 'cargo',
    ['metadata','--format-version','1','--no-deps','--locked','--offline'],
    {cwd:root,encoding:'utf8',windowsHide:true}))
  const output = path.join(metadata.target_directory,profile)
  function binary(name) {
    const pkg = metadata.packages.find(p => p.name === name && p.targets.some(t =>
      t.name === name && t.kind.includes('bin')))
    if (!pkg) throw new Error('Missing binary package: ' + name)
    const exe = windows ? name + '.exe' : name
    if (!lstatSync(path.join(output,exe)).isFile()) throw new Error('Expected binary: ' + exe)
    return {name,version:pkg.version,exe}
  }
  const host = folder === 'plugins' ? binary('rmt-workbench') : undefined
  if (host && windows) {
    host.runtime = runtimeFiles(machine(path.join(output,host.exe))).map(source=>{
      const name = path.basename(source)
      const file = destination(output,name)
      if (!existsSync(file) || !readFileSync(file).equals(readFileSync(source))) copyFileSync(source,file)
      return name
    })
  }
  const plugins = directory(output,folder)
  const packs = packages.map(({name:packageName,displayName}) => {
    const pack = binary(packageName)
    const {name,version,exe} = pack
    const id = name.slice('rmt-'.length)
    const dir = directory(plugins,name)
    const bin = directory(dir,'bin')
    const source = path.join(output,exe)
    const target = destination(bin,exe)
    try {
      copyFileSync(source,target)
    } catch (error) {
      // Windows can keep the previous test process's executable mapped.
      // Only an identical binary already in place satisfies this build.
      if (!windows || error.code !== 'EBUSY' || !readFileSync(source).equals(readFileSync(target))) throw error
    }
    const manifest = {$schema:schema + 'plugin.schema.json', name, displayName, version}
    const hints = path.join(root,'packs',id,'macro.json')
    if (existsSync(hints)) manifest.extensions = {'local.rmt.workbench':JSON.parse(readFileSync(hints,'utf8'))}
    const servers = {$schema:schema + 'mcp.schema.json',
      mcpServers:{[id]:{type:'stdio', command:'./bin/' + exe}}}
    writeFileSync(destination(dir,'plugin.json'),JSON.stringify(manifest,null,2) + '\n')
    writeFileSync(destination(dir,'mcp.json'),JSON.stringify(servers,null,2) + '\n')
    return {...pack,dir,files:['plugin.json','mcp.json','bin/' + exe]}
  })
  console.log('Staged ' + packs.length + ' plugins in ' + path.relative(root,plugins))
  return {output,host,packs}
}

if (process.argv[1] && path.relative(process.argv[1],fileURLToPath(import.meta.url)) === '') {
  stagePlugins(process.argv.includes('--release') ? 'release' : 'debug')
}
