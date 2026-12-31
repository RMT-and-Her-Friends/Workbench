// Package the same release executables for the workbench and standalone clients.
import {execFileSync} from 'node:child_process'
import {createHash} from 'node:crypto'
import {mkdirSync,readFileSync,writeFileSync} from 'node:fs'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {checkRelease} from './check-release-versions.mjs'
import {stageOptional} from './stage-optional.mjs'
import {stagePlugins,copyUIArchives,directory,destination} from './stage-plugins.mjs'
import {noticesFor} from './third-party-notices.mjs'
import {machine} from './windows-runtime.mjs'

if (process.platform !== 'win32') throw new Error('Build these archives on Windows')
const cwd = fileURLToPath(new URL('../', import.meta.url))
const optional = process.argv.includes('--optional')
const debug=process.argv.includes('--debug')
if(debug&&!process.argv.includes('--test')&&!process.argv.some(a=>/^--out=[a-z0-9_-]+$/i.test(a)))
  throw Error('Use --out=<new-folder> for a local debug build')
if(!debug&&!process.argv.includes('--test'))checkRelease({bundle:!optional})
const profile=debug?'debug':'release'
const minimalOnly=process.argv.includes('--minimal-only')
if(optional&&minimalOnly)throw Error('最小宿主与可选插件分开打包')
const small=!optional&&(minimalOnly||process.argv.includes('--minimal'))?stagePlugins(profile,{minimal:true}):null
const {output,host,packs,extensions,inventory} = optional ? stageOptional(profile) : minimalOnly?small:stagePlugins(profile)
// Local candidate builds never replace the versioned distribution archive.
const candidate = process.argv.includes('--candidate')
const folder=process.argv.find(a=>a.startsWith('--out='))?.slice(6)
if(folder&&!/^[a-z0-9_-]+$/i.test(folder))throw new Error('Expected a new folder name under dist/')
const dist = process.env.RMT_BUILD_OUTPUT ? path.join(process.env.RMT_BUILD_OUTPUT,"packages") : path.join(cwd,'dist',folder || (candidate?'beta-candidate':''))
if(folder&&!optional){mkdirSync(path.dirname(dist),{recursive:true});mkdirSync(dist)}
const tar = path.join(process.env.SystemRoot,'System32','tar.exe')
const plugins = path.join(dist,'plugins')
mkdirSync(plugins,{recursive:true})

