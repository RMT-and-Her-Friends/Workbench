// 使用两个完整的 Windows 测试发行包，检查在线分发、独立升级和失败恢复。
import {createMacroStore,fixtureData,macroFile} from '../helpers/plugin-data.mjs'
import {q,role,runUpgrade} from '../helpers/distribution-window.mjs'
import {hash,nextVersion,read,put,run,tar} from '../helpers/distribution-source.mjs'
import assert from 'node:assert/strict'
import {readFileSync,writeFileSync,mkdirSync,readdirSync,existsSync} from 'node:fs'
import path from 'node:path'

const before=path.resolve(process.argv[2]||'dist/online-bootstrap'),after=path.resolve(process.argv[3]||'dist/online-beta')
const el=n=>q(role(n))
const packages=['text-utils','rmt-reader','rmt-basic']

function bump(input,item,installed){
  const {name}=item
  const version=nextVersion(item.version,installed)
  const folder=path.join(input,name)
  mkdirSync(folder)
  const zip=v=>path.join('plugins',name+'-'+v+'-windows-x64.zip')
  run(tar,['-xf',path.join(after,zip(item.version)),'-C',folder])
  const doc=path.join(folder,'plugin.json')
  put(doc,{...read(doc),version})
  run(tar,['-acf',path.join(input,zip(version)),'--options','zip:hdrcharset=UTF-8',...readdirSync(folder)],folder)
  return version
}

