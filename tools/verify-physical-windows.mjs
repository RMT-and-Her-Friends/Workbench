// The host remains on a private desktop. Only the opt-in, focused witness
// window receives user input. This check never changes system power settings.
import {spawn,execFileSync} from 'node:child_process'
import {existsSync,mkdirSync,mkdtempSync,writeFileSync,readFileSync,unlinkSync} from 'node:fs'
import path from 'node:path'
import assert from 'node:assert/strict'
import {root} from './checks/test-scope.mjs'

assert.equal(process.platform,'win32')
const target=path.join(root,'target')
mkdirSync(target,{recursive:true})
const dir=mkdtempSync(path.join(target,'physical-'))
console.log('Physical test records',dir)
const file=name=>path.join(dir,name)
const exe=file('PhysicalWindows.exe')
const compiler=path.join(process.env.SystemRoot,'Microsoft.NET','Framework64','v4.0.30319','csc.exe')
execFileSync(compiler,['/nologo','/codepage:65001','/utf8output','/target:winexe','/out:'+exe,
  path.join(root,'tests','helpers','PhysicalWindows.cs')],{stdio:'inherit',windowsHide:true})
const host=spawn(process.execPath,['tools/verify-service-architecture.mjs','--suite','independent-plugin'],
  {cwd:root,env:{...process.env,RMT_PHYSICAL_DIR:dir},stdio:'inherit',windowsHide:true})
const exit=child=>new Promise((resolve,reject)=>{child.once('exit',resolve);child.once('error',reject)})
let form
const timer=setInterval(()=>{
  if(!existsSync(file('ready.json')))return
  clearInterval(timer)
  console.log('Ready for manual F8, left click, suspend, resume, F8 and left click')
  form=exit(spawn(exe,[],{cwd:dir,stdio:'ignore'})).catch(e=>{console.error(e);return 1})
  form.then(()=>{if(!existsSync(file('wake')))writeFileSync(file('cancel'),'')})
},250)
const result=await exit(host)
clearInterval(timer)
if(result!==0)writeFileSync(file('failed'),'')
const closed=await form
unlinkSync(exe)
assert.equal(result,0)
assert.equal(closed,0)
const events=readFileSync(file('observations.tsv'),'utf8').trim().split(/\r?\n/).map(line=>line.split('\t')[1])
assert.deepEqual(events.filter(e=>e!=='display'),
  ['before-key','before-click','suspend','resume','after-key','after-click','verified'])
console.log('PASS Windows power events and manual input sequence, same task IDs and controlled resume')
