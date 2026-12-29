// Assemble signed, immutable release assets locally. No credentials or network.
import {createHash,createPrivateKey,createPublicKey,sign} from 'node:crypto'
import {execFileSync} from 'node:child_process'
import {mkdirSync,readFileSync,readdirSync,unlinkSync,writeFileSync} from 'node:fs'
import path from 'node:path'
import {checkRelease} from './check-release-versions.mjs'
import {parseArgs} from 'node:util'

const {values:o}=parseArgs({options:{
  input:{type:'string'},out:{type:'string'},key:{type:'string'},test:{type:'boolean'},
  channel:{type:'string',default:'beta'},layout:{type:'string',default:'github'},
  ui:{type:'string'},range:{type:'string'},notes:{type:'string'},
  only:{type:'string',default:'all'}
}})
const {input,out,channel,layout,only}=o,test=!!o.test
const draft=process.env.RMT_PRIVATE_DRAFT
if(draft && (test || channel!=='beta' || layout!=='github' || !/^v[\d.]+-private-signed\.\d+$/.test(draft)))
  throw Error('Invalid private draft configuration')
if(!input||!out||!o.key||!['github','static'].includes(layout)||!['stable','beta'].includes(channel)||
  !['all','workbench','frontend','plugins'].includes(only)||o.ui&&!test)
  throw Error('Expected --input DIR --out NEW_DIR --key KEY.pem [--channel stable|beta] [--layout github|static] [--test [--ui VERSION]]')
if(!test)checkRelease(only==='frontend'?{only:'rmt-workbench-ui'}:{bundle:only==='workbench'||only==='all'})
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
const shell='rmt-workbench-ui'
const shellPath='plugins/'+shell+'.zip'

