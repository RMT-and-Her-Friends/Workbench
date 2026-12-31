// 独立桌面和临时资料上的完整发行升级，只使用本机回环服务和一次性测试密钥。
import {managedPackages,plannedUpdates,seedUpgradeLibrary} from './upgrade-target.mjs'
import {workspaceManagement} from '../helpers/workspace-management.mjs'
import assert from 'node:assert/strict'
import {readFileSync,writeFileSync,mkdirSync} from 'node:fs'
import path from 'node:path'
import {hash,read,put,run,tar} from '../helpers/distribution-source.mjs'
import {q,role,runUpgrade} from '../helpers/distribution-window.mjs'

assert.equal(process.argv.length,4,'用法 npm run test:platform-upgrade:e2e -- <原测试包目录> <新测试包目录>')
const before=path.resolve(process.argv[2]),after=path.resolve(process.argv[3])

// 两个同名社区包只含技能说明，实际通过 IPC 检查选包和预览。
async function verifyVariants({base,source,window}){
  const {index,patch}=source
  const {rpc,until}=window
  const inputs=[]
  for(const [os,arch] of [['linux','arm64'],['windows','x64']]){
    const input=path.join(base,'input-'+os),folder=path.join(input,'plugins')
    mkdirSync(folder,{recursive:true})
    mkdirSync(path.join(input,'skills','demo'),{recursive:true})
    const platform={os,arch,optionalDesktop:['future.desktop']}
    put(path.join(input,'plugin.json'),{$schema:'https://agent-plugins.org/schemas/1.1.0/plugin.schema.json',
      name:'text-utils',version:'2.0.0',extensions:{'local.rmt.workbench':{requires:{platform,runtime:{node:'>=22'}}}}})
    writeFileSync(path.join(input,'skills/demo/SKILL.md'),'---\nname: demo\ndescription: demo\n---\nfixture')
    run(tar,['-acf',path.join(folder,'text-utils.zip'),'plugin.json','skills/demo/SKILL.md'],input)
    inputs.push(input)
  }
  source.publishPlugins(inputs)
  const file=index('plugins'),original=read(file)
  const doc=JSON.parse(original.payload)
  assert.equal(doc.schema,2)
  assert.equal(doc.items.length,2)
  const catalog=async()=>{
    const rows=await rpc('updates.check',{scope:'plugins'})
    assert.equal(rows.length,1,JSON.stringify(rows))
    return rows[0]
  }
  const selected=await catalog()
  assert.equal(selected.problem,null)
  assert.equal(selected.requires.platform.arch,'x64')
  assert.equal(selected.platform.os,'windows')
  assert.deepEqual(selected.platform.missingOptional,['future.desktop'])
  const {ticket}=await rpc('updates.download',selected)
  assert.ok(ticket)
  let preview
  await until('预览匹配的插件包',async()=>{
    const status=await rpc('updates.progress',{ticket})
    if(status.error)throw Error(status.error)
    preview=status.info
    return status.done
  })
  assert.deepEqual(preview.platform,selected.platform)
  assert.equal(preview.signed,false)
  patch('plugins',items=>{
    const win=items.find(i=>i.requires.platform.os==='windows')
    items.push({...win,path:win.path+'.second'})
  })
  assert.match((await catalog()).problem,/2 个可用/)
  assert.match((await rpc('updates.download',selected)).error,/2 个可用/)
  put(file,original)
  patch('plugins',items=>{for(const p of items)p.requires.runtime.node='>=9999'})
  assert.match((await catalog()).problem,/Node\.js/)
  assert.match((await rpc('updates.download',selected)).error,/Node\.js/)
  put(file,original)
  assert.equal((await catalog()).problem,null)
  console.log('通过，签名多目标目录、Windows x64 安装包预览、可选桌面能力、候选冲突和运行环境复查')
}

