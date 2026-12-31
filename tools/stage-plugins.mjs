// Generate the same Agent Plugins 1.1.0 packages for development and release.
import {execFileSync} from 'node:child_process'
import {createHash} from 'node:crypto'
import {tmpdir} from 'node:os'
import {checkRelease} from './check-release-versions.mjs'
import {nativeServices,uiFolder} from './release-sources.mjs'
import {uiModules,workspaceAssets} from './workspace-assets.mjs'
import {copyFileSync, mkdtempSync, rmSync, existsSync, lstatSync, mkdirSync, readFileSync, writeFileSync} from 'node:fs'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {machine,runtimeFiles} from './windows-runtime.mjs'

const root = fileURLToPath(new URL('../', import.meta.url))
const schema = 'https://agent-plugins.org/schemas/1.1.0/'
const windows = process.platform === 'win32'

function recordPackage(inventory, name, version, dir, files, service=false){
  if(!inventory)return
  if(Object.hasOwn(inventory,name))throw Error('Duplicate distribution package: '+name)
  const hashes=Object.fromEntries(files.map(file=>[
    file,createHash('sha256').update(readFileSync(path.join(dir,file))).digest('hex')
  ]))
  inventory[name]={version,files:hashes,...(service&&{service})}
}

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

// 入口身份由实际打包的插件声明决定，普通界面不能占用外壳位置。
export function distributionSelection(inventory){
  const selected=Object.entries(inventory).filter(([,item])=>item.shell)
  if(selected.length!==1)throw Error('完整发行必须且只能选择一个工作台外壳。')
  const [[name,{version,files}]]=selected
  const plugins={...inventory}
  delete plugins[name]
  return {workbench:{name,version,files},plugins}
}

export function stagePlugins(profile,{verifyPins=false,minimal=false,fixtures}={}) {
  if(fixtures){
    const target=path.basename(process.env.CARGO_TARGET_DIR||'')
    if(minimal||!(target==='compatibility-tests'||profile==='debug'&&/^rmt-architecture-[a-f0-9]{12}$/.test(target)))
      throw Error('历史夹具仅用于隔离验收目录。')
  }
  const builtins = minimal?[]:JSON.parse(readFileSync(path.join(root,'packs','bundled.json'),'utf8'))
    .filter(({platform}) => platform === 'all' || (windows && platform === 'windows'))
    .sort((a,b) => a.stageOrder - b.stageOrder)
  const staged=stageNative(profile, builtins, {includeHost:true})
  const inventory=Object.create(null)
  const extensions=minimal?[]:[...stageExtensions(staged.output,inventory,fixtures?.frontends),...stageServices(staged.output,inventory,fixtures?.services)]
  const {workbench,plugins}=minimal?{workbench:null,plugins:{}}:distributionSelection(inventory)
  const os=windows?'windows':process.platform==='darwin'?'macos':process.platform
  const manifest=destination(staged.output,minimal?'rmt-minimal.json':'rmt-distribution.json')
  writeFileSync(manifest,JSON.stringify({schema:1,host:staged.host.version,os,workbench:workbench??null,plugins}))
  // Compile the pins and the updater's file allowlist from the same selection.
  // This build input stays outside the package and is never read at runtime.
  // Keep the feature set of the first build, including isolated test packages.
  const binary=readFileSync(path.join(staged.output,staged.host.exe))
  const features=[
    ['RMT-DISTRIBUTION-TEST-V1','distribution-test'],
    ['RMT-ARCHITECTURE-REVIEW-V1','architecture-e2e'],
    ['RMT-LOCAL-PACKAGE-V1','local-package'],
    ['RMT-BUILD-SANDBOX-V1','sandbox-e2e']
  ].filter(([marker])=>binary.includes(marker)).map(([,feature])=>feature)
  const args=['--offline','--locked','-p','rmt-workbench',
    ...(profile==='release'?['--release']:[]),...(features.length?['--features',features.join(',')]:[])]
  const options={cwd:root,windowsHide:true,stdio:'inherit',env:{...process.env,RMT_DISTRIBUTION_MANIFEST:manifest}}
  execFileSync(process.env.CARGO||'cargo',['build',...args,'--bins'],options)
  if(verifyPins)execFileSync(process.env.CARGO||'cargo',['test',...args,'--bin','rmt-workbench','--',
    'only_staged_default_zip','unverified_default_zip'],options)
  if(minimal){
    // 完整组合重新编译同名可执行文件，先保存本次无种子构建。
    const out=directory(staged.output,'minimal-host')
    for(const name of [staged.host.exe,'rmt-updater.exe',...staged.host.runtime])
      copyFileSync(path.join(staged.output,name),destination(out,name))
    staged.output=out
  }
  return {...staged,extensions,inventory,shell:workbench?.name??null}
}

