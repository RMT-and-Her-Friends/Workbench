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
const {Cdp,until,waitTarget,getTargets,sleep}=await import('./windows.mjs')
const port=9461
assert.equal((await getTargets(port)).length,0)
let main
const read=f=>JSON.parse(readFileSync(path.join(dir,f)))
const cmd=spawn(process.execPath,['trial-server.mjs'],{cwd:dir,env:{...process.env,WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:'--remote-debugging-port='+port},stdio:'inherit'})
async function open(){
  const t=await waitTarget(port,t=>t.type==='page'&&t.url.includes('rmt.localhost'),30000)
  main=await Cdp.open(t.webSocketDebuggerUrl)
  await main.wait('document.documentElement.dataset.ready==="true"')
}
async function click(n){
  const s='document.querySelector("[data-role='+n+']")'
  await main.wait(s+'?.getClientRects().length&&!'+s+'.disabled&&!'+s+'.closest("[inert]")')
  await main.eval(s+'.click();true')
}
try{
  await open()
  const base=readFileSync(path.join(dir,'app/rmt-test-source.txt'),'utf8').trim()
  for(const channel of ['beta','stable'])for(const scope of ['workbench','plugins','frontend']){
    const packet=await (await fetch(base+'rmt-'+scope+'-'+channel+'/index.json')).json()
    const doc=JSON.parse(packet.payload)
    assert(doc.test)
    for(const item of doc.items){
      const buffer=Buffer.from(await (await fetch(base+item.path)).arrayBuffer())
      assert.equal(createHash('sha256').update(buffer).digest('hex'),item.sha256)
    }
  }
  console.log('PASS archive launch, all 36 beta and stable asset downloads match')
  await click('software')
  await click('updates-check')
  await click('updates-now')
  await click('updates-confirm')
  await until('old exited',async()=>main.closed)
  await open()
  assert.equal(read('app/rmt-version.json').version,'0.9.2')
  await sleep(1200)
  assert.match(readFileSync(path.join(dir,'app/.rmt-update-result'),'utf8'),/已更新到 0.9.2/)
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
    await click('updates-discover')
  }
  console.log('PASS exact kit upgrade, browser and spreadsheet verified and installed disabled')
}finally{
  if(main&&!main.closed){await main.eval('window.rmtRequestClose();true');await until('closed',async()=>main.closed)}
  cmd.kill()
  await sleep(1200)
  if(path.dirname(dir)===os.tmpdir()&&path.basename(dir).startsWith('rmt-kit-'))rmSync(dir,{recursive:true,force:true,maxRetries:8,retryDelay:300})
}
