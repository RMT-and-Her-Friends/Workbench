// Assemble signed, immutable release assets locally. No credentials or network.
import {createHash,createPrivateKey,createPublicKey,sign} from 'node:crypto'
import {execFileSync} from 'node:child_process'
import {mkdirSync,readFileSync,readdirSync,unlinkSync,writeFileSync} from 'node:fs'
import path from 'node:path'
import {checkRelease} from './check-release-versions.mjs'
import {uiModules,workspaceAssets} from './build/workspace-assets.mjs'
import {parseArgs} from 'node:util'
import {distributionVariant,validateVariants,targetName,upgradeRange} from './release/release-variants.mjs'

const {values:o}=parseArgs({options:{
  input:{type:'string',multiple:true},variants:{type:'boolean'},out:{type:'string'},key:{type:'string'},test:{type:'boolean'},
  channel:{type:'string',default:'beta'},layout:{type:'string',default:'github'},
  ui:{type:'string'},range:{type:'string'},notes:{type:'string'},
  only:{type:'string',default:'all'}
}})
const {input:inputs,out,channel,layout,only}=o,test=!!o.test
const variants=!!o.variants||inputs?.length>1
const draft=process.env.RMT_PRIVATE_DRAFT
if(draft && (test || channel!=='beta' || layout!=='github' || !/^v[\d.]+-private-signed\.\d+$/.test(draft)))
  throw Error('Invalid private draft configuration')
if(!inputs?.length||!out||!o.key||!['github','static'].includes(layout)||!['stable','beta'].includes(channel)||
  !['all','workbench','frontend','plugins'].includes(only)||o.ui&&!test)
  throw Error('Expected --input DIR [--variants] [--input DIR ...] --out NEW_DIR --key KEY.pem [--channel stable|beta] [--layout github|static] [--test [--ui VERSION]]')
const frontends=JSON.parse(readFileSync('packs/frontend.json','utf8'))
const shells=Object.keys(frontends).filter(name=>frontends[name].includes('index.html'))
if(shells.length!==1||!/^[-a-zA-Z0-9_]+$/.test(shells[0]))throw Error('发行外壳名称无效')
const [shell]=shells
if(!test)checkRelease(only==='frontend'?{only:shell}:{bundle:only==='workbench'||only==='all'})
const github=layout==='github'
const key=createPrivateKey(readFileSync(o.key))
if(key.asymmetricKeyType!=='ed25519')throw Error('Expected Ed25519')
const pub=Buffer.from(createPublicKey(key).export({format:'jwk'}).x,'base64url').toString('base64')
if(!test&&process.env.RMT_RELEASE_PUBLIC_KEY!==pub)throw Error('Production key does not match RMT_RELEASE_PUBLIC_KEY')
const read=f=>JSON.parse(readFileSync(f,'utf8'))
const notes=o.notes?read(o.notes):{
  'rmt-workbench':'默认工作台独立打包，界面缺失时可从恢复界面重新安装。',
  frontend:'默认工作台使用通用插件包，可独立升级和回退。',
  'rmt-spreadsheet':'读取和写入本地工作簿，支持在宏中处理表格数据。',
  'rmt-reader':'读取静态网页并提取正文、链接，供对话和宏使用。'
}
const bundled=read('packs/bundled.json').map(p=>p.name)
const optional=[...read('packs/services.json'),'rmt-reader','rmt-spreadsheet','rmt-browser']
const tar=path.join(process.env.SystemRoot,'System32','tar.exe')
const extract=(file,entry)=>execFileSync(tar,['-xOf',file,entry],{windowsHide:true,maxBuffer:128*1024*1024})
const run=(...args)=>execFileSync(process.execPath,['tools/sign-release.mjs',...args],{windowsHide:true})
const ensure=file=>{mkdirSync(path.dirname(file),{recursive:true});return file}
const write=(file,bytes)=>writeFileSync(ensure(file),bytes,{flag:'wx'})
const shellPath='plugins/'+shell+'.zip'

