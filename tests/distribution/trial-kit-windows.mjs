import {spawn,execFileSync} from 'node:child_process'
import {mkdtempSync,readFileSync,existsSync,rmSync} from 'node:fs'
import path from 'node:path'
import os from 'node:os'
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
const dir=mkdtempSync(path.join(os.tmpdir(),'rmt-kit-'))
const zip=path.resolve(process.argv[2]||'dist/RMT-Online-Trial-x64.zip')
const tar=path.join(process.env.SystemRoot,'System32/tar.exe')
assert.doesNotMatch(execFileSync(tar,['-tf',zip]).toString(),/\.pem|trial-data|\.pdb|\.git\//i)
execFileSync(tar,['-xf',zip,'-C',dir])
const exe=path.join(dir,'app/rmt-workbench.exe')
process.env.RMT_WORKBENCH_EXE=exe
const {Cdp,until,waitTarget,getTargets,sleep}=await import('../helpers/windows.mjs')
const port=9461
assert.equal((await getTargets(port)).length,0)
let main
const read=f=>JSON.parse(readFileSync(path.join(dir,f)))
const cmd=spawn(process.execPath,['trial-server.mjs'],{cwd:dir,env:{...process.env,WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:'--remote-debugging-port='+port},stdio:'inherit'})
async function open(){
  const t=await waitTarget(port,t=>t.type==='page'&&t.url.includes('rmt.localhost'),30000)
  main=await Cdp.open(t.webSocketDebuggerUrl)
  await main.wait('document.documentElement.dataset.ready==="true" && !!document.querySelector("[data-role=software]")')
}
async function click(n){
  const s='document.querySelector("[data-role='+n+']")'
  await main.wait(s+'?.getClientRects().length&&!'+s+'.disabled&&!'+s+'.closest("[inert]")')
  await main.eval(s+'.click();true')
}
try{
  await open()
  const base=readFileSync(path.join(dir,'app/rmt-test-source.txt'),'utf8').trim()
  assert.match(base,/^http:\/\/127\.0\.0\.1:\d+\/releases\/download\/$/)
  const initial=read('app/rmt-version.json')
  assert.equal(initial.test,true)
  let target,downloads=0
  for(const channel of ['beta','stable'])for(const scope of ['workbench','plugins','frontend']){
    const packet=await (await fetch(base+'rmt-'+scope+'-'+channel+'/index.json')).json()
    const doc=JSON.parse(packet.payload)
    assert.equal(doc.test,true)
    assert.equal(doc.channel,channel)
    assert.equal(doc.scope,scope)
    assert.ok(doc.items.length>0)
    if(scope==='workbench'){
      assert.equal(doc.items.length,1)
      const [host]=doc.items
      assert.equal(host.name,'rmt-workbench')
      assert.equal(host.kind,'workbench')
      assert.ok(host.version && host.version!==initial.version,'测试包需要不同的起始版本和目标版本')
      // 离线套件的两个渠道应指向同一份目标整包。
      target??=host
      assert.equal(host.version,target.version)
      assert.equal(host.sha256,target.sha256)
    }
    for(const item of doc.items){
      const url=new URL(item.path,base)
      assert.equal(url.origin,new URL(base).origin)
      const response=await fetch(url)
      assert.ok(response.ok,item.path)
      const buffer=Buffer.from(await response.arrayBuffer())
      assert.equal(buffer.length,item.size)
      assert.equal(createHash('sha256').update(buffer).digest('hex'),item.sha256)
      downloads++
    }
  }
  console.log('已核对两个测试渠道的下载内容，共',downloads,'项')
  await click('software')
  await click('updates-check')
  await click('updates-now')
  await click('updates-confirm')
  await until('old exited',async()=>main.closed)
  await open()
  assert.equal(read('app/rmt-version.json').version,target.version)
  await until('升级器写入目标版本回执',()=>readFileSync(path.join(dir,'app/.rmt-update-result'),'utf8')
    .startsWith('已更新到 '+target.version+'，'))
  await click('updates')
  await click('updates-discover')
  for(const name of ['rmt-browser','rmt-spreadsheet']){
    const s='document.querySelector(".update-row[data-plugin='+name+'] [data-role=updates-online]")'
    await main.wait(s+'?.getClientRects().length&&!'+s+'.closest("[inert]")')
    await main.eval(s+'.click()')
    await click('updates-confirm')
    await main.wait('!document.querySelector(".updates-body").inert')
    assert.equal(await main.eval('document.querySelector(".updates-status").dataset.error'),'false',await main.eval('document.querySelector(".updates-status").textContent'))
    assert(existsSync(path.join(dir,'trial-data/plugins',name,'plugin.json')))
    const installed=await main.eval("import('./protocol.js').then(m=>m.request('updates.status'))")
    assert.equal(installed.plugins.find(p=>p.name===name)?.enabled,false,name)
    await click('updates-discover')
  }
  console.log('PASS exact kit upgrade, browser and spreadsheet verified and installed disabled')
}finally{
  if(main&&!main.closed){await main.eval('window.rmtRequestClose();true');await until('closed',async()=>main.closed)}
  cmd.kill()
  await sleep(1200)
  if(path.dirname(dir)===os.tmpdir()&&path.basename(dir).startsWith('rmt-kit-'))rmSync(dir,{recursive:true,force:true,maxRetries:8,retryDelay:300})
}