// Reuse exactly the ZIPs selected and pinned by this build. Other files in
// the output directory may be third-party or left over from an earlier build.
export function copyUIArchives(output,inventory,plugins,arch){
  for(const [name,{version,service}] of Object.entries(inventory)){
    if(service)continue
    copyFileSync(path.join(output,'plugins',name+'.zip'),
      destination(plugins,name+'-'+version+'-windows-'+arch+'.zip'))
  }
}

// A standalone UI package needs only its own plugin.json. For a distribution
// hash the complete input set, including the generated library modules.
export function packageUI(cwd,dir,bundled){
  if(!lstatSync(cwd).isDirectory())throw new Error('Invalid plugin directory')
  const {name,version,extensions}=JSON.parse(readFileSync(path.join(cwd,'plugin.json'),'utf8'))
  const {frontend,workbench}=extensions?.['local.rmt.workbench']??{}
  if(!/^[a-zA-Z0-9_-]+$/.test(name??'')||!/^\d+\.\d+\.\d+([-+][0-9a-zA-Z.-]+)?$/.test(version??'')||
     !!frontend===!!workbench||bundled&&name!==bundled.name||
     (workbench?workbench.api!==3||workbench.entry!=='index.html':frontend.api!==1))
    throw new Error('Invalid UI plugin manifest')
  const files=bundled?.files??['plugin.json',workbench?'index.html':'main.js']
  if(!bundled&&frontend){
    if(frontend.layout)files.push('layout.html')
    if(frontend.window)files.push('window.html')
    if(existsSync(path.join(cwd,'style.css')))files.push('style.css')
  }
  const modules=uiModules({frontend,workbench})
  const entries=[...files,...modules]
  const generated=workspaceAssets(cwd,workbench??frontend)
  if(new Set(entries.map(f=>f.toLowerCase())).size!==entries.length)throw new Error('Duplicate UI plugin file')
  for(const file of entries){
    if(generated.has(file))continue
    const parts=file.split('/')
    let parent=cwd
    for(const part of parts.slice(0,-1)){
      parent=path.join(parent,part)
      if(!/^[-\w]+$/.test(part)||!lstatSync(parent).isDirectory())throw new Error('Invalid plugin directory')
    }
    if(!/^[-\w]+\.(m?js|json|html|css)$/.test(parts.at(-1))||!lstatSync(path.join(cwd,file)).isFile())
      throw new Error('Invalid plugin file')
  }
  const zip=destination(dir,bundled?name+'.zip':name+'-'+version+'.zip')
  const temp=generated.size?mkdtempSync(path.join(tmpdir(),'rmt-ui-')):null
  try{
    if(temp){
      for(const file of entries){
        const data=generated.get(file)??readFileSync(path.join(cwd,file))
        mkdirSync(path.dirname(path.join(temp,file)),{recursive:true})
        writeFileSync(path.join(temp,file),data,{flag:'wx'})
      }
    }
    const options={cwd:temp??cwd,windowsHide:true}
    recordPackage(bundled?.inventory,name,version,options.cwd,entries)
    if(workbench&&bundled?.inventory)bundled.inventory[name].shell=true
    if(windows)execFileSync('tar.exe',['-a','-cf',zip,'--',...entries],options)
    else execFileSync('python3',['-c',
      'import sys,zipfile\nwith zipfile.ZipFile(sys.argv[1],"w",zipfile.ZIP_DEFLATED) as z:\n for f in sys.argv[2:]: z.write(f,f)',
      zip,...entries],options)
  }finally{
    if(temp)rmSync(temp,{recursive:true,force:true})
  }
  return path.basename(zip)
}

