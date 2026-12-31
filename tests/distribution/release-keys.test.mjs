import test from 'node:test'
import assert from 'node:assert/strict'
import {createHash,generateKeyPairSync,verify} from 'node:crypto'
import {execFileSync,spawnSync} from 'node:child_process'
import {mkdirSync,mkdtempSync,readFileSync,readdirSync,rmSync,writeFileSync} from 'node:fs'
import path from 'node:path'
import os from 'node:os'
import {fileURLToPath} from 'node:url'
import {stageExtensions,copyUIArchives} from '../../tools/stage-plugins.mjs'

const {privateKey,publicKey}=generateKeyPairSync('ed25519')
const pem=privateKey.export({type:'pkcs8',format:'pem'})
const spki=publicKey.export({type:'spki',format:'pem'})
const raw=Buffer.from(publicKey.export({format:'jwk'}).x,'base64url').toString('base64')
const wrong=generateKeyPairSync('ed25519').privateKey.export({type:'pkcs8',format:'pem'})
const cli=fileURLToPath(new URL('../../tools/ci/actions-sign.mjs',import.meta.url))

// 隔离样本使用临时公钥和占位程序，宿主 ZIP 的归属、摘要与实际文件对应。
function hostArchive(dir,input,plugins,{test=true,manifest=true}={}){
  const version='1.2.1',arch='x64'
  const programs=['rmt-workbench.exe','rmt-updater.exe','vcruntime140.dll','vcruntime140_1.dll']
  for(const name of programs)writeFileSync(path.join(dir,name),test?'RMT-DISTRIBUTION-TEST-V1':'RMT-DISTRIBUTION-RELEASE-V1 '+raw)
  const entries=[...programs,...plugins]
  const files=entries.map(name=>({
    path:name,owner:name.startsWith('plugins/')?'plugin/'+path.basename(name,'.zip'):'host',
    sha256:createHash('sha256').update(readFileSync(path.join(dir,name))).digest('hex')
  }))
  const distribution=manifest?{schema:1,shell:plugins.length?'rmt-workbench-ui':null,files}:undefined
  const marker=JSON.stringify({version,arch,test,distribution})
  for(const target of new Set([dir,input]))writeFileSync(path.join(target,'rmt-version.json'),marker)
  const zip=path.join(input,'rmt-workbench-'+version+'-windows-'+arch+'.zip')
  execFileSync('tar.exe',['-acf',zip,'rmt-version.json',...entries],{cwd:dir,windowsHide:true})
  return zip
}

function run(cwd,args,pub,key){
  const result=spawnSync(process.execPath,[cli,...args],{cwd,encoding:'utf8',env:{
    ...process.env,RELEASE_PRIVATE_KEY:key,RELEASE_PUBLIC_KEY:pub,
    GITHUB_ENV:path.join(cwd,'runner-env'),TEMP:cwd,TMP:cwd,TMPDIR:cwd
  }})
  assert.ifError(result.error)
  for(const value of [raw,spki,pem,wrong])
    assert(!(result.stdout+result.stderr).includes(value.split('\n')[1]||value))
  return result.status
}

test('Actions rejects wrong or missing signing keys without logging them',t=>{
  const dir=mkdtempSync(path.join(os.tmpdir(),'rmt-keys-'))
  t.after(()=>rmSync(dir,{recursive:true,force:true}))
  for(const pub of [spki,raw])assert.equal(run(dir,['verify'],pub,pem),0)
  for(const [pub,key] of [[raw,wrong],[raw,''],['',pem],[pem,pem]])
    assert.equal(run(dir,['verify'],pub,key),1)
  assert.deepEqual(readdirSync(dir),[])
})

test('Actions pins only the public key and removes temporary PEM on failure',t=>{
  const dir=mkdtempSync(path.join(os.tmpdir(),'rmt-keys-'))
  t.after(()=>rmSync(dir,{recursive:true,force:true}))
  assert.equal(run(dir,['pin'],spki,''),0)
  assert.equal(readFileSync(path.join(dir,'runner-env'),'utf8'),'RMT_RELEASE_PUBLIC_KEY='+raw+'\n')
  // No package input or signing tools in the isolated directory.
  assert.equal(run(dir,['sign','beta'],raw,pem),1)
  assert.deepEqual(readdirSync(dir),['runner-env'])
})

