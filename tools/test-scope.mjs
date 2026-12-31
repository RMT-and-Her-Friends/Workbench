// null means the comparison is unavailable or a full check was requested.
// A known empty comparison is different: there is nothing to check.
import {execFileSync} from 'node:child_process'
import {createHash} from 'node:crypto'
import {existsSync,readFileSync,readdirSync,statSync} from 'node:fs'
import {tmpdir} from 'node:os'
import path from 'node:path'
import {fileURLToPath} from 'node:url'

export const root=fileURLToPath(new URL('../',import.meta.url))

// Test-only binaries must never replace the regular debug or release output.
// The private desktop redirects TEMP once inside this per-checkout directory.
export function architectureTarget(isolated=false,inherited=process.env.CARGO_TARGET_DIR){
  const name='rmt-architecture-'+createHash('sha256').update(root).digest('hex').slice(0,12)
  if(!isolated)return path.join(tmpdir(),name)
  if(!inherited||!path.isAbsolute(inherited)||path.basename(inherited)!==name)
    throw Error('缺少独立构建目录')
  return inherited
}

export function changes(base,ci,cwd=root){
  const git=(...args)=>execFileSync('git',args,{cwd,windowsHide:true,encoding:'utf8',
    stdio:['ignore','pipe','pipe']}).split('\0').filter(Boolean)
  const diff=['diff','--name-only','--no-renames','-z']
  try{
    // CI compares both ends of the push, or the PR base and tested merge.
    if(base||ci){
      if(!/^[a-f0-9]{40}$/.test(base)||/^0+$/.test(base))return null
      return git(...diff,base,'HEAD','--')
    }
    return [...git(...diff,'HEAD','--'),...git('ls-files','--others','--exclude-standard','-z')]
  }catch{
    console.warn('无法读取变更范围，将执行全部非桌面检查。')
    return null
  }
}

function scripts(dir){
  const files=[]
  for(const item of readdirSync(path.join(root,dir),{withFileTypes:true})){
    const file=dir+'/'+item.name
    if(item.isDirectory()&&!['node_modules','target','dist','.git'].includes(item.name))files.push(...scripts(file))
    if(item.isFile()&&/\.m?js$/.test(file))files.push(file)
  }
  return files
}

// Group tests by the plugin directories they load, including fixtures read
// with fs. Contracts exercised through a host adapter need extra coverage.
const contracts={
  'task-center':['task-service'],
  'workbench':['workbench-sdk','workbench-state','commands','lifecycle','service-bindings','service-contracts'],
  'macro-service':['service-sdk','service-contracts','task-service'],
  'macro-assistance':['service-contracts','service-sdk'],
  'macro-adapter':['service-contracts','service-sdk','model-settings'],
  'agent-service':['service-sdk','service-contracts','task-service'],
  'ai-service':['service-sdk','service-contracts','task-service'],
  'model-service':['service-sdk','service-contracts','model-settings'],
  'model-settings':['model-settings','workbench-sdk','package-ui'],
  'model-transport':['model-settings'],
}
const frontend=Object.keys(JSON.parse(readFileSync(path.join(root,'packs/frontend.json'))))
const isTest=file=>file.endsWith('.test.mjs')

export function pluginPath(name){
  if(!/^(?:examples\/)?[\w-]+$/.test(name)||
      !statSync(path.join(root,'packs',name),{throwIfNoEntry:false})?.isDirectory()){
    throw Error('找不到插件目录 packs/'+name)
  }
  return 'packs/'+name+'/'
}

export function select(files){
  const js=['conformance','tools','sdk','ui','packs'].flatMap(scripts).sort()
  const tests=js.filter(isTest)
  const full={all:true,check:js,tests,rust:['.']}
  if(files===null)return full
  const selected=new Set(),plugins=new Set(),rust=new Set()
  for(const file of files){
    if(/\.md$/i.test(file)||file.startsWith('docs/'))continue
    if(/^conformance\/[^/]+(?:\.test|-windows)\.mjs$/.test(file)){
      if(isTest(file)&&!js.includes(file))return full
      selected.add(file)
      continue
    }
    const match=/^packs\/(examples\/[^/]+|[^/]+)\//.exec(file)
    if(!match||file.endsWith('/Cargo.toml'))return full
    const id=match[1],dir='packs/'+id
    if(!existsSync(path.join(root,dir)))return full
    plugins.add(id)
    if(existsSync(path.join(root,dir,'Cargo.toml')))rust.add(dir)
    else if(file.endsWith('.rs'))return full
    if(id==='workbench'){
      rust.add('.')
      selected.add('conformance/package-ui.test.mjs')
    }
    if(frontend.includes('rmt-'+id)){
      selected.add('conformance/package-ui.test.mjs')
      if(file.endsWith('/plugin.json'))rust.add('.')
    }
    for(const test of contracts[id]??[])selected.add('conformance/'+test+'.test.mjs')
  }
  if(plugins.has('browser-view'))plugins.add('browser')
  for(const file of js){
    for(const id of plugins)if(file.startsWith('packs/'+id+'/'))selected.add(file)
  }
  if(plugins.size)for(const file of tests){
    const source=readFileSync(path.join(root,file),'utf8')
    for(const id of plugins)if(source.includes('packs/'+id+'/'))selected.add(file)
  }
  return {all:false,check:js.filter(f=>selected.has(f)),tests:tests.filter(f=>selected.has(f)),rust:[...rust]}
}

// Cargo package names can differ from folder names. Include reverse path
// dependencies, including optional and platform-specific consumers.
export function cargoArgs(scope,cargo){
  if(scope.all)return ['--workspace']
  if(!scope.rust.length)return []
  const {packages}=JSON.parse(execFileSync(cargo,
    ['metadata','--no-deps','--format-version','1','--offline','--locked'],
    {cwd:root,encoding:'utf8',windowsHide:true}))
  const dirs=new Map(packages.map(p=>[path.dirname(p.manifest_path),p.name]))
  const selected=new Set(scope.rust.map(dir=>path.resolve(root,dir)))
  if([...selected].some(dir=>!dirs.has(dir)))return ['--workspace']
  for(const dir of selected){
    for(const pkg of packages){
      if(pkg.dependencies.some(dep=>dep.path===dir))selected.add(path.dirname(pkg.manifest_path))
    }
  }
  return [...selected].map(dir=>dirs.get(dir)).sort().flatMap(name=>['-p',name])
}