// A package name alone is not evidence of an official UI build. Check every
// source and generated file even when publishing without a host archive.
function verifyFrontend(name,zip,hostZip){
  const dir=path.join('packs',name.slice(4))
  const manifest=read(path.join(dir,'plugin.json'))
  const ext=manifest.extensions?.['local.rmt.workbench']
  if(manifest.name!==name||ext?.frontend?.api!==1||ext.workbench||ext.runtimeService)
    throw Error('Invalid UI release source '+name)
  if(hostZip&&!extract(hostZip,'plugins/'+name+'.zip').equals(readFileSync(zip)))
    throw Error('Standalone UI differs from the distribution: '+name)
  const expected=[...frontends[name],...uiModules(ext)].sort()
  const files=execFileSync(tar,['-tf',zip],{encoding:'utf8',windowsHide:true}).trimEnd().split(/\r?\n/).sort()
  if(JSON.stringify(files)!==JSON.stringify(expected))throw Error('Unexpected UI release files: '+name)
  const generated=workspaceAssets(dir,ext.frontend)
  for(const file of expected){
    const bytes=generated.get(file)??readFileSync(path.join(dir,file))
    if(!extract(zip,file).equals(bytes))throw Error('UI release content mismatch: '+name+'/'+file)
  }
}

// 仅 --test --ui 需要模拟独立升级，始终改写测试插件副本。
function testFrontend(source,dest,doc){
  write(dest,readFileSync(source))
  execFileSync('pwsh.exe',['-NoProfile','-NonInteractive','-Command',`
    $ErrorActionPreference = 'Stop'
    $p = [Console]::In.ReadToEnd() | ConvertFrom-Json
    $zip = [IO.Compression.ZipFile]::Open($p.file, [IO.Compression.ZipArchiveMode]::Update)
    try {
      $stream = $zip.GetEntry('plugin.json').Open()
      try {
        $stream.SetLength(0)
        $stream.Write([Convert]::FromBase64String($p.content))
      } finally { $stream.Dispose() }
    } finally { $zip.Dispose() }
  `],{windowsHide:true,input:JSON.stringify({file:path.resolve(dest),
    content:Buffer.from(JSON.stringify(doc)).toString('base64')})})
}
mkdirSync(out)
const scopes={}
function add(target,kind,doc,origin,requires,ext,build){
  const {name,version,displayName=name}=doc
  if(!/^[a-zA-Z0-9_-]+$/.test(name)||!/^\d+\.\d+\.\d+([-+][0-9a-zA-Z.-]+)?$/.test(version)||
    (channel==='stable'&&version.includes('-')))throw Error('Invalid name/version for '+channel)
  const scope=kind==='plugin'?'plugins':kind
  const list=scopes[scope]??=[]
  const variant=distributionVariant(requires,target,variants)
  const file=name+'-'+version+'-'+variant.suffix+'.'+ext
  const dir=github?'pkg-'+name+'-'+version:kind==='plugin'?'plugins/'+name+'/'+version:scope+'/releases/'+version
  const relative=dir+'/'+file
  if(list.some(item=>item.path===relative))throw Error('Duplicate package variant '+relative)
  const output=ensure(path.join(out,relative))
  build(output)
  const bytes=readFileSync(output)
  if(!bytes.length||bytes.length>({plugin:128,frontend:16,workbench:256})[kind]*1024*1024)throw Error('Oversized '+file)
  const sha256=createHash('sha256').update(bytes).digest('hex')
  list.push({kind,name,displayName,version,origin,requires:variant.requires,path:relative,size:bytes.length,sha256,
    notes:notes[name]??doc.description??displayName+' '+version})
}
function stage(input){
  let bundledShell, bundleTarget, hostZip, hasFrontend=false
  if(['all','workbench'].includes(only)){
    const meta=read(path.join(input,'rmt-version.json'))
    if(meta.local||meta.test!==test||!['x64','x86','arm64'].includes(meta.arch)||meta.draft!==draft||'workbenchZip' in meta)
      throw Error('Expected a standard build with matching mode and architecture')
    const {distribution}=meta
    if(distribution?.schema!==1||!Array.isArray(distribution.files)||!distribution.files.length)
      throw Error('缺少有效的目标发行清单')
    if(distribution.shell!==shell&&!(only==='workbench'&&distribution.shell===null))
      throw Error('发行标记与选定的外壳不一致')
    const host=upgradeRange(meta.version,o.range)
    bundleTarget={os:'windows',arch:meta.arch}
    const zip=path.join(input,'rmt-workbench-'+meta.version+'-'+targetName(bundleTarget)+'.zip')
    hostZip=zip
    if(JSON.stringify(JSON.parse(extract(zip,'rmt-version.json')))!==JSON.stringify(meta))throw Error('Incorrect build marker')
    function checked(file,owner){
      const bytes=extract(zip,file)
      const declared=distribution.files.find(entry=>entry.path===file)
      if(declared?.owner!==owner||declared.sha256!==createHash('sha256').update(bytes).digest('hex'))
        throw Error('文件与发行清单不一致 '+file)
      return bytes
    }
    for(const file of ['rmt-workbench.exe','rmt-updater.exe']){
      const bytes=checked(file,'host')
      if(!bytes.includes('RMT-DISTRIBUTION-'+(test?'TEST':'RELEASE')+'-V1')||(!test&&!bytes.includes(pub)))throw Error('Unexpected build or missing public key pin in '+file)
    }
    if(distribution.shell!==null){
      bundledShell=checked(shellPath,'plugin/'+shell)
      if(!bundledShell.length||bundledShell.length>16*1024*1024)throw Error('Invalid bundled workbench plugin')
    }
    add(bundleTarget,'workbench',{...meta,name:'rmt-workbench',displayName:'若梦兔工作台'},'official',{host},'zip',
      target=>write(target,readFileSync(zip)))
  }
  if(only!=='workbench'){
    for(const file of readdirSync(path.join(input,'plugins')).filter(name=>name.endsWith('.zip')).sort()){
      if(only==='frontend'&&!file.startsWith(shell+'-'))continue
      const zip=path.join(input,'plugins',file)
      const doc=JSON.parse(extract(zip,'plugin.json'))
      const ext=doc.extensions?.['local.rmt.workbench']
      const declared=ext?.requires?.platform
      const arch=/-windows-(x64|arm64|x86)\.zip$/.exec(file)?.[1]
      const target=arch?{os:'windows',arch}:declared?.os&&declared?.arch?declared:bundleTarget
        ??(variants?{}:{os:'windows',arch:'x64'})
      if(doc.name===shell){
        if(only==='plugins')continue
        const spec=ext?.workbench
        if(file!==shell+'-'+doc.version+'-'+targetName(target)+'.zip'||spec?.api!==3||spec.entry!=='index.html'||
          !Array.isArray(spec.modules)||!spec.modules.length||typeof ext.requires?.host!=='string'||!ext.requires.host.trim())
          throw Error('Invalid default workbench plugin '+file)
        if(bundledShell&&!bundledShell.equals(readFileSync(zip)))
          throw Error('The standalone and bundled workbench plugins do not match')
        hasFrontend=true
        const version=o.ui??doc.version
        add(target,'frontend',{...doc,name:'frontend',version},'official',ext.requires,'rmtplugin',target=>{
          if(version===doc.version)return run('plugin',zip,o.key,target)
          // Fixture only: simulate an independently updated workbench plugin.
          const fixture=target+'.zip'
          testFrontend(zip,fixture,{...doc,version})
          try{run('plugin',fixture,o.key,target)}finally{unlinkSync(fixture)}
        })
        continue
      }
      if(only==='frontend')continue
      const frontend=Object.hasOwn(frontends,doc.name)
      if(frontend)verifyFrontend(doc.name,zip,hostZip)
      const origin=bundled.includes(doc.name)?'bundled':optional.includes(doc.name)||frontend?'optional':'community'
      if(origin==='community'&&doc.name!=='text-utils')throw Error('Unlisted community plugin '+doc.name)
      const requires=ext?.requires??{}
      add(target,'plugin',doc,origin,requires,origin==='community'?'zip':'rmtplugin',
        f=>origin==='community'?write(f,readFileSync(zip)):run('plugin',zip,o.key,f))
    }
    if(only!=='plugins'&&!hasFrontend)throw Error('Missing default workbench plugin')
  }
}
for(const input of inputs)stage(input)
for(const [scope,items] of Object.entries(scopes)){
  const doc={schema:variants?2:1,test,draft,platform:variants?'variants':'windows-x64',scope,channel,items}
  validateVariants(doc)
  const payload=JSON.stringify(doc)
  const signature=sign(null,Buffer.from('RMTINDEX1\n'+payload),key).toString('base64')
  const dest=github?'rmt-'+scope+'-'+channel+'/index.json':
    scope+'/'+(scope==='plugins'&&channel==='stable'?'index':channel)+'.json'
  const raw=JSON.stringify({payload,signature})
  if(Buffer.byteLength(raw)>1024*1024)throw Error('Oversized index')
  write(path.join(out,dest),raw)
  console.log(dest,items.length,'assets')
}
