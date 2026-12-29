// Exercise real timers and the previous release's scoped authorization files.
// Only return literals in an isolated profile. No input events or external IO.
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {mkdir,mkdtemp,readFile,writeFile,rm} from 'node:fs/promises'
import {createServer} from 'node:net'
import os from 'node:os'
import path from 'node:path'
import {launch} from './windows.mjs'

const home=await mkdtemp(path.join(os.tmpdir(),'rmt-legacy-grants-'))
const dir=path.join(home,'macros')
const data=path.join(dir,'library.json'),access=path.join(dir,'access.json')
const ids=['allowed','manual','blocked','unknown']
const items=ids.map((id,i)=>({
  id,kind:'macro',name:id,parent:null,steps:[{id:'value-'+id,kind:'return',value:i+1}],
  triggers:[{enabled:true,id:'timer-'+id,kind:'interval',seconds:1}]
}))
const hash=value=>createHash('sha256').update(JSON.stringify(value,(_,v)=>
  !v||typeof v!=='object'||Array.isArray(v)?v:Object.fromEntries(Object.keys(v).sort().map(k=>[k,v[k]]))
)).digest('hex')
const legacy={}
for(const item of items.slice(0,3)){
  const {id}=item,generation='test-'+id,manual=[hash([id,generation])]
  legacy[id]={source:'导入',content:hash(item),generation,blocked:id==='blocked',
    revoked:false,auto_revoked:id==='manual',manual,
    automatic:id==='manual'?null:[...manual,hash(['trigger',item.triggers[0]])]}
}
const original=JSON.stringify(legacy),library=JSON.stringify({version:1,items})
try{
  await mkdir(dir)
  await writeFile(data,library)
  await writeFile(access,original)
  let previous
  for(const round of [1,2]){
    const socket=createServer()
    await new Promise((resolve,reject)=>socket.once('error',reject).listen(0,'127.0.0.1',resolve))
    const {port}=socket.address()
    await new Promise(resolve=>socket.close(resolve))
    const app=await launch({home,port})
    try{
      const rows=await app.main.eval(`import('./protocol.js').then(async ({runtimeEvents,request})=>{
        window.completed=[]
        runtimeEvents.addEventListener('macro.done',({detail})=>completed.push(detail.returnValue))
        const {revision}=await request('macro.open')
        return (await request('macro.permissions',{revision})).rows
      })`)
      assert.deepEqual(rows.map(r=>[r.id,r.trusted,r.needsTrust,r.blocked]),[
        ['allowed',true,false,false],['manual',true,true,false],
        ['blocked',false,false,true],['unknown',false,true,false]
      ])
      await app.main.wait('completed.length>=2')
      assert.deepEqual(await app.main.eval('Array.from(new Set(completed))'),['1'])
      assert.equal(app.reviews.length,0)
      assert.equal(await readFile(data,'utf8'),library)
      assert.equal(await readFile(path.join(dir,'access.pre-trust.json'),'utf8'),original)
      const migrated=await readFile(access,'utf8')
      if(previous)assert.equal(migrated,previous)
      previous=migrated
      console.log('PASS migration launch',round,'only the approved timer ran, no prompts, unchanged library')
    }finally{await app.close()}
  }
}finally{
  assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
  assert.ok(path.basename(home).startsWith('rmt-legacy-grants-'))
  await rm(home,{recursive:true,force:true,maxRetries:10})
}