await runUpgrade(before,after,'distribution',async({base,home,previous,target,window,source,baseUrl,frontend})=>{
  const {version:original,exe}=previous
  const {version}=target
  const {settings,check,software,click,action,ui,wait,rpc,status,plugin,confirmRestart,until,reviewShot,setValue}=window
  const items=JSON.parse(read(source.index('plugins')).payload).items
  const selected=packages.map(name=>{
    const item=items.find(p=>p.name===name)
    assert.ok(item,'新发行目录 plugins/ 缺少 '+name+'，完整发行与可选插件须放在同一目录')
    return item
  })
  mkdirSync(createMacroStore(home),{recursive:true})
  const library=macroFile(home,'library.json')
  put(library,{version:1,items:[{kind:'macro',id:'hold',name:'升级保护',parent:null,steps:[
    {kind:'variable',id:'gate',scope:'shared',name:'放行',op:'wait',value:true,timeoutMs:120000}]}]})
  const receipt=path.join(fixtureData(home,'rmt-macro-service','service'),'receipt.json')
  const instance=hash(readFileSync(receipt))
  async function bootstrap(){
    await window.open()
    await window.checkLibrary()
  }
  console.log('启动隔离测试版本',original)
  await bootstrap()
  assert.equal((await settings()).host,original)
  await software()
  await action('check')
  assert.ok(source.redirects>0)
  await reviewShot(window.app,'software')
  await setValue(window.app.main,role('updates-source'),baseUrl+'/mirror/')
  await setValue(window.app.main,role('updates-channel'),'stable','change')
  if(await ui(el('updates-auto')+'.checked'))await click('updates-auto')
  await action('save')
  await action('check')
  assert.equal((await check())[0].version,version)
  await window.close()
  await bootstrap()
  assert.equal((await settings()).settings.source,baseUrl+'/mirror/')
  await software()
  await setValue(window.app.main,role('updates-channel'),'beta','change')
  await action('default')
  assert.equal((await settings()).settings.source,'')
  source.mode='retry'
  assert.equal((await check())[0].version,version)
  for(const [failure,reason] of [['unsafe',/重定向/],['offline',/网络/],['badIndex',/签名|清单/]]){
    source.mode=failure
    assert.match((await check()).error,reason)
  }
  source.mode=''
  await action('check')
  source.mode='badPackage'
  await action('now',null,true)
  assert.match(await ui(q('.updates-status')+'.textContent'),/校验/)
  source.mode=''
  console.log('通过，重启保留稳定源，恢复默认测试源，重定向、重试、离线和损坏包处理符合预期')
  await action('later')
  assert.equal((await settings()).deferred,true)
  await rpc('updates.settings',{...(await settings()).settings,later:0,autoCheck:true,autoDownload:true})
  await window.close()
  await bootstrap()
  const cache=path.join(home,'workbench.download')
  await until('后台下载完成',()=>existsSync(cache))
  assert.equal(hash(readFileSync(cache)),hash(readFileSync(target.zip)))
  assert.equal((await settings()).host,original)
  await software()
  await wait(el('updates-now')+'?.textContent==="重启安装" || '+q('.release-progress')+'?.textContent.includes("下载已完成")')
  const preferences=await rpc('updates.settings',{...(await settings()).settings,autoCheck:false,autoDownload:false})
  assert.equal(preferences.settings?.autoCheck,false,preferences.error)
  assert.equal(preferences.settings.autoDownload,false)
  console.log('通过，稍后提醒、启动检查和自动下载均未触发重启')
  await action('plugin')
  await action('discover')
  await reviewShot(window.app,'discover')
  for(const name of ['rmt-reader','text-utils']){
    await action('online',name)
    await action('confirm')
    assert.equal((await plugin(name)).enabled,false)
    assert.equal((await plugin(name)).origin,name==='text-utils'?'community':'optional')
    await action('enable',name)
    await action('confirm')
    assert.equal((await plugin(name)).enabled,true)
    if(name==='rmt-reader')await action('discover')
  }
  const originalTextVersion=(await plugin('text-utils')).version
  const catalog=await until('等待两个插件完成工具注册',async()=>{
    const catalog=await rpc('tools.catalog')
    return catalog.toolsReady!==false&&catalog.tools?.some(t=>t.plugin==='rmt-reader')&&
      catalog.tools.some(t=>t.plugin==='text-utils'&&t.rawName==='text_stats')&&catalog
  })
  assert(catalog.tools.some(t=>t.plugin==='rmt-reader'))
  const tool=catalog.tools.find(t=>t.plugin==='text-utils'&&t.rawName==='text_stats')
  assert(tool)
  const review=await rpc('views.prepare',{plugin:'text-utils',stamp:(await plugin('text-utils')).stamp,view:'overview',block:0,definition:tool.definition,args:{text:'A\nB\nA'}})
  assert.ok(review.ticket,review.error)
  assert.equal(review.plugin,'text-utils')
  assert.equal(review.rawName,'text_stats')
  assert.deepEqual(review.args,{text:'A\nB\nA'})
  const result=await rpc('views.run',{ticket:review.ticket,confirmed:review.confirm!==false})
  assert.match(JSON.stringify(result),/"lines":3/)
  console.log('通过，单独启用阅读器和社区插件，核对工具参数后执行')
  // 旧社区副本保留自己的资料，升级包不得按插件名接管。
  const memo=path.join(fixtureData(home,'text-utils'),'keep.txt')
  writeFileSync(memo,'preserve',{flag:'wx'})
  // “全部更新”只针对这三个包，保留正在运行的宏工作区和默认服务。
  const input=path.join(base,'new-plugins'),updates=new Map()
  mkdirSync(path.join(input,'plugins'),{recursive:true})
  for(const item of selected)updates.set(item.name,bump(input,item,(await plugin(item.name)).version))
  source.publishPlugins([input])
  await action('check')
  await action('available')
  await action('all')
  await wait('!!'+el('updates-impact'))
  await action('confirm')
  for(const [name,ver] of updates){
    assert.equal((await plugin(name)).version,ver)
    assert.equal((await plugin(name)).enabled,false)
  }
  await action('rollback-plugin','text-utils')
  await action('confirm')
  assert.equal((await plugin('text-utils')).version,originalTextVersion)
  await action('check')
  await action('online','text-utils')
  await action('confirm')
  await action('remove','rmt-reader')
  await action('confirm')
  assert.equal(await plugin('rmt-reader'),undefined)
  console.log('通过，更新影响核对、批量和单项更新、独立预装包升级、回退及卸载')
  await action('frontend')
  await action('check')
  await action('now')
  await action('confirm')
  assert.equal((await status()).frontend.installedVersion,frontend)
  await click('updates-close')
  const editor=await window.macro()
  await editor.eval(q('[data-macro-id=hold]')+'.click();true')
  await window.trustFixtureMacro(expr=>editor.eval(expr),'hold')
  await click('macro-run',null,editor)
  await editor.wait(el('macro-status')+'.dataset.state==="running"')
  await software()
  await action('check')
  await action('now')
  await action('confirm',null,true)
  assert.match((await rpc('updates.restart',{ticket:'invalid',confirmed:true})).error,/任务/)
  assert.match(await ui(q('.updates-status')+'.textContent'),/任务/)
  assert.equal(await editor.eval(el('macro-status')+'.dataset.state'),'running')
  await click('updates-close')
  const active=await window.macro()
  await click('macro-stop',null,active)
  await active.wait(el('macro-status')+'.dataset.state==="stopped"')
  console.log('通过，运行中的宏阻止了重启，任务继续执行直到明确停止')
  const digest=hash(readFileSync(library))
  function checkStore(){
    assert.equal(macroFile(home,'library.json'),library)
    assert.equal(hash(readFileSync(receipt)),instance)
    assert.equal(hash(readFileSync(library)),digest)
    assert.equal(readFileSync(memo,'utf8'),'preserve')
  }
  const oldHash=hash(readFileSync(exe))
  await software()
  await action('now')
  await confirmRestart()
  assert.equal((await settings()).host,version)
  assert.equal((await status()).ui.activeVersion,frontend)
  assert.equal((await plugin('rmt-basic')).version,updates.get('rmt-basic'))
  assert.equal((await plugin('text-utils')).version,updates.get('text-utils'))
  assert.equal((await plugin('text-utils')).enabled,false)
  assert.equal((await plugin('rmt-basic')).enabled,false)
  assert.equal(await plugin('rmt-reader'),undefined)
  checkStore()
  assert.deepEqual((await settings()).settings,preferences.settings)
  source.checkBackup(oldHash)
  console.log('通过，宿主从 '+original+' 升级到 '+version+'，保留独立外壳、预装和社区插件、宏库及资料')
  const good=hash(readFileSync(exe))
  source.publishBrokenHost()
  await software()
  await action('check')
  await action('now')
  await confirmRestart()
  const restored=await settings()
  assert.match(restored.result,/已恢复.*新版提前退出/)
  assert.equal(restored.host,version)
  assert.deepEqual(restored.settings,preferences.settings)
  assert.equal(hash(readFileSync(exe)),good)
  checkStore()
  console.log('通过，失败后自动回退并重启，回环请求 '+source.requests+' 次，重定向 '+source.redirects+' 次')
})