test('selected UI plugins have independently signed copies and reject substitutions',
  {skip:process.platform!=='win32'},t=>{
  const dir=mkdtempSync(path.join(os.tmpdir(),'rmt-ui-release-'))
  t.after(()=>rmSync(dir,{recursive:true,force:true}))
  const input=path.join(dir,'input'),plugins=path.join(input,'plugins')
  const tar=(cwd,...args)=>execFileSync('tar.exe',args,{cwd,windowsHide:true})
  const key=path.join(dir,'temporary.pem')
  writeFileSync(key,pem)
  mkdirSync(plugins,{recursive:true})
  const inventory={}
  const entries=stageExtensions(dir,inventory)
  writeFileSync(path.join(dir,'plugins','unlisted.zip'),'unselected')
  copyUIArchives(dir,inventory,plugins,'x64')
  assert.equal(readdirSync(plugins).length,entries.length)
  const bundle=hostArchive(dir,input,entries)
  const env={...process.env}
  delete env.RMT_PRIVATE_DRAFT
  const invoke=(out,selection='all',...extra)=>spawnSync(process.execPath,
    ['tools/distribute.mjs','--input',input,'--out',path.join(dir,out),'--key',key,'--test','--only',selection,...extra],
    {env,encoding:'utf8',windowsHide:true})
  const result=invoke('complete')
  assert.equal(result.status,0,result.stderr)
  const index=(out,scope='plugins')=>JSON.parse(JSON.parse(readFileSync(path.join(dir,out,'rmt-'+scope+'-beta/index.json'))).payload).items
  assert.equal(index('complete','workbench')[0].requires.host,'>=1.2.0, <2.0.0')
  assert.equal(index('complete','frontend')[0].requires.host,'>=1.0.0, <2.0.0')
  const items=index('complete')
  assert.deepEqual(items.map(i=>i.name).sort(),Object.keys(inventory).filter(n=>n!=='rmt-workbench-ui').sort())
  for(const item of items){
    assert.equal(item.origin,'optional')
    const manifest=JSON.parse(tar(dir,'-xOf','plugins/'+item.name+'.zip','plugin.json'))
    assert.deepEqual(item.requires,manifest.extensions['local.rmt.workbench'].requires??{})
    const signed=readFileSync(path.join(dir,'complete',item.path))
    assert(verify(null,signed.subarray(0,-64),publicKey,signed.subarray(-64)))
    assert.deepEqual(signed.subarray(11,-64),tar(dir,'-xOf',bundle,'plugins/'+item.name+'.zip'))
  }

  // --ui 只调整独立测试外壳的版本，原插件及整包中的副本不变。
  const trial=invoke('trial','frontend','--ui','9.0.0')
  assert.equal(trial.status,0,trial.stderr)
  const shell=index('trial','frontend')[0]
  const signed=readFileSync(path.join(dir,'trial',shell.path))
  assert(verify(null,signed.subarray(0,-64),publicKey,signed.subarray(-64)))
  writeFileSync(path.join(dir,'trial.zip'),signed.subarray(11,-64))
  assert.equal(JSON.parse(tar(dir,'-xOf','trial.zip','plugin.json')).version,'9.0.0')
  const original='rmt-workbench-ui-'+inventory['rmt-workbench-ui'].version+'-windows-x64.zip'
  assert.deepEqual(readFileSync(path.join(plugins,original)),tar(dir,'-xOf',bundle,'plugins/rmt-workbench-ui.zip'))

  const sample=items.find(item=>item.name==='rmt-task-center')
  const archive=path.join(plugins,sample.name+'-'+sample.version+'-windows-x64.zip')
  for(const file of readdirSync(plugins))if(path.join(plugins,file)!==archive)rmSync(path.join(plugins,file))
  const standalone=invoke('standalone','plugins')
  assert.equal(standalone.status,0,standalone.stderr)
  assert.deepEqual(index('standalone').map(i=>i.name),[sample.name])
  const edited=path.join(dir,'edited')
  mkdirSync(edited)
  tar(edited,'-xf',archive)
  writeFileSync(path.join(edited,'main.js'),'modified')
  const files=Object.keys(inventory[sample.name].files)
  tar(edited,'-acf',archive,...files)
  const rejected=(out,reason,only='plugins')=>{
    const result=invoke(out,only)
    assert.notEqual(result.status,0)
    assert.match(result.stderr,reason)
  }
  rejected('changed',/UI release content mismatch/)
  rejected('different',/Standalone UI differs from the distribution/,'all')
  writeFileSync(path.join(edited,'unexpected.txt'),'extra')
  tar(edited,'-acf',archive,...files,'unexpected.txt')
  rejected('extra',/Unexpected UI release files/)
  writeFileSync(path.join(edited,'plugin.json'),JSON.stringify({name:'unregistered-ui',version:'1.0.0'}))
  tar(edited,'-acf',archive,...files)
  rejected('unknown',/Unlisted community plugin/)
  const minimal=hostArchive(dir,input,[])
  const hostOnly=invoke('minimal','workbench')
  assert.equal(hostOnly.status,0,hostOnly.stderr)
  assert.deepEqual(readFileSync(path.join(dir,'minimal',index('minimal','workbench')[0].path)),readFileSync(minimal))
  hostArchive(dir,input,[],{manifest:false})
  rejected('missing-manifest',/发行清单/,'workbench')
})

