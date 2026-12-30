// Deliberate process exits only in explicitly instrumented debug services
// inside this unique temporary data directory. Never opens a WebView or model.
import assert from 'node:assert/strict'
import {spawn,execFileSync} from 'node:child_process'
import {randomUUID} from 'node:crypto'
import {once} from 'node:events'
import {mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {createInterface} from 'node:readline'
import {contractDigest} from '../sdk/service.mjs'
import {architectureTarget,root} from '../tools/test-scope.mjs'

// Keep fault-injection builds out of the regular target/debug used for staging.
// A child of the desktop suite already has a private, per-checkout build cache.
const built=process.argv.includes('--built')
const target=built?path.resolve(root,process.env.CARGO_TARGET_DIR||'target'):
  architectureTarget(!!process.env.RMT_ARCHITECTURE_DESKTOP)
if(!built)execFileSync(process.env.CARGO||'cargo',
  ['build','--locked','-p','rmt-macro-service','-p','rmt-ai-service','--features','rmt-service-sdk/receipt-fixture'],
  {stdio:'inherit',cwd:root,windowsHide:true,env:{...process.env,CARGO_TARGET_DIR:target}})
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-receipts-'))
const debug=path.join(target,'debug')
const stamps={macro:'a'.repeat(64),ai:'b'.repeat(64)}
async function run(service,point,test){
  const bin=path.join(debug,'rmt-'+service+'-service'+(process.platform==='win32'?'.exe':''))
  assert.ok((await readFile(bin)).includes('RMT_RECEIPT_TEST_EXIT'),'expected instrumented service')
  const child=spawn(bin,['--serve'],{cwd:home,windowsHide:true,stdio:['pipe','pipe','inherit'],
    env:{SystemRoot:process.env.SystemRoot,TEMP:os.tmpdir(),TMP:os.tmpdir(),TMPDIR:os.tmpdir(),
      RMT_RECEIPT_TEST_HOME:home,RMT_RECEIPT_TEST_EXIT:point}})
  const exit=once(child,'close')
  const ready=Promise.withResolvers()
  const inbox=new Map()
  let serial=0
  const send=data=>child.stdin.write(JSON.stringify(data)+'\n')
  const timer=setTimeout(()=>child.kill(),45000)
  try{
    await once(child,'spawn')
    createInterface({input:child.stdout}).on('line',line=>{
      const msg=JSON.parse(line)
      if(msg.op==='ready')ready.resolve(msg)
      else if(msg.rpc!=null){
        assert.equal(msg.op,'entries')
        send({rpc:msg.rpc,result:[]})
      }else if(msg.id&&msg.epoch==='runtime'){
        inbox.get(msg.id)?.resolve(msg)
        inbox.delete(msg.id)
      }
    })
    const storage={version:1,id:(service==='macro'?'c':'d').repeat(64),directory:home}
    if(service==='macro')storage.exchange=path.join(home,'exchange')
    send({api:1,version:1,registration:1,service,providerStamp:stamps[service],storage,
      permissions:service==='macro'?['data.private','data.exchange']:['data.private']})
    const result=await Promise.race([exit,ready.promise])
    assert.equal(result.service,service)
    assert.equal(result.version,1)
    const doc=JSON.parse(await readFile(path.join(root,'packs',service+'-service/plugin.json'),'utf8'))
    const {contract}=doc.extensions['local.rmt.workbench'].runtimeService
    assert.equal(result.registration.contractId,contract.contractId)
    assert.equal(result.registration.digest,contractDigest(contract),'SDKs agree on the compiled wire contract')
    const methods=Object.keys(contract.operations).filter(key=>!contract.operations[key].picker&&
      (key!=='record'||process.platform==='win32'))
    assert.deepEqual(result.registration.methods.sort(),methods.sort(),'exhaustive native router, excluding host operations')
    async function call(operation,params={},cut=false){
      const id=++serial,reply=Promise.withResolvers()
      inbox.set(id,reply)
      send({id,epoch:'runtime',method:service+'.'+operation,params})
      const response=await Promise.race([exit,reply.promise])
      if(cut){
        assert.deepEqual(response,[81,null],'must exit before delivering the receipt '+JSON.stringify(response))
        return
      }
      assert.ok(!Array.isArray(response),'unexpected exit in '+operation)
      if(response.error)throw Object.assign(Error(response.error.detail),response.error)
      return response.value
    }
    await test(call)
    if(!point){
      send({shutdown:true})
      child.stdin.end()
      assert.deepEqual(await exit,[0,null])
      assert.equal(inbox.size,0)
    }else assert.deepEqual(await exit,[81,null])
  }finally{
    clearTimeout(timer)
    if(child.exitCode===null&&child.signalCode===null){child.kill();await exit}
  }
}

try{
  const first={operationId:randomUUID(),revision:'',referenceVersion:2,
    sharedNames:[],sharedReuse:[],items:[{id:'single',kind:'macro',name:'只导入一次',steps:[]}]}
  const early={...first,operationId:randomUUID()}
  await run('macro','intent',call=>call('importPackage',early,true))
  await run('macro','',async call=>{
    assert.equal((await call('writeStatus',early)).state,'failed')
    assert.deepEqual((await call('open')).library.items,[])
  })
  const cancelled={...first,operationId:randomUUID()}
  await run('macro','prepared',call=>call('importPackage',cancelled,true))
  await run('macro','discarded',call=>call('writeStatus',cancelled,true))
  await run('macro','',async call=>{
    assert.equal((await call('writeStatus',cancelled)).state,'failed')
    assert.deepEqual((await call('open')).library.items,[])
    await assert.rejects(call('importPackage',cancelled),{code:'operationUsed'})
  })
  await run('macro','published',call=>call('importPackage',first,true))
  let imported,updated,restore
  await run('macro','',async call=>{
    const status=await call('writeStatus',{operationId:first.operationId})
    assert.equal(status.state,'committed')
    assert.equal(status.current,true)
    imported=status.revision
    assert.equal(status.value.revision,imported)
    assert.deepEqual(await call('writeStatus',first),status)
    const opened=await call('open')
    assert.equal(opened.revision,imported)
    assert.deepEqual(opened.library.items,first.items)
    // Publication raced the ledger write. Resolving a receipt must never
    // synthesize an authorization from the contents of a recovered library.
    const {rows:[row]}=await call('permissions',{revision:imported})
    assert.ok(row.needsTrust&&!row.trusted)
    const ledger=JSON.parse(await readFile(path.join(home,'macros','access.json'),'utf8'))
    assert.equal(ledger.providerStamp,stamps.macro)
    assert.equal(ledger.rows.single.trusted,false)
    await assert.rejects(call('importPackage',first),{code:'operationUsed'})
    await assert.rejects(call('importPackage',{...first,items:[]}),{code:'operationMismatch'})
    opened.library.items[0].name='后续修改'
    updated={operationId:randomUUID(),revision:imported,referenceVersion:2,library:opened.library,checkpoint:'bulk'}
  })
  await run('macro','published',call=>call('put',updated,true))
  await run('macro','',async call=>{
    const later=await call('writeStatus',updated)
    assert.equal(later.current,true)
    const saved=await call('writeStatus',first)
    assert.equal(saved.state,'committed')
    assert.equal(saved.current,false)
    assert.equal(saved.value,undefined)
    const versions=await call('versions')
    assert.equal(versions.revision,later.revision)
    restore={operationId:randomUUID(),revision:later.revision,id:versions.versions[0].id,referenceVersion:2}
  })
  await run('macro','published',call=>call('restore',restore,true))
  await run('macro','',async call=>{
    const result=await call('writeStatus',restore)
    assert.equal(result.state,'committed')
    assert.deepEqual(result.value.library.items,first.items)
    assert.deepEqual((await call('open')).library.items,first.items)
    assert.equal((await call('writeStatus',updated)).current,false)
    assert.equal((await call('writeStatus',first)).current,false)
  })
  const macroLog=await readFile(path.join(home,'macros','write-receipts.json'),'utf8')
  assert.doesNotMatch(macroLog,/只导入一次|后续修改/)
  console.log('PASS real process exits at intent, during recovery, before and after macro publication, one import, put, restore, old revision and ID collision')

  const id=randomUUID(),chatDir=path.join(home,'ai','chats'),file=path.join(chatDir,id+'.json')
  await mkdir(chatDir,{recursive:true})
  const chat={id,title:'原始会话',created:1,updated:2,messages:[
    {role:'user',content:'私密正文'},{role:'assistant',content:'旧答复',model:'fixture',status:'done'}]}
  await writeFile(file,JSON.stringify(chat))
  let change
  await run('ai','',async call=>{
    const initial=await call('read',{id})
    change={...initial,title:'确认落盘',operationId:randomUUID()}
    assert.equal((await call('writeStatus',change)).state,'unknown')
  })
  const abort={...change,operationId:randomUUID()}
  await run('ai','prepared',call=>call('put',abort,true))
  await run('ai','',async call=>{
    assert.equal((await call('writeStatus',abort)).state,'failed')
    assert.equal((await call('read',{id})).revision,change.revision)
  })
  await run('ai','published',call=>call('put',change,true))
  await run('ai','',async call=>{
    const result=await call('writeStatus',change)
    assert.equal(result.state,'committed')
    assert.equal(result.baseRevision,change.revision)
    assert.equal(result.current,true)
    let record=await call('read',{id})
    assert.equal(result.value.revision,record.revision)
    await assert.rejects(call('put',change),{code:'operationUsed'})
    await assert.rejects(call('put',{...change,title:'第二次'}),{code:'operationMismatch'})
    for(let n=0;n<20;n++){
      const result=await call('put',{...record,title:'继续修改'+n,operationId:randomUUID()})
      record.revision=result.revision
    }
    const stale=await call('writeStatus',change)
    assert.equal(stale.current,false)
    assert.equal(stale.state,'committed')
    assert.equal(stale.value,undefined)
    assert.equal((await call('read',{id})).title,'继续修改19')
  })
  const log=await readFile(path.join(home,'ai','write-receipts.json'),'utf8')
  assert.doesNotMatch(log,/私密正文|旧答复|确认落盘/)
  console.log('PASS real chat process exits around publication, original record, ID binding, later revisions and more than 16 receipts')
}finally{
  assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
  assert.ok(path.basename(home).startsWith('rmt-receipts-'))
  await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:100})
}
