// Static, deterministic inventory. Read only checked-in package inputs, not
// private build directories, generated binaries or the user's installed data.
import {createHash} from 'node:crypto'
import {existsSync,lstatSync,readFileSync,readdirSync} from 'node:fs'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {workspaceAssets} from './workspace-assets.mjs'

const root=fileURLToPath(new URL('../',import.meta.url))
const read=file=>readFileSync(path.join(root,file),'utf8').replaceAll('\r\n','\n')
const json=file=>JSON.parse(read(file))
const host='rmt-workbench'
const files=(folder,filter)=>{
  const entries=[]
  for(const item of readdirSync(path.join(root,folder),{withFileTypes:true})){
    if(item.name.startsWith('.')||['target','node_modules','tests','conformance'].includes(item.name))continue
    const file=folder+'/'+item.name
    if(item.isDirectory())entries.push(...files(file,filter))
    else if(item.isFile()&&filter.test(item.name)&&!/(?:^|_)tests?\.rs$/.test(item.name))entries.push(file)
  }
  return entries
}
function fingerprint(entries){
  const hash=createHash('sha256')
  for(const file of [...entries.keys()].sort()){
    const text=entries.get(file)??read(file)
    hash.update(JSON.stringify([file,text])).update('\n')
  }
  return hash.digest('hex')
}

function cargoPackages(){
  // The workspace uses explicit [package] names and versions. Follow path
  // and inherited workspace dependencies without running cargo or build.rs.
  const lock=read('Cargo.lock')
  const versions=new Map([...lock.matchAll(/^name = "(rmt-[^"]+)"\nversion = "([^"]+)"/gm)].map(m=>[m[1],m[2]]))
  const packages=new Map()
  for(const file of ['Cargo.toml','sdk/native/Cargo.toml',...['crates','packs'].flatMap(base=>
    readdirSync(path.join(root,base),{withFileTypes:true}).filter(dir=>dir.isDirectory())
      .map(dir=>base+'/'+dir.name+'/Cargo.toml'))]){
    if(!existsSync(path.join(root,file)))continue
    const toml=read(file)
    const meta=toml.split(/^\[package\]\s*$/m)[1]?.split(/^\[/m)[0]
    const name=meta?.match(/^name\s*=\s*"([^"]+)"/m)?.[1]
    const version=meta?.match(/^version\s*=\s*"([^"]+)"/m)?.[1]
    if(!name||!version||versions.get(name)!==version||packages.has(name))
      throw Error(file+' 的包名或版本与 Cargo.lock 不一致')
    const dir=path.posix.dirname(file)
    const deps=[]
    for(const section of toml.split(/(?=^\[)/m)){
      if(!/^\[(?:target\..+\.)?(?:build-)?dependencies\]/.test(section))continue
      for(const match of section.matchAll(/^(rmt-[\w-]+)(?:\.workspace)?\s*=/gm))deps.push(match[1])
    }
    const sources=name===host?['build.rs',...files('src',/\.(?:rs|js|html|css|json)$/),...files('sdk',/\.js$/),
      'packs/frontend.json','packs/services.json','packs/bundled.json']:files(dir,/\.rs$|^macro\.json$/)
    if(name==='rmt-tool-contract')sources.push('packs/bundled.json')
    packages.set(name,{name,version,sources:[file,...sources],deps})
  }
  return packages
}

export function releaseSources(){
  const cargo=cargoPackages(),result=new Map()
  const native=name=>{
    const found=new Set([name]),entries=new Map()
    for(const id of found){
      const pkg=cargo.get(id)
      if(!pkg)throw Error('找不到工作区依赖 '+id)
      for(const file of pkg.sources)entries.set(file,null)
      for(const dep of pkg.deps)found.add(dep)
    }
    return entries
  }
  function add(name,version,entries,bundled){
    if(!name||!version||result.has(name))throw Error('缺少或重复的交付包 '+name)
    result.set(name,{version,sha256:fingerprint(entries),bundled})
  }
  add(host,cargo.get(host).version,native(host),true)
  for(const {name,displayName} of json('packs/bundled.json')){
    const entries=native(name)
    entries.set('displayName',displayName)
    add(name,cargo.get(name).version,entries,true)
  }
  for(const name of ['rmt-reader','rmt-spreadsheet'])add(name,cargo.get(name).version,native(name),false)
  for(const name of json('packs/services.json')){
    const file='packs/'+name.slice(4)+'/plugin.json',manifest=json(file)
    if(manifest.name!==name||manifest.version!==cargo.get(name)?.version)
      throw Error(file+' 与对应 Cargo.toml 的包名或版本不一致')
    add(name,manifest.version,native(name).set(file,null),true)
  }
  for(const [name,base] of Object.entries({...json('packs/frontend.json'),
    'plugin-studio':['plugin.json','main.js','layout.html','style.css','StudioPackages.cs']})){
    const dir='packs/'+(name==='rmt-workbench-ui'?'workbench':name.replace(/^rmt-/,''))
    const manifest=json(dir+'/plugin.json')
    if(manifest.name!==name)throw Error(dir+'/plugin.json 的包名不匹配')
    const {workbench,frontend}=manifest.extensions['local.rmt.workbench']
    const generated=frontend?workspaceAssets(path.join(root,dir),frontend):new Map()
    const entries=new Map()
    for(const file of [...base,...((workbench??frontend).modules??[])]){
      if(!/^(?:[-\w]+\/)*[-\w]+\.[\w]+$/.test(file))throw Error('无效模块 '+file)
      const key=dir+'/'+file
      if(!generated.has(file)&&!lstatSync(path.join(root,key)).isFile())throw Error('缺少模块 '+key)
      entries.set(key,generated.get(file)?.toString('utf8')??null)
    }
    add(name,manifest.version,entries,name!=='plugin-studio')
  }
  const browser=json('packs/browser/plugin.json'),npm=json('packs/browser/package.json')
  if(browser.name!==npm.name||browser.version!==npm.version||
      json('packs/browser/package-lock.json').packages[''].version!==browser.version)
    throw Error('浏览器插件与 npm 清单、锁文件版本不一致')
  const entries=native('rmt-browser-view')
  for(const file of files('packs/browser',/\.(?:json|mjs)$/))entries.set(file,null)
  add(browser.name,browser.version,entries,false)
  const example=json('packs/examples/text-utils/plugin.json')
  add(example.name,example.version,new Map(['plugin.json','mcp.json','server.mjs'].map(f=>['packs/examples/text-utils/'+f,null])),false)
  return result
}