test('Windows 分发复用同一份宿主归档，独立签名的外壳与随附副本一致',
  {skip:process.platform!=='win32'},t=>{
  const dir=mkdtempSync(path.join(os.tmpdir(),'rmt-release-'))
  t.after(()=>rmSync(dir,{recursive:true,force:true}))
  const file=name=>path.join(dir,name)
  const put=(name,data)=>writeFileSync(file(name),data)
  const tar=(...args)=>execFileSync('tar.exe',args,{cwd:dir,windowsHide:true})
  const fromZip=(zip,name)=>tar('-xOf',zip,name)
  const ui='plugins/rmt-workbench-ui.zip'
  const requires={host:'>=1.0.0, <2.0.0'}
  const workbench={api:3,entry:'index.html',modules:['shell.js']}
  mkdirSync(file('plugins'))
  put('plugin.json',JSON.stringify({name:'rmt-workbench-ui',version:'1.5.0',
    extensions:{'local.rmt.workbench':{requires,workbench}}}))
  put('index.html','<script src="shell.js"></script>')
  put('shell.js','export default {}')
  tar('-acf',ui,'plugin.json','index.html','shell.js')
  const bytes=readFileSync(file(ui))
  const host=hostArchive(dir,dir,[ui],{test:false})
  // Standalone builds carry the plugin version in the outer filename.
  put('plugins/rmt-workbench-ui-1.5.0-windows-x64.zip',bytes)
  rmSync(file(ui))
  put('key.pem',pem)
  const env={...process.env,RMT_RELEASE_PUBLIC_KEY:raw}
  delete env.RMT_PRIVATE_DRAFT
  const invoke=(...args)=>execFileSync(process.execPath,args,{env,windowsHide:true})
  invoke('tools/distribute.mjs','--input',dir,'--out',file('out'),'--key',file('key.pem'))
  invoke('tools/release-plan.mjs',file('out'))
  const item=scope=>JSON.parse(JSON.parse(readFileSync(file('out/rmt-'+scope+'-beta/index.json'))).payload).items[0]
  const frontend=item('frontend')
  assert.equal(item('workbench').requires.host,'>=1.2.0, <2.0.0')
  assert.equal(frontend.version,'1.5.0')
  assert.deepEqual(frontend.requires,requires)
  const signed=readFileSync(file('out/'+frontend.path))
  assert(verify(null,signed.subarray(0,-64),publicKey,signed.subarray(-64)))
  assert.deepEqual(signed.subarray(11,-64),bytes)
  assert(!readdirSync(file('out')).includes('rmt-plugins-beta'))
  const update='out/'+item('workbench').path
  assert.deepEqual(readdirSync(file(path.dirname(update))),[path.basename(host)])
  assert.deepEqual(readFileSync(file(update)),readFileSync(host))
  assert.deepEqual(fromZip(update,ui),bytes)
})
