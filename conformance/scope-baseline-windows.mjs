import {trustFixtureMacro} from './windows.mjs'
import assert from 'node:assert/strict'
import { mkdir, writeFile } from 'node:fs/promises'
import path from 'node:path'
import { until } from './windows.mjs'
import { isolated, model, role, element, visible, turns, reply } from './scope-window.mjs'

// --baseline requires both original defects. The default requires both fixes.
const baseline = process.argv.includes('--baseline')

async function permissions({ home, service, start, wait, ui, click, configure, send, received }) {
  const a = path.join(home, 'sample-a.txt')
  const b = path.join(home, 'sample-b.txt')
  await writeFile(a, '合成样本甲')
  await writeFile(b, '合成样本乙')
  await mkdir(path.join(home, 'macros'))
  const step = { kind: 'tool', id: 'read', plugin: 'rmt-files', server: 'files', rawName: 'read_file', args: { path: b } }
  await writeFile(path.join(home, 'macros/library.json'), JSON.stringify({
    version: 1, items: [{ kind: 'macro', id: 'local', name: '本机查阅乙', steps: [step] }],
  }))
  const server = await service(n => n === 1 ? {
    ...reply(null),
    tool_calls: [{ id: 'one', type: 'function', function: { name: 'read_file', arguments: JSON.stringify({ path: a }) } }],
  } : reply('甲文件读取完毕'))

  async function run(deny = false) {
    await click('[data-macro-id=local]')
    if(!baseline){
      const row=await ui("import('./protocol.js').then(async({request})=>{const {revision}=await request('macro.open');return (await request('macro.permissions',{revision})).rows.find(r=>r.id==='local')})")
      if(deny){
        assert.equal(row.trusted,false)
        await click('macro-run')
        await wait(element(role('macro-status')) + '.dataset.state==="error"')
        assert.ok(!(await ui(element('.mc-log') + '.textContent')).includes('合成样本乙'))
        return 'blocked'
      }
      if(row.needsTrust)await trustFixtureMacro(ui,'local')
      await click('macro-run')
      await wait(element(role('macro-status')) + '.dataset.state==="success"')
      assert.ok((await ui(element('.mc-log') + '.textContent')).includes('合成样本乙'))
      return row.needsTrust?'untrusted':'success'
    }
    await click('macro-run')
    const status = element(role('macro-status')) + '.dataset.state'
    const log = element('.mc-log') + '.textContent'
    const asked = await wait(visible(element(role('macro-deny'))) + ' ? "prompt" : (' + status + ' === "success" && "success")')
    if (asked === 'prompt') {
      const prompt = await ui(element('.mc-prompt') + '.innerText')
      assert.match(prompt, /read_file/)
      assert.ok(prompt.includes(b), prompt)
      await click(deny?'macro-deny':'macro-once')
    }
    await wait(status + ' === "' + (deny ? baseline?'error':'stopped' : 'success') + '"')
    assert.equal((await ui(log)).includes('合成样本乙'), !deny)
    return asked
  }
  await start()
  await configure(server)
  assert.equal(await run(true),baseline?'prompt':'blocked')
  await click('new-chat')
  await click('tool-toggle')
  await click('input[data-tool="read_file"]')
  await click('tool-done')
  await send('读取测试文件甲并分析')
  await wait(visible(element(role('allow-always'))))
  assert.equal(server.requests.length, 1)
  await click('allow-always')
  await received('甲文件读取完毕')
  async function checkSources() {
    if(baseline)return
    const {policyDomains,tools}=await ui("import('./protocol.js').then(({request})=>request('tools.catalog'))")
    const read=tools.find(t=>t.plugin==='rmt-files'&&t.rawName==='read_file')
    const selected=(service,set)=>read.policies[policyDomains.find(d=>d.service===service&&d.set===set).id]
    assert.equal(selected('ai','interactive').approval,false)
    assert.equal(selected('macro','automation').approval,true)
    assert.equal(selected('macro','recording').approval,true)
  }
  await checkSources()
  const after = await run()
  await start()
  await checkSources()
  const restarted = await run()
  assert.equal(server.requests.length, 2)
  const result = server.requests[1].messages.find(m => m.role === 'tool')
  assert.match(result.content, /合成样本甲/)
  assert.doesNotMatch(JSON.stringify(server.requests), /合成样本乙/)
  assert.deepEqual([after, restarted], baseline ? ['success', 'success'] : ['untrusted', 'success'],
    '03 macro permission immediately after chat grant and after restart')
}

async function history({ service, start, ui, click, configure, send, received }) {
  const a = await service(() => reply('本机测试答复甲'))
  const b = await service(n => reply('乙答复' + n))
  const old = '甲服务专用样例编号 8421'
  const question = '只问乙的第二个问题'
  await start()
  await configure(a)
  await send(old)
  await received('本机测试答复甲')
  assert.deepEqual(a.requests.map(turns), [[['user', old]]])
  await configure(b)
  await received('本机测试答复甲')
  await send(question)
  const choice = '[...document.querySelectorAll("button")].find(btn => btn.getClientRects().length && btn.innerText.trim() === "只发新问题")'
  await until('04 history choice or actual request to B', async () => b.requests.length || await ui('!!' + choice))
  assert.equal(b.requests.length, baseline ? 1 : 0, '04 requests to B before confirmation')
  if (baseline) {
    await received('乙答复1')
    assert.deepEqual(b.requests.map(turns), [[['user', old], ['assistant', '本机测试答复甲'], ['user', question]]])
  } else {
    assert.equal(await ui(element(role('composer')) + '.value'), question)
    await ui(choice + '.click(); true')
    const expected = []
    for (const [i, text] of [question, '乙的追问', '重启后追问乙'].entries()) {
      if (i === 2) {
        await start()
        await click('chat-item')
        await received('乙答复2')
      }
      if (i) await send(text)
      const answer = '乙答复' + (i + 1)
      await received(answer)
      expected.push(['user', text])
      assert.equal(b.requests.length, i + 1)
      assert.deepEqual(turns(b.requests[i]), expected)
      assert.doesNotMatch(JSON.stringify(b.requests[i]), /8421|本机测试答复甲/)
      expected.push(['assistant', answer])
    }
  }
  assert.equal(a.requests.length, 1)
  for (const body of [...a.requests, ...b.requests]) assert.equal(body.model, model)
}

for (const [id, test] of [['03', permissions], ['04', history]]) {
  try {
    await isolated(test)
    console.log(baseline ? 'KNOWN' : 'PASS', id, test.name)
  } catch (error) {
    console.error('FAIL', id, error)
    process.exitCode = 1
  }
}
