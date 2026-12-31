// null means the comparison is unavailable or a full check was requested.
// A known empty comparison is different: there is nothing to check.
import {execFileSync} from 'node:child_process'
import {createHash} from 'node:crypto'
import {existsSync,readFileSync,readdirSync,statSync} from 'node:fs'
import {tmpdir} from 'node:os'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {isDeepStrictEqual} from 'node:util'

export const root=fileURLToPath(new URL('../../',import.meta.url))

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
  'macro-service':['service-sdk','service-contracts','task-service'],
  'macro-assistance':['service-contracts','service-sdk'],
}
const frontend=Object.keys(JSON.parse(readFileSync(path.join(root,'packs/frontend.json'))))
const isTest=file=>file.endsWith('.test.mjs')
const impact='tools/release/release-impact.json'
const shared=new Set(['workbench','server','window','local-path'])
export const docsOnly=files=>!!files?.length&&files.every(f=>f.endsWith('.md')||f.startsWith('docs/'))

export function readBaseJSON(base){
  if(base!=='HEAD'&&!/^[a-f0-9]{40}$/.test(base))return
  return file=>JSON.parse(execFileSync('git',['show',base+':'+file],{
    cwd:root,windowsHide:true,stdio:['ignore','pipe','pipe']
  }))
}

// Compare just the known release fields. A missing snapshot never narrows CI.
function unchangedExcept(file,keys,readBefore){
  if(!readBefore)return false
  try{
    const before=readBefore(file)
    const after=JSON.parse(readFileSync(path.join(root,file)))
    for(const key of keys){
      if(!Object.hasOwn(before,key)||!Object.hasOwn(after,key))return false
      delete before[key]
      delete after[key]
    }
    return isDeepStrictEqual(before,after)
  }catch{return false}
}

export function pluginPath(name){
  if(!/^(?:examples\/)?[\w-]+$/.test(name)||
      !statSync(path.join(root,'packs',name),{throwIfNoEntry:false})?.isDirectory()){
    throw Error('找不到插件目录 packs/'+name)
  }
  return 'packs/'+name+'/'
}

export function select(files,readBefore){
  const js=['tests','tools','sdk','ui','packs'].flatMap(scripts).sort()
  const tests=js.filter(isTest)
  const full={all:true,check:js,tests,rust:['.']}
  if(files===null)return full
  const selected=new Set(),plugins=new Set(),rust=new Set(),required=new Set()
  for(const file of files){
    if(/\.md$/i.test(file)||file.startsWith('docs/'))continue
    if(file===impact)continue
    if(file.startsWith('tests/')&&(isTest(file)||file.endsWith('-windows.mjs'))){
      if(!js.includes(file))return full
      selected.add(file)
      continue
    }
    const match=/^packs\/(examples\/[^/]+|[^/]+)\//.exec(file)
    if(!match||file.endsWith('/Cargo.toml'))return full
    const id=match[1],dir='packs/'+id
    if(shared.has(id)||!existsSync(path.join(root,dir)))return full
    plugins.add(id)
    if(existsSync(path.join(root,dir,'Cargo.toml')))rust.add(dir)
    else if(file.endsWith('.rs'))return full
    if(frontend.includes('rmt-'+id)){
      required.add('package-ui')
      if(file.endsWith('/plugin.json')&&!unchangedExcept(file,['version'],readBefore))rust.add('.')
    }
    for(const test of contracts[id]??[])required.add(test)
  }
  if(files.includes(impact)){
    const names=[...plugins].map(id=>id==='plugin-studio'?id:id==='examples/text-utils'?'text-utils':'rmt-'+id)
    if(!names.length||!names.every(name=>frontend.includes(name)||['plugin-studio','text-utils'].includes(name))||
       !unchangedExcept(impact,names,readBefore))return full
    required.add('release-versions')
    required.add('release-contracts')
  }
  // 契约随测试分类移动时不必同步维护路径。同名用例全部选中，缺失时退回全量检查。
  for(const name of required){
    const matches=tests.filter(file=>file.startsWith('tests/')&&file.endsWith('/'+name+'.test.mjs'))
    if(!matches.length)return full
    for(const file of matches)selected.add(file)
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
