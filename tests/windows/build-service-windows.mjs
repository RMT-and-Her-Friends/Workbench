import assert from 'node:assert/strict'
import {copyFile,cp,mkdir,mkdtemp,readFile,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {launch,root,sleep} from '../helpers/windows.mjs'
import {project} from '../../tools/workbench-project.mjs'

const home=await mkdtemp(path.join(os.tmpdir(),'build-'))
const dir=path.join(home,'app')
await mkdir(dir)
const source=path.dirname(process.env.RMT_WORKBENCH_EXE||path.join(root,'target/debug/rmt-workbench.exe'))
for(const file of ['rmt-workbench.exe','vcruntime140.dll','vcruntime140_1.dll'])await copyFile(path.join(source,file),path.join(dir,file))
await cp(path.join(source,'plugins/rmt-workbench-ui.zip'),path.join(dir,'plugins/rmt-workbench-ui.zip'),{recursive:true})
await cp(path.join(root,'packs/build-test'),path.join(home,'plugins/build-test'),{recursive:true})
console.log('Profile',home)
const app=await launch({home,port:9597,executable:path.join(dir,'rmt-workbench.exe')})
const call=(method,params={})=>app.main.eval("import('./protocol.js').then(m=>m.request("+JSON.stringify(method)+","+JSON.stringify(params)+"))")
try{
  assert.deepEqual(await call('services.list'),[])
  const {stamp}=(await call('tools.catalog')).plugins.find(p=>p.name==='build-test')
  await call('plugins.setEnabled',{name:'build-test',stamp,enabled:true})
  await writeFile(path.join(home,'process-grants.json'),JSON.stringify({'build-test':{stamp,projects:{Workbench:project()}}}))
  await app.main.wait("!!document.querySelector('[data-role=build-test]')")
  await app.main.eval("document.querySelector('[data-role=build-test]').click();true")
  await app.main.wait("document.querySelector('dialog[open] button')?.textContent==='Workbench'")
  await app.main.eval("document.querySelector('dialog[open] button').click();true")
  let previous
  for(let i=0;i<1200;i++){
    await sleep(1000)
    const {active,recent}=await call('tasks.snapshot')
    if(i>10&&!active.length&&!recent.length)throw Error('No build task')
    if(active[0]&&active[0].stage!==previous){previous=active[0].stage;console.log(previous,active[0].id)}
    if(recent[0]){
      const done=recent[0]
      assert.equal(done.state,'success',done.result+' '+done.artifacts.join(' '))
      assert.ok(done.artifacts.some(p=>p.endsWith('rmt-workbench.exe')))
      const log=done.artifacts.find(p=>p.endsWith('4.log'))
      console.log((await readFile(log,'utf8')).slice(-350))
      console.log('PASS standalone pipeline built, tested, packaged and started its own isolated executable')
      break
    }
    assert.ok(i<1199,'Pipeline timed out')
  }
}catch(error){
  console.error(await app.main.eval("document.querySelector('.toast')?.textContent"))
  throw error
}finally{await app.close()}
