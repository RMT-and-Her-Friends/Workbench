import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {mkdirSync,mkdtempSync,readFileSync,readdirSync,rmSync,writeFileSync} from 'node:fs'
import {tmpdir} from 'node:os'
import path from 'node:path'
import test from 'node:test'
import {packageUI,stageExtensions} from '../tools/stage-plugins.mjs'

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
  const list=process.platform==='win32'
    ?execFileSync('tar.exe',['-tf',zip],{encoding:'utf8'})
    :execFileSync('python3',['-c','import zipfile,sys; print(*zipfile.ZipFile(sys.argv[1]).namelist(),sep="\\n")',zip],{encoding:'utf8'})
  assert.deepEqual(list.trim().split(/\r?\n/).sort(),['info.js','layout.html','main.js','plugin.json','style.css'])
  const dir=path.join(root,'plugins')
  mkdirSync(dir)
  writeFileSync(path.join(dir,name),readFileSync(zip))
  const host=stageExtensions(root)
  assert(readdirSync(dir).includes(name))
  assert(!host.includes('plugins/'+name))
  frontend.modules=['../info.js']
  save()
  assert.throws(()=>packageUI(source,root),/Invalid UI plugin modules/)
})
