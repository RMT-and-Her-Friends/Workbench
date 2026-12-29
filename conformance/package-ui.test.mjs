import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {mkdirSync,mkdtempSync,readFileSync,readdirSync,rmSync,writeFileSync} from 'node:fs'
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
  const host=stageExtensions(root)
  assert(readdirSync(dir).includes(name))
  assert(!host.includes('plugins/'+name))
  assert(host.includes('plugins/rmt-workbench-ui.zip'))
  const shell=contents(path.join(dir,'rmt-workbench-ui.zip'))
  assert(shell.includes('views/window.js')&&shell.includes('styles/shell.css')&&shell.includes('updates.js'))
  assert(!shell.some(file=>file.startsWith('workspace-')||file==='workspace.html'||file.includes('sdk/')||file==='protocol.js'))
  for(const id of ['chat','macro']){
    const workspace=contents(path.join(dir,'rmt-'+id+'.zip'))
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