await runUpgrade(before,after,'platform-upgrade',async context=>{
  const {previous,target,home,window,source}=context
  const {root:bin,version:original,exe}=previous
  const {root:candidate,version,shell:shellName,versions}=target
  const {rpc,ui,checkLibrary,software,settings,setValue,click,action,check,confirmRestart}=window
  const checkStore=seedUpgradeLibrary(home)
  const oldHash=hash(readFileSync(exe))
  await window.open()
  const installed=(await rpc('tools.catalog')).plugins
  const changes=plannedUpdates(target,installed)
  await checkLibrary()
  checkStore()
  console.log('本次需要单独确认的安装',changes)
  assert.equal((await settings()).host,original)
  await software()
  await setValue(window.app.main,role('updates-channel'),'beta','change')
  await action('default')
  if(await ui(q(role('updates-auto'))+'.checked'))await click('updates-auto')
  await action('save')
  const preferences=(await settings()).settings
  assert.equal(preferences.autoCheck,false)
  await action('check')
  assert.equal((await check())[0].version,version)
  await action('now')
  await confirmRestart()
  const upgraded=await settings()
  assert.equal(upgraded.host,version)
  assert.deepEqual(upgraded.settings,preferences)
  const shell=path.join(bin,'plugins',shellName+'.zip')
  const expectedShell=hash(readFileSync(path.join(candidate,'plugins',shellName+'.zip')))
  assert.equal(hash(readFileSync(shell)),expectedShell)
  assert.deepEqual(read(path.join(bin,'rmt-version.json')),target.meta)
  const status=await rpc('updates.status')
  assert.equal(status.ui.activeName,shellName)
  assert.equal(status.ui.activeVersion,versions[shellName])
  assert.equal(status.frontend.builtinVersion,versions[shellName])
  const pending=(await rpc('tools.catalog')).plugins
  for(const name of managedPackages){
    const plugin=pending.find(p=>p.name===name)
    assert.equal(plugin?.version,versions[name],name)
    if(changes.includes(name)){
      assert.equal(plugin.enabled,false,name+' 未经确认就被启用')
      assert.equal(plugin.pendingReview,'proposed',name)
      assert.equal(read(path.join(home,'plugins.enabled.json'))[name],'pending.v1/'+plugin.stamp)
    }else{
      assert.equal(plugin.enabled,true,name)
      assert.equal(plugin.stamp,installed.find(p=>p.name===name).stamp,name)
    }
  }
  if(changes.includes('rmt-macro-service'))assert.deepEqual(await rpc('services.list'),[])
  checkStore()
  await window.close()
  await window.open()
  assert.deepEqual(window.app.startupReviews,[])
  if(changes.length){
    await window.shell()
    await workspaceManagement(window.app).reviewPending()
    assert.equal(window.app.startupReviews.length,1)
    assert.equal(window.app.startupReviews[0].approved,true)
    assert.deepEqual(window.app.startupReviews[0].names.toSorted(),changes.toSorted())
    console.log('通过，更新器只安装新版本，用户另行确认执行')
  }
  await checkLibrary()
  checkStore()
  const active=(await rpc('tools.catalog')).plugins.filter(p=>p.enabled)
  for(const name of managedPackages)
    assert.equal(active.find(p=>p.name===name)?.version,versions[name],name)
  source.checkBackup(oldHash)
  console.log('通过，签名测试升级 '+original+' -> '+version+'，原宏库、插件启用状态和程序备份均已核对')
  await verifyVariants(context)
  const good=hash(readFileSync(exe))
  source.publishBrokenHost()
  await software()
  await action('check')
  await action('now')
  await confirmRestart()
  const restored=await settings()
  assert.match(restored.result,/已恢复.*新版提前退出/)
  assert.equal(restored.host,version)
  assert.deepEqual(restored.settings,preferences)
  assert.deepEqual(read(path.join(bin,'rmt-version.json')),target.meta)
  assert.equal(hash(readFileSync(exe)),good)
  assert.equal(hash(readFileSync(shell)),expectedShell)
  checkStore()
  console.log('通过，新进程启动失败后自动回退并重启，回环请求 '+source.requests+' 次，重定向 '+source.redirects+' 次')
})