const arch = machine(path.join(output,host?.exe ?? packs[0].exe))
const notices=noticesFor(arch)
// Keep license information inside the paths accepted by existing updaters.
const source='https://github.com/RMT-and-Her-Friends/Workbench'
const projectLicense=[
  '## 若梦兔 AI 工作台 / Workbench (MPL-2.0)',
  '源码 / Source: '+source+(/^[0-9a-f]{40}$/.test(process.env.GITHUB_SHA||'')?'/tree/'+process.env.GITHUB_SHA:''),
  '',readFileSync(path.join(cwd,'LICENSE'),'utf8').trim(),'',''
].join('\n')
for(const pack of packs){
  const name=pack.name==='rmt-browser'?'rmt-browser-view':pack.name
  const file='THIRD-PARTY-NOTICES.txt'
  writeFileSync(destination(pack.dir,file),projectLicense+notices([name]))
  pack.notices=file
}
const digest=bytes=>createHash('sha256').update(bytes).digest('hex')
const checked=new Map()
function bundle(pkg, dir, entries) {
  const zip = path.join(dir,`${pkg.name}-${pkg.version}-windows-${arch}.zip`)
  if(pkg===host){
    // Windows bsdtar can crash with 0xc0000005 on the hosted runner when
    // archiving non-ASCII paths. Keep the exact allowlist, without directory entries.
    let base=cwd
    const files=[]
    for(let i=0;i<entries.length;i++){
      if(entries[i]==='-C'){base=entries[++i];continue}
      const name=entries[i].replaceAll('\\','/')
      if(!name||name.startsWith('/')||name.includes(':')||name.split('/').includes('..')||
         files.some(f=>f.name===name))throw Error('Invalid workbench archive entry')
      const file=path.join(base,name)
      files.push({name,file,sha256:checked.get(file)??digest(readFileSync(file))})
    }
    const marker=path.join(dir,'rmt-version.json')
    const distribution={schema:1,shell:!minimalOnly&&dir===dist?'rmt-workbench-ui':null,files:files.map(({name,sha256})=>{
      const plugin=/^plugins\/([a-z0-9_-]+)(?:\.zip$|\/)/i.exec(name)
      const owner=plugin?'plugin/'+plugin[1]:name.endsWith('.md')?'docs':'host'
      return {path:name,owner,sha256}
    })}
    const metadata=JSON.stringify({version:host.version,arch,test,draft:process.env.RMT_PRIVATE_DRAFT,local:local||undefined,distribution})
    writeFileSync(marker,metadata)
    files.push({name:'rmt-version.json',file:marker,sha256:digest(metadata)})
    execFileSync('pwsh.exe',['-NoProfile','-NonInteractive','-File',path.join(cwd,'tools/package-host.ps1')],{
      cwd,windowsHide:true,input:Buffer.from(JSON.stringify({zip,files})).toString('base64')})
  }else execFileSync(tar,['-a','-cf',zip,'--options','zip:hdrcharset=UTF-8',...entries],{cwd,windowsHide:true})
  console.log(path.relative(cwd,zip))
}
// The staging tree can also contain developer plugins and private files.
// Always archive the explicit generated files, never the whole directory.
if (optional) {
  for (const pack of packs) bundle(pack,plugins,['-C',pack.dir,...pack.files,pack.notices])
  process.exit(0)
}
copyUIArchives(output,inventory,plugins,arch)
const services=Object.keys(inventory).filter(name=>inventory[name].service)
const test=process.argv.includes('--test')
const local=process.argv.includes('--local')
for(const base of new Set([output,small?.output].filter(Boolean)))for(const name of [host.exe,'rmt-updater.exe']){
  const file=path.join(base,name)
  const bytes=readFileSync(file)
  if(bytes.includes('RMT-LOCAL-PACKAGE-V1')!==local)
    throw new Error('Build --features local-package and package --local together')
  if(machine(file,bytes)!==arch||!bytes.includes('RMT-DISTRIBUTION-'+(test?'TEST':'RELEASE')+'-V1'))
    throw new Error('Wrong architecture or build mode in '+name)
  checked.set(file,digest(bytes))
}
// Older updaters accept only the original paths. Keep the combined notices
// in the existing packs README, without changing the source document.
if(small){
  const minimal=minimalOnly?dist:directory(dist,'minimal')
  const sourceDocs=directory(small.output,'distribution-docs')
  writeFileSync(destination(directory(sourceDocs,'packs'),'README.md'),projectLicense+notices([host.name]))
  bundle(host,minimal,['-C',sourceDocs,'packs/README.md','-C',small.output,host.exe,'rmt-updater.exe',...host.runtime])
  if(minimalOnly)process.exit(0)
}
const docs=directory(output,'distribution-docs')
const combined=projectLicense+notices([host.name,...packs.map(p=>p.name),...services])
writeFileSync(destination(directory(docs,'packs'),'README.md'),
  readFileSync(path.join(cwd,'packs/README.md'),'utf8')+'\n\n'+combined)
// Keep the service guide inside a documentation path older updaters accept.
const guide=readFileSync(path.join(cwd,'docs/插件开发.md'),'utf8')
  .replaceAll('(服务插件SDK.md#','(#').replaceAll('(服务插件SDK.md)','(#服务插件-sdk)')
writeFileSync(destination(directory(docs,'docs'),'插件开发.md'),
  [guide,...['服务插件SDK','工具授权与迁移'].map(name=>readFileSync(path.join(cwd,'docs',name+'.md'),'utf8'))]
    .join('\n\n').replaceAll('(工具授权与迁移.md)','(#工具授权与迁移)'))
const entries = ['README.md','-C',docs,'packs/README.md','docs/插件开发.md','-C',cwd,'docs/工作台架构.md','docs/宏设计.md',
  'docs/版本交付.md','docs/在线分发.md','-C',output,host.exe,'rmt-updater.exe',...host.runtime,...extensions]
for (const pack of packs) {
  if (machine(path.join(pack.dir,'bin',pack.exe)) !== arch) throw new Error('Mixed architectures for ' + pack.name)
  bundle(pack,plugins,['-C',path.join(cwd,'packs'),'README.md','-C',pack.dir,...pack.files,pack.notices])
  entries.push(...pack.files.map(file => 'plugins/' + pack.name + '/' + file))
}
for (const name of services){
  const dir=path.join(output,'plugins',name)
  const doc=JSON.parse(readFileSync(path.join(dir,'plugin.json'),'utf8'))
  if(machine(path.join(dir,'bin',name+'.exe'))!==arch)throw Error('Mixed architectures for '+name)
  const file='THIRD-PARTY-NOTICES.txt'
  writeFileSync(destination(dir,file),projectLicense+notices([name]))
  bundle(doc,plugins,['-C',dir,'plugin.json','bin/'+name+'.exe',file])
}
bundle(host,dist,entries)
const example = path.join(cwd,'packs/examples/text-utils')
bundle(JSON.parse(readFileSync(path.join(example,'plugin.json'),'utf8')),plugins,
  ['-C',path.dirname(example),'LICENSE','-C',example,'plugin.json','mcp.json','server.mjs'])
