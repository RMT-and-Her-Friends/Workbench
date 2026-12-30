import {aiFile,macroFile} from './plugin-data.mjs'
import {trustFixtureMacro} from './windows.mjs'
// Upgrade a single legacy profile through the shipped UI and host. Only the
// tool identities come from a separate, disposable instance of this build.
import assert from 'node:assert/strict'
import { randomUUID } from 'node:crypto'
import { mkdir, readFile, readdir, rmdir, stat, unlink, writeFile } from 'node:fs/promises'
import path from 'node:path'
import { until } from './windows.mjs'
import { isolated, model, role, element, reply, turns } from './scope-window.mjs'

const catalog = ui => ui("import('./protocol.js').then(({request}) => request('tools.catalog'))")
const tool = (data, name) => data.tools.find(t => t.plugin === 'rmt-files' && t.rawName === name)
const text = file => readFile(file, 'utf8')
const json = async file => JSON.parse(await text(file))
const raw = value => JSON.stringify(value, null, 2) + '\n'
const migration = role('policy-migration') + '[open]'
const review = element('.ai-review[open]')
const composer = element(role('composer')) + '.value'

let oldPolicy
await isolated(async ({ start, ui }) => {
  await start()
  const data = await catalog(ui)
  const { stamp } = data.plugins.find(p => p.name === 'rmt-files')
  const read = tool(data, 'read_file'), append = tool(data, 'append_file')
  oldPolicy = raw({ 'rmt-files': { stamp, default: 'prompt', tools: {
    [read.policyKey]: { definition: read.definition, mode: 'approve' },
    [append.policyKey]: { definition: append.definition, mode: 'deny' },
  } } })
})

