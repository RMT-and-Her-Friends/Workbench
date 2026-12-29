// Generate the same Agent Plugins 1.1.0 packages for development and release.
import {execFileSync} from 'node:child_process'
import {copyFileSync, existsSync, lstatSync, mkdirSync, readFileSync, writeFileSync} from 'node:fs'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {machine,runtimeFiles} from './windows-runtime.mjs'

const root = fileURLToPath(new URL('../', import.meta.url))
const schema = 'https://agent-plugins.org/schemas/1.1.0/'
const windows = process.platform === 'win32'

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
  const builtins = JSON.parse(readFileSync(path.join(root,'packs','bundled.json'),'utf8'))
    .filter(({platform}) => platform === 'all' || (windows && platform === 'windows'))
    .sort((a,b) => a.stageOrder - b.stageOrder)
  const staged=stageNative(profile, builtins, {includeHost:true})
  const extensions=[...stageExtensions(staged.output),...stageServices(staged.output)]
  // Only the host needs the digests of the final, independently built services.
  // Keep the feature set of the first build, including isolated test packages.
  const binary=readFileSync(path.join(staged.output,staged.host.exe))
  const features=[
    ['RMT-DISTRIBUTION-TEST-V1','distribution-test'],
    ['RMT-LOCAL-PACKAGE-V1','local-package'],
    ['RMT-BUILD-SANDBOX-V1','sandbox-e2e']
  ].filter(([marker])=>binary.includes(marker)).map(([,feature])=>feature)
  execFileSync(process.env.CARGO||'cargo',['build','--offline','--locked','--bin','rmt-workbench',
    ...(profile==='release'?['--release']:[]),...(features.length?['--features',features.join(',')]:[])],
    {cwd:root,windowsHide:true,stdio:'inherit',env:{...process.env,RMT_STAGED_SERVICES:path.join(staged.output,'plugins')}})
  return {...staged,extensions}
}

// A standalone UI package only needs its own plugin.json. The host build
// passes its explicit file list so its approved hashes match exactly.
export function packageUI(cwd,dir,bundled){
  if(!lstatSync(cwd).isDirectory())throw new Error('Invalid plugin directory')
  const {name,version,extensions}=JSON.parse(readFileSync(path.join(cwd,'plugin.json'),'utf8'))
  const frontend=extensions?.['local.rmt.workbench']?.frontend
  if(!/^[a-zA-Z0-9_-]+$/.test(name??'')||!/^\d+\.\d+\.\d+([-+][0-9a-zA-Z.-]+)?$/.test(version??'')||
     frontend?.api!==1||bundled&&name!==bundled.name)throw new Error('Invalid UI plugin manifest')
  const files=bundled?.files??['plugin.json','main.js']
  if(!bundled){
    if(frontend.layout)files.push('layout.html')
    if(frontend.window)files.push('window.html')
    if(existsSync(path.join(cwd,'style.css')))files.push('style.css')
  }
  const modules=frontend.modules??[]
  if(!Array.isArray(modules)||modules.some(f=>typeof f!=='string'||!/^[-A-Za-z0-9_]{1,80}\.js$/.test(f)))
    throw new Error('Invalid UI plugin modules')
  const entries=[...files,...modules]
  if(new Set(entries).size!==entries.length||entries.some(file=>
    !/^[-A-Za-z0-9_]+\.(js|json|html|css)$/.test(file)||!lstatSync(path.join(cwd,file)).isFile()))
    throw new Error('Invalid plugin file')
  const zip=destination(dir,bundled?name+'.zip':name+'-'+version+'.zip')
  if(windows)execFileSync('tar.exe',['-a','-cf',zip,'--',...entries],{cwd,windowsHide:true})
  else execFileSync('python3',['-m','zipfile','-c',zip,...entries.map(f=>'./'+f)],{cwd})
  return path.basename(zip)
}

export function stageServices(output){
  const plugins=directory(output,'plugins')
  const shell=directory(plugins,'rmt-workbench-ui')
  const files=['plugin.json','index.html','shell.js'].map(file=>{
    copyFileSync(path.join(root,'packs/workbench',file),destination(shell,file))
    return 'plugins/rmt-workbench-ui/'+file
  })
  return files.concat(JSON.parse(readFileSync(path.join(root,'packs/services.json'),'utf8')).flatMap(name=>{
    const dir=directory(plugins,name),bin=directory(dir,'bin')
    const exe=name+(windows?'.exe':'')
    const manifest=path.join(root,'packs',name.slice(4),'plugin.json')
    const doc=JSON.parse(readFileSync(manifest,'utf8'))
    const spec=doc.extensions?.['local.rmt.workbench']?.runtimeService
    if(doc.name!==name||spec?.executable!=='bin/'+name+'.exe')throw new Error('Service manifest mismatch')
    if(windows)copyFileSync(manifest,destination(dir,'plugin.json'))
    else{
      spec.executable='bin/'+exe
      writeFileSync(destination(dir,'plugin.json'),JSON.stringify(doc,null,2)+'\n')
    }
    copyFileSync(path.join(output,exe),destination(bin,exe))
    return ['plugins/'+name+'/plugin.json','plugins/'+name+'/bin/'+exe]
  }))
}

export function stageExtensions(output) {
  const dir=directory(output,'plugins')
  const defaults=JSON.parse(readFileSync(path.join(root,'packs/frontend.json'),'utf8'))
  const entries=[]
  for(const [name,files] of Object.entries(defaults)){
    if(!windows&&files.includes('window.html'))continue
    const cwd=path.join(root,'packs',name.slice(4))
    entries.push('plugins/'+packageUI(cwd,dir,{name,files}))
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
    return {name,version:pkg.version,exe}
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
  if(process.argv[2]==='--ui'){
    const folder=process.argv[3]
    if(!folder||!/^[-A-Za-z0-9_]+$/.test(folder))throw new Error('Expected a folder name under packs/')
    const dir=directory(directory(root,'dist'),'plugins')
    console.log(path.join(dir,packageUI(path.join(root,'packs',folder),dir)))
  }else stagePlugins(process.argv.includes('--release') ? 'release' : 'debug')
}