export function stageServices(output,inventory,extra=[]){
  const plugins=directory(output,'plugins')
  return [...nativeServices(),...extra].flatMap(name=>{
    const dir=directory(plugins,name),bin=directory(dir,'bin')
    const exe=name+(windows?'.exe':'')
    const manifest=path.join(root,'packs',name.slice(4),'plugin.json')
    const doc=JSON.parse(readFileSync(manifest,'utf8'))
    const spec=doc.extensions?.['local.rmt.workbench']?.runtimeService
    if(doc.name!==name||spec?.executable!=='bin/'+name+'.exe'||!doc.version)throw new Error('Service manifest mismatch')
    if(windows){
      // A native service is bound to the architecture of the staged binary.
      const requires=doc.extensions['local.rmt.workbench'].requires
      requires.platform={...requires.platform,os:'windows',arch:machine(path.join(output,exe))}
    }else spec.executable='bin/'+exe
    writeFileSync(destination(dir,'plugin.json'),JSON.stringify(doc,null,2)+'\n')
    copyFileSync(path.join(output,exe),destination(bin,exe))
    recordPackage(inventory,name,doc.version,dir,['plugin.json','bin/'+exe],true)
    return ['plugins/'+name+'/plugin.json','plugins/'+name+'/bin/'+exe]
  })
}

export function stageExtensions(output,inventory,extra={}) {
  const dir=directory(output,'plugins')
  const defaults=JSON.parse(readFileSync(path.join(root,'packs/frontend.json'),'utf8'))
  const entries=[]
  for(const [name,files] of Object.entries({...defaults,...extra})){
    if(!windows&&files.includes('window.html'))continue
    const cwd=path.join(root,'packs',uiFolder(name,files))
    entries.push('plugins/'+packageUI(cwd,dir,{name,files,inventory}))
  }
  console.log('Staged '+entries.length+' UI plugins in '+path.relative(root,dir))
  return entries
}

export function stageNative(profile, packages, {includeHost=false}={}) {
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
    return {name,version:pkg.version,exe,extension:pkg.metadata?.workbench?.extension===true}
  }
  const host = includeHost ? binary('rmt-workbench') : undefined
  if (host && windows) {
    host.runtime = runtimeFiles(machine(path.join(output,host.exe))).map(source=>{
      const name = path.basename(source)
      const file = destination(output,name)
      if (!existsSync(file) || !readFileSync(file).equals(readFileSync(source))) copyFileSync(source,file)
      return name
    })
  }
  const plugins = directory(output,'plugins')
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
    // Omitting a manifest can also drop audience restrictions. Never stage
    // a partial package when a declared extension is missing or unreadable.
    const extension=path.join(root,'packs',id,'workbench.json')
    if(pack.extension!==existsSync(extension))throw Error('Native extension declaration mismatch: '+name)
    if(pack.extension){
      if(!lstatSync(extension).isFile())throw Error('Invalid extension file: '+name)
      const settings=JSON.parse(readFileSync(extension,'utf8'))
      if(!settings||typeof settings!=='object'||Array.isArray(settings))throw Error('Invalid extension: '+name)
      manifest.extensions={'local.rmt.workbench':settings}
    }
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
  if(process.argv[2]==='--ui'){
    const folder=process.argv[3]
    if(!folder||!/^(?:examples\/)?[-A-Za-z0-9_]+$/.test(folder))throw new Error('Expected a folder name under packs/')
    const defaults=JSON.parse(readFileSync(path.join(root,'packs/frontend.json'),'utf8'))
    const {name}=JSON.parse(readFileSync(path.join(root,'packs',folder,'plugin.json'),'utf8'))
    if(Object.hasOwn(defaults,name))checkRelease({only:name})
    const dir=directory(directory(root,'dist'),'plugins')
    console.log(path.join(dir,packageUI(path.join(root,'packs',folder),dir)))
  }else stagePlugins(process.argv.includes('--release') ? 'release' : 'debug',{verifyPins:process.argv.includes('--verify-pins')})
}