await isolated(async ({ home, service, start, close, ui, wait, click, send, received }) => {
  const server = await service(n => reply('本机答复' + n))
  const id = randomUUID()
  const legacyChat = path.join(home, 'ai/chats', id + '.json')
  let chat,chatBackup,library
  const policy = path.join(home, 'plugins.permissions.json')
  const policyBackup = path.join(home, 'plugins.permissions.pre-v3.json')
  const legacyLibrary = path.join(home, 'macros/library.json')
  const sample = path.join(home, 'sample.txt')
  const draft = '升级前未发送的追问'
  const messages = [
    { role: 'user', content: '旧版私有提问' },
    { role: 'assistant', content: '旧版答复', status: 'done', model },
  ]
  const oldChat = raw({ id, title: '旧版对话', created: 1, updated: 1, messages })
  const step = { id: 'read', kind: 'tool', plugin: 'rmt-files', server: 'files', rawName: 'read_file', args: { path: sample } }
  // A library without persisted symbols intentionally stays at v1. Include
  // an actual preset so the upgrade must establish stable identities.
  const action = {enabled:true,inputs:[{name:'数量',type:'number',default:3}],presets:[{name:'五',args:{数量:5}}]}
  const oldLibrary = raw({ version: 1, items: [
    { kind: 'macro', id: 'local', name: '旧版查阅', steps: [step] },
    { kind: 'macro', id: 'target', name: '旧参数', action, steps: [{kind:'return',id:'r',value:{$var:'参数.数量'}}] },
  ] })
  await mkdir(path.dirname(legacyChat), { recursive: true })
  await mkdir(path.dirname(legacyLibrary))
  await writeFile(path.join(home, 'ai/settings.json'), raw({ base: server.url, model, protectedKey: '' }))
  await writeFile(sample, '仅供本机宏读取')
  await writeFile(legacyLibrary, oldLibrary)
  await writeFile(legacyChat, oldChat)
  await writeFile(policy, oldPolicy)

  async function checkPolicy(upgraded) {
    const data = await catalog(ui)
    assert.equal(data.policyMigration.length, upgraded ? 0 : 1)
    const read = tool(data, 'read_file'), append = tool(data, 'append_file')
    const automation=data.policyDomains.find(d=>d.service==='macro'&&d.set==='automation').id
    assert.ok(read.policyScopes.includes(automation))
    assert.ok(!read.policyScopes.includes('view'))
    for (const source of read.policyScopes) {
      const granted = upgraded && source === automation
      assert.equal(read.policies[source].policy, granted ? 'approve' : 'prompt', source)
      assert.equal(read.policies[source].approval, !granted, source)
      assert.equal(append.policies[source].blocked, true, source)
    }
  }
  async function unchanged() {
    assert.equal(await text(library), oldLibrary)
    assert.equal(await text(chat), oldChat)
    assert.equal(await text(policy), oldPolicy)
    assert.equal(server.requests.length, 0)
    await checkPolicy(false)
  }
  async function openLegacy() {
    await start()
    chat=aiFile(home,'chats',id+'.json')
    chatBackup=aiFile(home,'chat-upgrade',id+'.json')
    library=macroFile(home,'library.json')
    await wait(element(migration) + '?.innerText.includes("read_file")')
    assert.equal(await ui('!!' + element(migration + ' input:checked')), false)
    await unchanged()
    for (const file of [chatBackup, policyBackup]) await assert.rejects(stat(file), { code: 'ENOENT' })
    const source=(await catalog(ui)).policyDomains.find(d=>d.service==='macro'&&d.set==='automation').id
    await click(migration+' input[value="'+source+'"]')
  }
  async function confirmHistory() {
    await wait(review + '?.innerText.includes("带历史继续")')
    assert.ok((await ui(review + '.innerText')).includes(server.url))
    assert.equal(await ui(composer), draft)
    assert.equal(await text(chat), oldChat)
    assert.equal(server.requests.length, 0)
    await click('include')
  }

  await openLegacy()
  // A directory at the backup file and a regular file at the backup
  // directory fail deterministically even for an elevated Windows account.
  await mkdir(policyBackup)
  await click('policy-migrate')
  await wait(element(migration + ' .server-error') + '?.textContent.includes("授权升级前备份")')
  await unchanged()
  await click('policy-later')
  await click('chat-item')
  await received('旧版答复')
  await send(draft)
  await writeFile(path.dirname(chatBackup), '占位', { flag: 'wx' })
  await confirmHistory()
  await wait('!' + review + ' && !' + element(role('send')) + '.disabled && ' +
    element('.toast') + '.textContent.includes("会话升级前备份")')
  assert.equal(await ui(composer), draft)
  await unchanged()
  assert.equal(await text(path.dirname(chatBackup)), '占位')
  await unlink(path.dirname(chatBackup))
  await rmdir(policyBackup)
  console.log('PASS both backup failures preserve legacy bytes, pending permissions and draft with zero model requests')

  await openLegacy()
  await click('policy-migrate')
  await wait('!' + element(migration))
  await checkPolicy(true)
  assert.equal((await json(policy)).version, 3)
  assert.equal(await text(policyBackup), oldPolicy)
  await click('chat-item')
  await received('旧版答复')
  await wait(composer + ' === ' + JSON.stringify(draft))
  await click('send')
  await confirmHistory()
  await received('本机答复1')
  await until('first upgraded answer saved', async () => (await json(chat)).messages.at(-1).status === 'done')
  const expected = [...messages.map(m => [m.role, m.content]), ['user', draft]]
  assert.deepEqual(server.requests.map(turns), [expected])
  assert.equal(await text(chatBackup), oldChat)
  const recipient = (await json(chat))._host.recipient
  assert.match(recipient, /^[a-zA-Z0-9_-]{43}$/)
  assert.equal(await text(library), oldLibrary)
  await ui(`import('./protocol.js').then(async ({request}) => {
    const { library, revision } = await request('macro.open')
    await request('macro.put', { library, revision, referenceVersion: 2, operationId: crypto.randomUUID() })
  })`)
  const upgraded = await json(library)
  assert.equal(upgraded.version, 2)
  const saved = upgraded.items.find(item => item.id === 'target').action
  assert.ok(saved.inputs[0].id && saved.presets[0].id)
  assert.deepEqual(saved.presets[0].args, {数量:5})
  const versions = macroFile(home,'versions')
  const originals = await Promise.all((await readdir(versions)).filter(n=>n.endsWith('.json')).map(n=>text(path.join(versions,n))))
  assert.ok(originals.includes(oldLibrary))
  console.log('PASS restart retries legacy permissions and unbound chat with explicit consent, then upgrades the v1 macro')

  await start()
  await checkPolicy(true)
  assert.equal(await ui('!!' + element(migration)), false)
  assert.deepEqual((await json(library)).items.find(item=>item.id==='target').action,saved)
  await click('[data-macro-id=local]')
  await trustFixtureMacro(ui,'local')
  await click('macro-run')
  try{
    await wait(element(role('macro-status')) + '.dataset.state === "success"')
  }catch(error){
    console.error(await ui("({status:document.querySelector('[data-role=macro-status]')?.textContent,log:document.querySelector('.mc-log')?.textContent?.slice(-500),notice:document.querySelector('.toast')?.textContent,dialog:document.querySelector('dialog[open]')?.textContent?.slice(0,300)})"))
    throw error
  }
  assert.match(await ui(element('.mc-log') + '.textContent'), /仅供本机宏读取/)
  await click('chat-item')
  await received('本机答复1')
  assert.equal(await ui(composer), '')
  await send('升级后追问')
  await received('本机答复2')
  await until('second answer saved', async () => (await json(chat)).messages.at(-1).content === '本机答复2')
  assert.deepEqual(server.requests.map(turns), [expected, [...expected, ['assistant', '本机答复1'], ['user', '升级后追问']]])
  assert.equal((await json(chat))._host.recipient, recipient)
  assert.equal(await text(chatBackup), oldChat)
  assert.equal(await text(policyBackup), oldPolicy)
  console.log('PASS restarted macro uses only its reviewed grant, chat keeps its recipient and both backups remain byte-identical')
  // Only the disposable profile is changed, and only while all writers are stopped.
  await close()
  const files=[library,policy,chat]
  const next=await Promise.all(files.map(text))
  const legacy=[originals.find(v=>v===oldLibrary),await text(policyBackup),await text(chatBackup)]
  const restore=async data=>{for(const [i,file] of files.entries())await writeFile(file,data[i])}
  await restore(legacy)
  await start()
  await wait(element(migration)+'?.innerText.includes("read_file")')
  await checkPolicy(false)
  await close()
  assert.deepEqual(await Promise.all(files.map(text)),legacy)
  await restore(next)
  await start()
  await checkPolicy(true)
  await click('chat-item')
  await received('本机答复2')
  assert.deepEqual(await Promise.all(files.map(text)),next)
  assert.equal(server.requests.length,2)
  assert.equal(await text(legacyLibrary),oldLibrary)
  assert.equal(await text(legacyChat),oldChat)
  console.log('PASS offline rollback to original data and return to the upgraded snapshot without replay')
})
