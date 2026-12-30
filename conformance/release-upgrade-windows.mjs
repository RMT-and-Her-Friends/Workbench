// Optional cross-release check. Use the archived 0.8.0 binary to create
// real data and, after migration, open a separate recovery profile.
import {aiFile} from './plugin-data.mjs'
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { execFileSync } from 'node:child_process'
import { copyFile, mkdir, mkdtemp, readFile, readdir, rm } from 'node:fs/promises'
import path from 'node:path'
import os from 'node:os'
import { isolated, reply, role, element, turns } from './scope-window.mjs'
import { root, setValue, until } from './windows.mjs'

const zip=path.join(root,'dist','rmt-workbench-0.8.0-windows-x64.zip')
const hash=createHash('sha256').update(await readFile(zip)).digest('hex')
assert.equal(hash,'442e93afa01726e5070c1fc1c061f3b003a52f615288ea03d659bfc30976e3c6')
const staging=await mkdtemp(path.join(os.tmpdir(),'rmt-version-pair-'))
const previous=process.env.RMT_WORKBENCH_EXE
try {
  execFileSync(path.join(process.env.SystemRoot,'System32','tar.exe'),['-xf',zip,'-C',staging],{windowsHide:true})
  process.env.RMT_WORKBENCH_EXE=path.join(staging,'rmt-workbench.exe')
  const old=await import('./windows.mjs?release=0.8.0')
  if (previous) process.env.RMT_WORKBENCH_EXE=previous
  else delete process.env.RMT_WORKBENCH_EXE
  await isolated(async ({home,service,start,close,click,send,wait,received,ui,shot})=>{
    const server=await service(n=>reply('版本答复'+n))
    async function legacy(profile,check){
      const app=await old.launch({home:profile,port:9496})
      const evaluate=expr=>app.main.eval(expr)
      const button=async selector=>{
        const el=element(role(selector))
        await app.main.wait(el+'?.getClientRects().length && !'+el+'.disabled')
        await evaluate(el+'.click();true')
      }
      try{
        const info=await evaluate("import('./protocol.js').then(({request})=>request('updates.status'))")
        assert.equal(info.ui.activeVersion,'0.8.0')
        await check(app.main,button)
      }finally{assert.equal((await app.close())?.code,0)}
    }
    await legacy(home,async(main,button)=>{
      await button('settings')
      await setValue(main,role('base'),server.url)
      await setValue(main,role('model'),'同名测试模型')
      await button('save-settings')
      await main.wait('!document.querySelector("#settings[open]")')
      await main.eval(`import('./protocol.js').then(async({request})=>{
        const catalog=await request('tools.catalog')
        const tool=catalog.tools.find(t=>t.plugin==='rmt-files'&&t.rawName==='read_file')
        const {stamp}=catalog.plugins.find(p=>p.name===tool.plugin)
        await request('tools.policy',{plugin:tool.plugin,stamp,tool:tool.policyKey,definition:tool.definition,mode:'approve'})
      })`)
      await setValue(main,role('composer'),'旧版创建的问题')
      await button('send')
      await main.wait('document.querySelector(".messages").textContent.includes("版本答复1") && '+element(role('stop'))+'.hidden')
    })
    const dir=path.join(home,'ai','chats')
    const [name]=await readdir(dir)
    const before=await readFile(path.join(dir,name))
    const grants=await readFile(path.join(home,'plugins.permissions.json'))
    assert.ok(!('_host' in JSON.parse(before)))
    assert.ok(!('version' in JSON.parse(grants)))
    console.log('PASS 0.8.0 release wrote a real conversation and unscoped read grant')
    await start()
    const dialog=element(role('policy-migration')+'[open]')
    await wait(dialog+'?.innerText.includes("read_file")')
    // The new binary is deliberately installed elsewhere. A plugin's
    // installation path is part of its trust identity.
    const relocated=await ui("import('./protocol.js').then(({request})=>request('tools.catalog'))")
    const current=relocated.plugins.find(p=>p.name==='rmt-files')
    assert.notEqual(current.stamp,JSON.parse(grants)['rmt-files'].stamp)
    assert.equal(await ui(dialog+'.querySelectorAll("input").length'),0)
    assert.match(await ui(dialog+'.innerText'),/已变更/)
    assert.ok(Object.values(relocated.tools.find(t=>t.plugin==='rmt-files'&&t.rawName==='read_file').policies).every(p=>p.approval))
    await shot('relocated-plugin')
    await click('policy-migrate')
    await wait('!'+dialog)
    console.log('PASS a moved installation cannot grant the old plugin permission to a different path')
    await click('chat-item')
    await received('版本答复1')
    await send('新版继续提问')
    await wait('!!'+element(role('include')))
    assert.equal(server.requests.length,1)
    await shot('upgrade-history')
    await click('include')
    await received('版本答复2')
    assert.deepEqual(turns(server.requests[1]),[['user','旧版创建的问题'],['assistant','版本答复1'],['user','新版继续提问']])
    const chatCopy=aiFile(home,'chat-upgrade',name)
    const permissionsCopy=path.join(home,'plugins.permissions.pre-v3.json')
    assert.deepEqual(await readFile(chatCopy),before)
    assert.deepEqual(await readFile(permissionsCopy),grants)
    await until('published answer',async()=>JSON.parse(await readFile(aiFile(home,'chats',name))).messages.at(-1).status==='done')
    const after=await readFile(aiFile(home,'chats',name))
    const checks=await ui("import('./protocol.js').then(({request})=>request('updates.status'))")
    assert.equal(checks.ui.api,3)
    console.log('PASS '+checks.ui.activeVersion+' reviewed the old profile and retained byte-identical originals')
    await close()
    const recovery=path.join(staging,'restore')
    await mkdir(path.join(recovery,'ai','chats'),{recursive:true})
    await copyFile(chatCopy,path.join(recovery,'ai','chats',name))
    await copyFile(permissionsCopy,path.join(recovery,'plugins.permissions.json'))
    await legacy(recovery,async(main,button)=>{
      await button('chat-item')
      await main.wait('document.querySelector(".messages").textContent.includes("版本答复1")')
      assert.equal(await main.eval('document.querySelector(".messages").textContent.includes("新版继续提问")'),false)
      const policy=await main.eval(`import('./protocol.js').then(async({request})=>
        (await request('tools.catalog')).tools.find(t=>t.plugin==='rmt-files'&&t.rawName==='read_file').policy)`)
      assert.equal(policy,'approve')
    })
    assert.deepEqual(await readFile(aiFile(home,'chats',name)),after)
    assert.deepEqual(await readFile(path.join(dir,name)),before)
    assert.equal(server.requests.length,2)
    console.log('PASS separate 0.8.0 recovery profile reads both originals without touching the upgraded history')

    // Replace only the disposable installation created above. The second
    // launch keeps the plugin root stable, matching an in-place update.
    const bundle=path.join(root,'dist','rmt-workbench-0.9.1-windows-x64.zip')
    assert.equal(createHash('sha256').update(await readFile(bundle)).digest('hex'),
      '32ef5d090016ce4c68b53bb60fc98599b749a89f93f5d60491a3ac45662d6886')
    execFileSync(path.join(process.env.SystemRoot,'System32','tar.exe'),['-xf',bundle,'-C',staging],{windowsHide:true})
    const upgraded=await old.launch({home:recovery,port:9496})
    try{
      const page=upgraded.main
      const status=await page.eval("import('./protocol.js').then(({request})=>request('updates.status'))")
      assert.equal(status.ui.activeVersion,'0.9.1')
      await page.wait(dialog+'?.innerText.includes("read_file")')
      await page.wait(dialog+'.querySelector("input[value=chat]")?.disabled===false')
      await page.eval(dialog+'.querySelector("input[value=chat]").click();true')
      await page.eval(element(role('policy-migrate'))+'.click();true')
      await page.wait('!'+dialog)
      const data=await page.eval("import('./protocol.js').then(({request})=>request('tools.catalog'))")
      const read=data.tools.find(t=>t.plugin==='rmt-files'&&t.rawName==='read_file')
      assert.equal(read.policies.chat.approval,false)
      assert.equal(read.policies.macro.approval,true)
      assert.deepEqual(await readFile(path.join(recovery,'plugins.permissions.pre-v2.json')),grants)
      assert.deepEqual(await readFile(path.join(recovery,'ai','chats',name)),before)
      console.log('PASS in-place upgrade with the 0.9.1 ZIP keeps only the explicitly selected chat grant')
    }finally{await upgraded.close()}
  })
} finally {
  await rm(staging,{recursive:true,force:true,maxRetries:8,retryDelay:200})
}
