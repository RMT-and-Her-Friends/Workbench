import test from 'node:test'
import assert from 'node:assert/strict'
import {generateKeyPairSync,verify} from 'node:crypto'
import {execFileSync,spawnSync} from 'node:child_process'
import {mkdirSync,mkdtempSync,readFileSync,readdirSync,rmSync,writeFileSync} from 'node:fs'
import path from 'node:path'
import os from 'node:os'
import {fileURLToPath} from 'node:url'
import {stageExtensions,copyUIArchives} from '../tools/stage-plugins.mjs'

const {privateKey,publicKey}=generateKeyPairSync('ed25519')
const pem=privateKey.export({type:'pkcs8',format:'pem'})
const spki=publicKey.export({type:'spki',format:'pem'})
const raw=Buffer.from(publicKey.export({format:'jwk'}).x,'base64url').toString('base64')
const wrong=generateKeyPairSync('ed25519').privateKey.export({type:'pkcs8',format:'pem'})
const cli=fileURLToPath(new URL('../tools/actions-sign.mjs',import.meta.url))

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
  const marker=JSON.stringify({version:'1.0.0',arch:'x64',test:true})
  for(const target of [dir,input])writeFileSync(path.join(target,'rmt-version.json'),marker)
  const programs=['rmt-workbench.exe','rmt-updater.exe']
  for(const name of programs)writeFileSync(path.join(dir,name),'RMT-DISTRIBUTION-TEST-V1')
  const bundle=path.join(input,'rmt-workbench-1.0.0-windows-x64.zip')
  tar(dir,'-acf',bundle,'rmt-version.json',...programs,...entries)
  const env={...process.env}
  delete env.RMT_PRIVATE_DRAFT
  const invoke=(out,selection='all')=>spawnSync(process.execPath,
    ['tools/distribute.mjs','--input',input,'--out',path.join(dir,out),'--key',key,'--test','--only',selection],
    {env,encoding:'utf8',windowsHide:true})
  const result=invoke('complete')
  assert.equal(result.status,0,result.stderr)
  const index=(out,scope='plugins')=>JSON.parse(JSON.parse(readFileSync(path.join(dir,out,'rmt-'+scope+'-beta/index.json'))).payload).items
  assert.equal(index('complete','workbench')[0].requires.host,'>=0.9.7, <2.0.0')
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
})

test('Windows signs the packaged workbench plugin once and preserves it in the transition update',
  {skip:process.platform!=='win32'},t=>{
  const dir=mkdtempSync(path.join(os.tmpdir(),'rmt-release-'))
  t.after(()=>rmSync(dir,{recursive:true,force:true}))
  const file=name=>path.join(dir,name)
  const put=(name,data)=>writeFileSync(file(name),data)
  const tar=(...args)=>execFileSync('tar.exe',args,{cwd:dir,windowsHide:true})
  const fromZip=(zip,name)=>tar('-xOf',zip,name)
  const ui='plugins/rmt-workbench-ui.zip'
  const host='rmt-workbench-0.9.7-windows-x64.zip'
  const requires={host:'>=0.9.7, <1.0.0'}
  const workbench={api:3,entry:'index.html',modules:['shell.js']}
  mkdirSync(file('plugins'))
  put('plugin.json',JSON.stringify({name:'rmt-workbench-ui',version:'1.5.0',
    extensions:{'local.rmt.workbench':{requires,workbench}}}))
  put('index.html','<script src="shell.js"></script>')
  put('shell.js','export default {}')
  tar('-acf',ui,'plugin.json','index.html','shell.js')
  const bytes=readFileSync(file(ui))
  put('rmt-version.json',JSON.stringify({version:'0.9.7',test:false,arch:'x64'}))
  for(const name of ['rmt-workbench.exe','rmt-updater.exe'])put(name,'RMT-DISTRIBUTION-RELEASE-V1 '+raw)
  tar('-acf',host,'rmt-version.json','rmt-workbench.exe','rmt-updater.exe',ui)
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
  assert.equal(item('workbench').requires.host,'>=0.9.5, <1.0.0')
  assert.equal(frontend.version,'1.5.0')
  assert.deepEqual(frontend.requires,requires)
  const signed=readFileSync(file('out/'+frontend.path))
  assert(verify(null,signed.subarray(0,-64),publicKey,signed.subarray(-64)))
  assert.deepEqual(signed.subarray(11,-64),bytes)
  assert(!readdirSync(file('out')).includes('rmt-plugins-beta'))
  const update='out/'+item('workbench').path
  assert.match(update,/-update\.zip$/)
  assert(!tar('-tf',update).toString().includes(ui))
  assert.deepEqual(Buffer.from(JSON.parse(fromZip(update,'rmt-version.json')).workbenchZip,'base64'),bytes)
  assert.deepEqual(fromZip(update.replace('-update.zip','.zip'),ui),bytes)
})
