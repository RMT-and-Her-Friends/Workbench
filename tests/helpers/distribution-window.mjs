// 只连接独立测试桌面上的目标宿主。宏编辑器有自己的网页上下文。
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {existsSync,readFileSync} from 'node:fs'
import path from 'node:path'
import {upgradePair} from '../distribution/upgrade-target.mjs'
import {distributionSource,nextVersion} from './distribution-source.mjs'

export const q=s=>'document.querySelector('+JSON.stringify(s)+')'
export const role=n=>'[data-role="'+n+'"]'

export async function runUpgrade(before,after,suite,scenario){
  assert.equal(process.platform,'win32','升级验收需要 Windows')
  for(const dir of [before,after]){
    assert.ok(existsSync(path.join(dir,'rmt-version.json')),
      '缺少测试发行清单 '+dir+'，请提供两个递增版本的完整测试包目录，见 docs/统一测试指南.md')
  }
  if(!process.env.RMT_ARCHITECTURE_DESKTOP){
    execFileSync(process.execPath,['tools/verify-service-architecture.mjs','--online-upgrade','--suite='+suite,
      '--upgrade-from='+before,'--upgrade-to='+after],{windowsHide:true,stdio:'inherit'})
    return
  }
  assert.match(process.env.RMT_ARCHITECTURE_DESKTOP,/^RmtArchitecture-/,'请通过独立验收桌面运行升级测试')
  assert.equal(process.env.RMT_TEST_SUITE,suite,'升级场景与测试桌面不一致')
  const pair=upgradePair(before,after,{online:true})
  const {base,previous,candidate:target,cleanup}=pair
  const home=path.join(base,'profile')
  let source,window
  try{
    const frontend=suite==='distribution'?nextVersion(previous.versions[previous.shell],target.versions[target.shell]):null
    source=distributionSource(pair,after,{frontend})
    const baseUrl=await source.start()
    process.env.RMT_WORKBENCH_EXE=previous.exe
    window=await distributionWindow(home)
    await scenario({base,previous,target,home,source,baseUrl,window,frontend})
  }catch(error){
    if(window?.app)console.error('更新界面',await window.ui(q('#updates')+'?.innerText.slice(0,1200)').catch(()=>''),window.app.logs)
    const result=path.join(previous.root,'.rmt-update-result')
    if(existsSync(result))console.error(readFileSync(result,'utf8'))
    throw error
  }finally{
    await window?.close().catch(()=>{})
    source?.close()
    cleanup()
  }
}

async function distributionWindow(home){
  // windows.mjs 初始化时按 RMT_WORKBENCH_EXE 校验测试程序，不能在解包前静态导入。
  const {launch,until,Cdp,waitTarget,getTargets,reviewShot,setValue,trustFixtureMacro}=await import('./windows.mjs')
  const {macroWorkspace}=await import('./macro-policy.mjs')
  const port=9498
  let app
  const ui=expr=>app.main.eval(expr)
  const wait=s=>app.main.wait(s,{timeout:20000})
  const rpc=(method,p=null)=>ui("import('/sdk/platform/protocol.js').then(m=>m.request("+JSON.stringify(method)+','+JSON.stringify(p)+").catch(e=>({error:e.detail||e.message})))")
  const status=()=>rpc('updates.status')
  const settings=()=>rpc('updates.settings')
  const plugin=async name=>(await status()).plugins.find(p=>p.name===name)
  const idle=async(error=false)=>{
    await wait('!'+q('.updates-body')+'.inert')
    assert.equal(await ui(q('.updates-status')+'.dataset.error'),String(error),await ui(q('.updates-status')+'.textContent'))
  }
  async function click(n,p,page=app.main){
    const selector=p?'.update-row[data-plugin="'+p+'"] '+role('updates-'+n):role(n)
    const node=q(selector)
    await page.wait(node+'?.getClientRects().length && !'+node+'.disabled && !'+node+'.closest("[inert]")')
    await page.eval(node+'.click();true')
  }
  async function action(n,p,error=false){
    await click(p?n:'updates-'+n,p)
    // 卸载与回退会先异步核对影响范围，再锁定表单执行。
    if(n==='confirm')await wait('!'+q(role('updates-confirm'))+' || '+q('.updates-status')+'.dataset.error==="true"')
    await idle(error)
  }
  const check=()=>rpc('updates.check',{scope:'workbench'})
  async function open(){
    await until('等待独立测试端口空闲',async()=>!(await getTargets(port)).length)
    app=await launch({home,port})
  }
  async function close(){
    await app?.close()
    app=undefined
  }
  async function macro(){
    await wait('!!'+q('button[data-workspace="rmt-macro"]'))
    const page=await macroWorkspace(app)
    await page.wait('!!'+q('[data-macro-id=hold]'))
    return page
  }
  async function shell(){
    await ui("document.querySelector('.workspace-tabs button')?.click();true")
    if(await ui('document.body.classList.contains("collapsed")'))await click('sidebar-toggle')
  }
  async function checkLibrary(){
    await macro()
    await shell()
  }
  async function software(){
    await shell()
    await click('software')
    await wait(q('#updates')+'.open')
    await idle()
  }
  async function confirmRestart(){
    const old=app.main,previous=(await settings()).result
    await click('updates-confirm')
    await until('旧外壳已退出',()=>old.closed)
    // 试运行页与外壳同源，地址额外带 ?trial，不能用域名子串认定重启成功。
    const target=await waitTarget(port,t=>t.type==='page'&&t.url==='http://rmt.localhost/ui/index.html',80000)
    const main=await Cdp.open(target.webSocketDebuggerUrl)
    app={main,close:async()=>{
      await main.eval('window.rmtRequestClose();true').catch(()=>{})
      await until('重启后的工作台已关闭',()=>main.closed)
    }}
    await wait("document.documentElement.dataset.ready==='true' && !!document.querySelector('[data-role=updates]')")
    // 界面就绪早于升级器提交，等本次作业的结果，避免抢在回执前启动下一轮。
    await until('升级器已记录本次升级结果',async()=>{
      const {result}=await settings()
      return result&&result!==previous
    })
  }
  return {get app(){return app},open,close,shell,ui,wait,rpc,status,settings,plugin,click,action,check,macro,
    checkLibrary,software,confirmRestart,until,reviewShot,setValue,trustFixtureMacro}
}
