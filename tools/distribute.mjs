// Assemble signed, immutable release assets locally. No credentials or network.
import {createHash,createPrivateKey,createPublicKey,sign} from 'node:crypto'
import {execFileSync} from 'node:child_process'
import {mkdirSync,readFileSync,readdirSync,writeFileSync} from 'node:fs'
import path from 'node:path'
import {parseArgs} from 'node:util'

const {values:o}=parseArgs({options:{
  input:{type:'string'},out:{type:'string'},key:{type:'string'},test:{type:'boolean'},
  channel:{type:'string',default:'beta'},layout:{type:'string',default:'github'},
  ui:{type:'string'},range:{type:'string',default:'>=0.9.2, <1.0.0'},notes:{type:'string'},
  only:{type:'string',default:'all'}
}})
const {input,out,channel,layout,only}=o,test=!!o.test
const draft=process.env.RMT_PRIVATE_DRAFT
if(draft && (test || channel!=='beta' || layout!=='github' || !/^v[\d.]+-private-signed\.\d+$/.test(draft)))
  throw Error('Invalid private draft configuration')
if(!input||!out||!o.key||!['github','static'].includes(layout)||!['stable','beta'].includes(channel)||
  !['all','workbench','frontend','plugins'].includes(only)||only==='frontend'&&!o.ui)
  throw Error('Expected --input DIR --out NEW_DIR --key KEY.pem [--channel stable|beta] [--layout github|static] [--ui VERSION] [--test]')
const github=layout==='github'
const key=createPrivateKey(readFileSync(o.key))
if(key.asymmetricKeyType!=='ed25519')throw Error('Expected Ed25519')
const pub=Buffer.from(createPublicKey(key).export({format:'jwk'}).x,'base64url').toString('base64')
if(!test&&process.env.RMT_RELEASE_PUBLIC_KEY!==pub)throw Error('Production key does not match RMT_RELEASE_PUBLIC_KEY')
const read=f=>JSON.parse(readFileSync(f,'utf8'))
const notes=o.notes?read(o.notes):{
  'rmt-workbench':'新增软件在线更新和插件中心。支持独立更新界面、切换分发源和失败自动恢复。',
  frontend:'新增插件搜索、版本详情和更新前的宏影响检查。',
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
mkdirSync(out)
const scopes={}
function add(kind,doc,origin,requires,ext,build){
  const {name,version,displayName=name}=doc
  if(!/^[a-zA-Z0-9_-]+$/.test(name)||!/^\d+\.\d+\.\d+([-+][0-9a-zA-Z.-]+)?$/.test(version)||
    (channel==='stable'&&version.includes('-')))throw Error('Invalid name/version for '+channel)
  const scope=kind==='plugin'?'plugins':kind
  const list=scopes[scope]??=[]
  if(list.some(p=>p.name===name))throw Error('Duplicate package '+name)
  const file=name+'-'+version+'-windows-x64.'+ext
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
if(['all','workbench'].includes(only)){
  const meta=read(path.join(input,'rmt-version.json'))
  if(meta.local||meta.test!==test||meta.arch!=='x64'||meta.draft!==draft)throw Error('Wrong build mode or architecture')
  const zip=path.join(input,'rmt-workbench-'+meta.version+'-windows-x64.zip')
  if(JSON.stringify(JSON.parse(extract(zip,'rmt-version.json')))!==JSON.stringify(meta))throw Error('Incorrect build marker')
  for(const file of ['rmt-workbench.exe','rmt-updater.exe']){
    const bytes=extract(zip,file)
    if(!bytes.includes('RMT-DISTRIBUTION-'+(test?'TEST':'RELEASE')+'-V1')||(!test&&!bytes.includes(pub)))throw Error('Unexpected build or missing public key pin in '+file)
  }
  add('workbench',{...meta,name:'rmt-workbench',displayName:'若梦兔 AI 工作台'},'official',{host:o.range},'zip',f=>write(f,readFileSync(zip)))
}
if(o.ui&&['frontend','all'].includes(only)){
  add('frontend',{name:'frontend',displayName:'工作台界面',version:o.ui},'official',{host:o.range},'rmtui',
    f=>run('ui','ui',o.ui,o.range,o.key,f))
}
if(['plugins','all'].includes(only)){
  for(const file of readdirSync(path.join(input,'plugins')).filter(name=>name.endsWith('.zip')).sort()){
    const zip=path.join(input,'plugins',file)
    const doc=JSON.parse(extract(zip,'plugin.json'))
    const origin=bundled.includes(doc.name)?'bundled':optional.includes(doc.name)?'optional':'community'
    if(origin==='community'&&doc.name!=='text-utils')throw Error('Unlisted community plugin '+doc.name)
    const requires=doc.extensions?.['local.rmt.workbench']?.requires??{}
    if(doc.name==='text-utils')requires.runtime??={node:'>=22'}
    add('plugin',doc,origin,requires,origin==='community'?'zip':'rmtplugin',
      f=>origin==='community'?write(f,readFileSync(zip)):run('plugin',zip,o.key,f))
  }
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
