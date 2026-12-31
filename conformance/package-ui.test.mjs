import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {execFileSync,spawnSync} from 'node:child_process'
import {buildWorkspace,copySources} from './independent-ui.mjs'
import {fileURLToPath,pathToFileURL} from 'node:url'
import {appendFileSync,mkdirSync,mkdtempSync,readFileSync,readdirSync,rmSync,writeFileSync} from 'node:fs'
import {tmpdir} from 'node:os'
import path from 'node:path'
import test from 'node:test'
import {packageUI,stageExtensions} from '../tools/stage-plugins.mjs'

function contents(zip){
  const list=process.platform==='win32'
    ?execFileSync('tar.exe',['-tf',zip],{encoding:'utf8'})
    :execFileSync('python3',['-c','import zipfile,sys; print(*zipfile.ZipFile(sys.argv[1]).namelist(),sep="\\n")',zip],{encoding:'utf8'})
  return list.trim().split(/\r?\n/).sort()
}

test('standalone UI package only ships declared files and stays out of the host',t=>{
  const root=mkdtempSync(path.join(tmpdir(),'rmt-standalone-'))
  t.after(()=>rmSync(root,{recursive:true,force:true}))
  const source=path.join(root,'source')
  mkdirSync(source)
  const frontend={api:1,permissions:[],modules:['info.js'],layout:true}
  const manifest={name:'standalone-test',version:'1.0.0',extensions:{'local.rmt.workbench':{frontend}}}
  const save=()=>writeFileSync(path.join(source,'plugin.json'),JSON.stringify(manifest))
  save()
  for(const file of ['main.js','info.js','style.css','layout.html','unrelated.js'])
    writeFileSync(path.join(source,file),'')
  const name=packageUI(source,root)
  assert.equal(name,'standalone-test-1.0.0.zip')
  const zip=path.join(root,name)
  assert.deepEqual(contents(zip),['info.js','layout.html','main.js','plugin.json','style.css'])
  const dir=path.join(root,'plugins')
  mkdirSync(dir)
  writeFileSync(path.join(dir,name),readFileSync(zip))
  const inventory={}
  const host=stageExtensions(root,inventory)
  assert(readdirSync(dir).includes(name))
  assert(!host.includes('plugins/'+name))
  assert(host.includes('plugins/rmt-workbench-ui.zip'))
  assert.equal(host.length,Object.keys(inventory).length)
  for(const [id,{files}] of Object.entries(inventory)){
    const archive=path.join(dir,id+'.zip')
    assert.deepEqual(Object.keys(files).sort(),contents(archive))
    const entry=id==='rmt-macro'?'workspace-theme.js':'plugin.json'
    const bytes=process.platform==='win32'?execFileSync('tar.exe',['-xOf',archive,entry]):
      execFileSync('python3',['-c','import zipfile,sys; sys.stdout.buffer.write(zipfile.ZipFile(sys.argv[1]).read(sys.argv[2]))',archive,entry])
    assert.equal(createHash('sha256').update(bytes).digest('hex'),files[entry])
  }
  const shell=contents(path.join(dir,'rmt-workbench-ui.zip'))
  assert(shell.includes('views/window.js')&&shell.includes('styles/shell.css')&&shell.includes('updates.js'))
  assert(!shell.some(file=>file.startsWith('workspace-')||file==='workspace.html'||file.includes('sdk/')||file==='protocol.js'))
  for(const id of ['chat','macro']){
    const workspace=contents(id==='chat'?buildWorkspace(root,id):path.join(dir,'rmt-'+id+'.zip'))
    assert(workspace.includes('workspace-theme.js')&&workspace.includes('workspace-layout.js'))
    assert(!workspace.includes('shell.js'))
  }
  frontend.modules=['../info.js']
  save()
  assert.throws(()=>packageUI(source,root),/Invalid UI plugin modules/)
})

test('workbench packages use the same tool and reject files outside the manifest root',t=>{
  const dir=mkdtempSync(path.join(tmpdir(),'rmt-workbench-'))
  t.after(()=>rmSync(dir,{recursive:true,force:true}))
  const doc={name:'custom-shell',version:'1.0.0',extensions:{'local.rmt.workbench':{
    workbench:{api:3,entry:'index.html',modules:['layout/app.js']}}}}
  const manifest=()=>writeFileSync(path.join(dir,'plugin.json'),JSON.stringify(doc))
  mkdirSync(path.join(dir,'layout'))
  for(const file of ['layout/app.js','index.html','private.txt'])writeFileSync(path.join(dir,file),'example')
  manifest()
  assert.deepEqual(contents(path.join(dir,packageUI(dir,dir))),['index.html','layout/app.js','plugin.json'])
  doc.extensions['local.rmt.workbench'].workbench.modules=['../outside.js']
  manifest()
  assert.throws(()=>packageUI(dir,dir),/Invalid UI plugin modules/)
})

