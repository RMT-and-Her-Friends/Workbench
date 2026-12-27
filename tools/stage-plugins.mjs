// Generate the same Agent Plugins 1.1.0 packages for development and release.
import {execFileSync} from 'node:child_process'
import {copyFileSync, existsSync, lstatSync, mkdirSync, readFileSync, writeFileSync} from 'node:fs'
import path from 'node:path'
import {fileURLToPath} from 'node:url'

const root = fileURLToPath(new URL('../', import.meta.url))
const schema = 'https://agent-plugins.org/schemas/1.1.0/'
const windows = process.platform === 'win32'
const builtins = {basic:'基础工具', conversation:'任务协作', files:'文件'}
if (windows) Object.assign(builtins, {
  desktop:'窗口与取色', input:'键鼠输入', vision:'图像识别', ocr:'文字识别', uia:'控件树', terminal:'终端'
})

// Only update known artifacts. Refuse links into another plugin or user data.
function directory(parent, name) {
  const dir = path.join(parent,name)
  const stat = lstatSync(dir,{throwIfNoEntry:false})
  if (!stat) mkdirSync(dir)
  else if (!stat.isDirectory()) throw new Error('Expected a plugin directory: ' + dir)
  return dir
}

function destination(dir, name) {
  const file = path.join(dir,name)
  const stat = lstatSync(file,{throwIfNoEntry:false})
  if (stat && (!stat.isFile() || stat.nlink !== 1)) throw new Error('Unsafe output: ' + file)
  return file
}

export function stagePlugins(profile) {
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
  const host = binary('rmt-workbench')
  const plugins = directory(output,'plugins')
  const packs = Object.entries(builtins).map(([id,displayName]) => {
    const pack = binary('rmt-' + id)
    const {name,version,exe} = pack
    const dir = directory(plugins,name)
    const bin = directory(dir,'bin')
    copyFileSync(path.join(output,exe),destination(bin,exe))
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
