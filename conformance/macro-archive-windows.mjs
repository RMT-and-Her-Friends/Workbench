// 真实工作区、服务与临时资料，只编辑不执行输入步骤。
import assert from 'node:assert/strict'
import {mkdtemp,rm} from 'node:fs/promises'
import {createServer} from 'node:net'
import os from 'node:os'
import path from 'node:path'
import {launch} from './windows.mjs'
import {macroFile} from './plugin-data.mjs'
import {createHash} from 'node:crypto'
import {writeFile} from 'node:fs/promises'

assert.ok(process.env.RMT_ARCHITECTURE_DESKTOP&&process.env.RMT_TEST_DISTRIBUTION==='1')
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-archive-'))
let app,page
async function open(){
  const socket=createServer()
  await new Promise(resolve=>socket.listen(0,'127.0.0.1',resolve))
  const {port}=socket.address()
  await new Promise(resolve=>socket.close(resolve))
  app=await launch({home,port})
  page=await app.main.workspace('rmt-macro')
  await page.wait('document.querySelector("[data-role=home-macro-new]")?.disabled===false')
}
const call=(method,params={})=>page.eval(`import('./protocol.js').then(({request})=>request(${JSON.stringify(method)},${JSON.stringify(params)}))`)
async function click(selector){
  const el='document.querySelector('+JSON.stringify(selector)+')'
  await page.wait(el+'&&!'+el+'.disabled&&!'+el+'.closest("[inert]")')
  await page.eval(el+'.click();true')
}
try{
  await open()
  const list=()=>call('macro.recordingDrafts')
  assert.deepEqual((await list()).items,[])
  const draft={events:[{event:{name:'press_key',key:'F15'},selected:true,variants:[],gapMs:0}],warnings:[]}
  const data=JSON.stringify({version:1,nonce:crypto.randomUUID(),draft})
  const id=createHash('sha256').update(data).digest('hex')
  await writeFile(macroFile(home,'..','recording-drafts',id+'.json'),data,{flag:'wx'})
  await app.close()
  app=null
  await open()
  const result=await list()
  assert.equal(result.items[0].id,id)
  assert.ok(!JSON.stringify(result).includes('F15'))
  const prepare=async action=>({ticket:(await call('macro.prepareRecordingDraft',{action,id})).review.ticket})
  const commit=ticket=>call('macro.commitRecordingDraft',ticket)
  const approve=label=>{
    app.expectDraft(['确认本次操作？','请求插件　rmt-macro','服务　macro.commitRecordingDraft','服务插件　rmt-macro-service',
      '请核对本次录制草稿操作。内容可能包含敏感信息。',label,'草稿 '+id+' · '+Buffer.byteLength(data)+' 字节',
      '可能包含按键、文字、窗口标识、插件事件及画面。不会启动采集或执行步骤。','','如果没有主动核对本次请求，请选择取消。'].join('\n'))
  }
  await assert.rejects(commit(await prepare('remove')))
  assert.equal((await list()).items.length,1)
  const ticket=await prepare('read')
  approve('将录制内容交给本次请求的工作区预览')
  assert.deepEqual((await commit(ticket)).draft,draft)
  await assert.rejects(commit(ticket))
  assert.equal(app.reviews.filter(r=>r.kind==='prepared').length,2)
  console.log('通过：重启后只列元数据，拒绝删除后仍可确认读取，读票据不可重放')
  await click('[data-role=home-macro-new]')
  await click('[data-role=macro-record]')
  await click('[data-role=record-list]')
  approve('将录制内容交给本次请求的工作区预览')
  await click('[data-role=record-read]')
  await page.wait('document.querySelector("#macro-record.mr-preview pre")?.textContent.includes("F15")')
  assert.equal(await page.eval('document.querySelector("[data-role=record-selected]").checked'),false)
  await click('[data-role=record-discard]')
  await click('[data-role=record-confirm-discard]')
  assert.equal((await list()).items.length,1)
  console.log('通过：工作区恢复预览未勾选，关闭未删除原件')
  approve('永久删除这份本机草稿，不影响已插入的步骤')
  await commit(await prepare('remove'))
  assert.deepEqual((await list()).items,[])
  console.log('通过：确认后仅删除指定草稿')
}catch(error){
  console.error(await page?.eval('document.querySelector("#macro-record")?.innerText').catch(()=>null))
  console.error(app?.reviews.filter(r=>r.kind==='prepared').at(-1))
  throw error
}finally{
  await app?.close()
  assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
  await rm(home,{recursive:true,force:true,maxRetries:8,retryDelay:200})
}