test('each workspace passes its own version check and builds in a source tree with no shell',t=>{
  const dir=mkdtempSync(path.join(tmpdir(),'rmt-ui-thin-'))
  t.after(()=>rmSync(dir,{recursive:true,force:true}))
  for(const id of ['macro','chat']){
    const zip=buildWorkspace(dir,id)
    const names=contents(zip)
    assert(names.includes('ui-platform.js')&&names.includes('workspace-layout.js'))
    assert(!names.includes('ui-build.json')&&!names.includes('shell.js'))
    const module=process.platform==='win32'?execFileSync('tar.exe',['-xOf',zip,'ui-controls.js']):
      execFileSync('python3',['-c','import sys,zipfile; sys.stdout.buffer.write(zipfile.ZipFile(sys.argv[1]).read("ui-controls.js"))',zip])
    assert.deepEqual(module,readFileSync(new URL('../ui/kit/ui-controls.js',import.meta.url)))
  }
})

test('only actual consumers follow changes to UI implementation and adapters',async t=>{
  const dir=mkdtempSync(path.join(tmpdir(),'rmt-ui-inputs-'))
  t.after(()=>rmSync(dir,{recursive:true,force:true}))
  copySources(dir,['macro','chat','workbench','task-center'])
  const {releaseSources,sourceInventory}=await import(pathToFileURL(path.join(dir,'tools/release-sources.mjs')))
  const names=['rmt-macro','rmt-chat','rmt-workbench-ui','rmt-task-center']
  const hash=()=>names.map(only=>releaseSources(sourceInventory({only})).get(only).sha256)
  function affects(file,expected){
    const before=hash()
    appendFileSync(path.join(dir,file),'\n/* fixture */\n')
    const after=hash()
    assert.deepEqual(names.filter((id,i)=>before[i]!==after[i]),expected,file)
  }
  affects('packs/workbench/shell.js',['rmt-workbench-ui'])
  affects('packs/workbench/styles/journal.css',['rmt-workbench-ui'])
  affects('packs/workbench/ui-platform.js',['rmt-workbench-ui'])
  affects('ui/kit/ui-controls.js',names.slice(0,3))
  affects('ui/kit/styles/base.css',names.slice(0,3))
  affects('ui/kit/ui-platform.js',names.slice(0,2))
  affects('ui/kit/workspace.html',names.slice(0,2))
  affects('packs/macro/main.js',['rmt-macro'])
})

test('the normal syntax pass links only packaged UI modules and never executes plugin code',t=>{
  const root=mkdtempSync(path.join(tmpdir(),'rmt-ui-link-'))
  t.after(()=>rmSync(root,{recursive:true,force:true}))
  const dir=path.join(root,'packs/sample')
  mkdirSync(dir,{recursive:true})
  const other=path.join(root,'packs/other')
  mkdirSync(other)
  writeFileSync(path.join(other,'helper.js'),'export const value=42')
  const write=(file,source)=>writeFileSync(path.join(dir,file),source)
  const frontend={api:1,permissions:[],modules:[]}
  const check=source=>{
    write('main.js',source+'\nthrow Error("evaluated a plugin")')
    write('plugin.json',JSON.stringify({extensions:{'local.rmt.workbench':{frontend}}}))
    return spawnSync(process.execPath,['--experimental-vm-modules','--disable-warning=ExperimentalWarning',
      fileURLToPath(new URL('../tools/check-scripts.mjs',import.meta.url)),'packs/sample/main.js'],
    {cwd:root,encoding:'utf8',windowsHide:true})
  }
  write('helper.js','export const value=42')
  const valid="import {value} from './helper.js'"
  for(const source of [valid,"import {value} from '../other/helper.js'"]){
    const result=check(source)
    assert.notEqual(result.status,0)
    assert.match(result.stderr,/未声明的模块/)
  }
  frontend.modules=['helper.js']
  const missing=check("import {absent} from './helper.js'")
  assert.notEqual(missing.status,0)
  assert.match(missing.stderr,/absent/)
  const ok=check(valid)
  assert.equal(ok.status,0,ok.stderr)
  write('helper.js',"import './main.js'\nexport const value=42")
  const cycle=check(valid)
  assert.equal(cycle.status,0,cycle.stderr)
  assert.match(cycle.stderr,/静态导入环.*helper\.js.*main\.js/)
})

// 模拟另一个发行组合，不随宿主附送标准外壳。
test('发行选择依据入口声明选择外壳并从普通插件中剔除',async()=>{
  const {distributionSelection}=await import('../tools/stage-plugins.mjs')
  const ui={version:'2.0.0',files:{'index.html':'html','plugin.json':'manifest'},shell:true}
  const other={version:'1.0.0',files:{'plugin.json':'manifest'}}
  const inventory={'custom-shell':ui,'demo':other}
  const result=distributionSelection(inventory)
  assert.equal(result.workbench.name,'custom-shell')
  assert.deepEqual(result.plugins,{demo:other})
  assert.throws(()=>distributionSelection({...inventory,second:ui}),/外壳/)
  assert.throws(()=>distributionSelection({demo:other}),/外壳/)
})