// Edit only a new copy. Keep entry timestamps stable so both channels can
// reference the same immutable archive. Do not extract a release into a tree.
function rewrite(source,dest,entry,doc,remove=''){
  write(dest,readFileSync(source))
  execFileSync('pwsh.exe',['-NoProfile','-NonInteractive','-Command',`
    $ErrorActionPreference = 'Stop'
    $p = [Console]::In.ReadToEnd() | ConvertFrom-Json
    $zip = [IO.Compression.ZipFile]::Open($p.file, [IO.Compression.ZipArchiveMode]::Update)
    try {
      if ($p.remove) { $zip.GetEntry($p.remove).Delete() }
      $stream = $zip.GetEntry($p.entry).Open()
      try {
        $stream.SetLength(0)
        $stream.Write([Convert]::FromBase64String($p.content))
      } finally { $stream.Dispose() }
    } finally { $zip.Dispose() }
  `],{windowsHide:true,input:JSON.stringify({file:path.resolve(dest),entry,remove,
    content:Buffer.from(JSON.stringify(doc)).toString('base64')})})
}
mkdirSync(out)
const scopes={}
function add(kind,doc,origin,requires,ext,build,suffix=''){
  const {name,version,displayName=name}=doc
  if(!/^[a-zA-Z0-9_-]+$/.test(name)||!/^\d+\.\d+\.\d+([-+][0-9a-zA-Z.-]+)?$/.test(version)||
    (channel==='stable'&&version.includes('-')))throw Error('Invalid name/version for '+channel)
  const scope=kind==='plugin'?'plugins':kind
  const list=scopes[scope]??=[]
  if(list.some(p=>p.name===name))throw Error('Duplicate package '+name)
  const file=name+'-'+version+'-windows-x64'+suffix+'.'+ext
  const dir=github?'pkg-'+name+'-'+version:kind==='plugin'?'plugins/'+name+'/'+version:scope+'/releases/'+version
  const relative=dir+'/'+file
  const target=ensure(path.join(out,relative))
  build(target)
  const bytes=readFileSync(target)
  if(!bytes.length||bytes.length>({plugin:128,frontend:16,workbench:256})[kind]*1024*1024)throw Error('Oversized '+file)
  const sha256=createHash('sha256').update(bytes).digest('hex')
  list.push({kind,name,displayName,version,origin,requires,path:relative,size:bytes.length,sha256,
    notes:notes[name]??doc.description??displayName+' '+version})
}
let bundledShell
if(['all','workbench'].includes(only)){
  const meta=read(path.join(input,'rmt-version.json'))
  if(meta.local||meta.test!==test||meta.arch!=='x64'||meta.draft!==draft||'workbenchZip' in meta)
    throw Error('Expected a standard build with matching mode and architecture')
  const zip=path.join(input,'rmt-workbench-'+meta.version+'-windows-x64.zip')
  if(JSON.stringify(JSON.parse(extract(zip,'rmt-version.json')))!==JSON.stringify(meta))throw Error('Incorrect build marker')
  for(const file of ['rmt-workbench.exe','rmt-updater.exe']){
    const bytes=extract(zip,file)
    if(!bytes.includes('RMT-DISTRIBUTION-'+(test?'TEST':'RELEASE')+'-V1')||(!test&&!bytes.includes(pub)))throw Error('Unexpected build or missing public key pin in '+file)
  }
  // 0.9.5 and 0.9.6 updaters reject new top-level plugin paths. Only the
  // transition OTA carries the unmodified ZIP in the signed version marker.
  // The manually installed archive always uses the regular plugin layout.
  const bridge=meta.version==='0.9.7'
  const host=o.range??(bridge?'>=0.9.5, <1.0.0':'>=0.9.7, <1.0.0')
  if(bridge||only==='all'){
    bundledShell=extract(zip,shellPath)
    if(!bundledShell.length||bundledShell.length>16*1024*1024)throw Error('Invalid bundled workbench plugin')
  }
  add('workbench',{...meta,name:'rmt-workbench',displayName:'若梦兔 AI 工作台'},'official',{host},'zip',target=>{
    if(!bridge)return write(target,readFileSync(zip))
    rewrite(zip,target,'rmt-version.json',{...meta,workbenchZip:bundledShell.toString('base64')},shellPath)
    const manual=path.join(path.dirname(target),path.basename(zip))
    const bytes=readFileSync(zip)
    write(manual,bytes)
    write(manual+'.sig',sign(null,bytes,key))
  },bridge?'-update':'')
}
if(only!=='workbench'){
  for(const file of readdirSync(path.join(input,'plugins')).filter(name=>name.endsWith('.zip')).sort()){
    if(only==='frontend'&&!file.startsWith(shell+'-'))continue
    const zip=path.join(input,'plugins',file)
    const doc=JSON.parse(extract(zip,'plugin.json'))
    const ext=doc.extensions?.['local.rmt.workbench']
    if(doc.name===shell){
      if(only==='plugins')continue
      const spec=ext?.workbench
      if(file!==shell+'-'+doc.version+'-windows-x64.zip'||spec?.api!==3||spec.entry!=='index.html'||
        !Array.isArray(spec.modules)||!spec.modules.length||typeof ext.requires?.host!=='string'||!ext.requires.host.trim())
        throw Error('Invalid default workbench plugin '+file)
      if(bundledShell&&!bundledShell.equals(readFileSync(zip)))
        throw Error('The standalone and bundled workbench plugins do not match')
      const version=o.ui??doc.version
      add('frontend',{...doc,name:'frontend',version},'official',ext.requires,'rmtplugin',target=>{
        if(version===doc.version)return run('plugin',zip,o.key,target)
        // Fixture only: simulate an independently updated workbench plugin.
        const fixture=target+'.zip'
        rewrite(zip,fixture,'plugin.json',{...doc,version})
        try{run('plugin',fixture,o.key,target)}finally{unlinkSync(fixture)}
      })
      continue
    }
    if(only==='frontend')continue
    const origin=bundled.includes(doc.name)?'bundled':optional.includes(doc.name)?'optional':'community'
    if(origin==='community'&&doc.name!=='text-utils')throw Error('Unlisted community plugin '+doc.name)
    const requires=ext?.requires??{}
    if(doc.name==='text-utils')requires.runtime??={node:'>=22'}
    add('plugin',doc,origin,requires,origin==='community'?'zip':'rmtplugin',
      f=>origin==='community'?write(f,readFileSync(zip)):run('plugin',zip,o.key,f))
  }
  if(only!=='plugins'&&!scopes.frontend)throw Error('Missing default workbench plugin')
}
for(const [scope,items] of Object.entries(scopes)){
  const payload=JSON.stringify({schema:1,test,draft,platform:'windows-x64',scope,channel,items})
  const signature=sign(null,Buffer.from('RMTINDEX1\n'+payload),key).toString('base64')
  const dest=github?'rmt-'+scope+'-'+channel+'/index.json':
    scope+'/'+(scope==='plugins'&&channel==='stable'?'index':channel)+'.json'
  const raw=JSON.stringify({payload,signature})
  if(Buffer.byteLength(raw)>1024*1024)throw Error('Oversized index')
  write(path.join(out,dest),raw)
  console.log(dest,items.length,'assets')
}
