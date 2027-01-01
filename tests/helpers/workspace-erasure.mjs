// 在临时工作区核对卸载、取消清除、宿主确认和回执，独立导出应保持原样。
import assert from 'node:assert/strict'
import {existsSync} from 'node:fs'
import {readFile,writeFile} from 'node:fs/promises'
import path from 'node:path'
import {fixtureData} from './plugin-data.mjs'

export async function verifyPrivateDataRemoval(app){
  assert.equal(process.env.RMT_TEST_SUITE,'workspace-plugins')
  const ui=expr=>app.main.eval(expr)
  const wait=expr=>app.main.wait(expr,{timeout:11000})
  const el=selector=>'document.querySelector('+JSON.stringify(selector)+')'
  const click=async(role,scope='')=>{
    const button=el(scope+' [data-role='+role+']')
    await wait(button+'?.getClientRects().length&&!'+button+'.disabled&&!'+button+'.closest("[inert]")')
    await ui(button+'.click();true')
  }
  const name='plain-editor'
  const install='[data-plugin=plain-editor]'
  const target='[data-store=plain-editor]'
  const source=path.dirname(fixtureData(app.home,name))
  const record=path.join(source,'workspace.json')
  const before=await readFile(record)
  const exported=path.join(app.home,'plain-editor-export.txt')
  await writeFile(exported,'当前草稿',{flag:'wx'})
  const owner=path.basename(source)
  const row=el(target)
  const reviews=()=>app.reviews.filter(r=>r.kind==='erase')
  await click('updates')
  await click('updates-remove',install)
  await click('updates-confirm')
  await wait('!'+el(install)+'&&!!'+el('[data-role=updates-private-data]'))
  assert.deepEqual(await readFile(record),before)
  await click('updates-private-data')
  await wait(row+'?.dataset.state==="retained"')
  assert.equal(await ui(row+'.dataset.owner'),owner)
  assert.ok(await ui(row+'.textContent.includes("已卸载")'))
  assert.ok(await ui(row+'.textContent.includes("独立副本")'))
  app.denyNextReview('erase')
  await click('updates-erase',target)
  await wait('!!'+el('[data-role=updates-private-data]')+'&&'+el('.updates-status')+'?.dataset.error==="true"')
  assert.equal(reviews().length,1)
  assert.ok(reviews()[0].text.includes('资料来源　已卸载 · 独立副本\n资料归属　'+owner+'\n'))
  assert.deepEqual(await readFile(record),before)
  await click('updates-private-data')
  await click('updates-erase',target)
  await wait(row+'?.dataset.state==="cleared"')
  assert.equal(reviews().length,2)
  assert.equal(reviews()[0].text,reviews()[1].text)
  assert.equal(reviews()[1].text.includes('当前草稿'),false)
  assert.equal(reviews()[1].text.includes(app.home),false)
  assert.equal(existsSync(source),false)
  const operation=/操作　([a-f0-9]{64})/.exec(reviews()[1].text)[1]
  assert.ok(await ui(row+'.textContent.includes('+JSON.stringify(operation)+')'))
  assert.equal(await readFile(exported,'utf8'),'当前草稿')
  await click('updates-close')
  await click('updates')
  await click('updates-private-data')
  await wait(row+'?.dataset.state==="cleared"')
  assert.ok(await ui(row+'.textContent.includes("独立副本")'))
  assert.equal(await ui(row+'.dataset.owner'),owner)
  assert.ok(await ui(row+'.textContent.includes('+JSON.stringify(operation)+')'))
  assert.equal(await ui('!!'+el(target+' [data-role=updates-erase]')),false)
  assert.equal(reviews().length,2)
  const query=JSON.stringify({name,owner,operation})
  const receipt=await ui("import('./protocol.js').then(m=>m.request('plugins.storage.eraseReceipt',"+query+"))")
  assert.deepEqual(receipt,{name,owner,operation,files:1,bytes:before.length,state:'complete'})
  await click('updates-close')
  console.log('通过：卸载后保留草稿，确认清除仅影响所选独立副本，回执可查，独立导出仍在',JSON.stringify(receipt))
}
